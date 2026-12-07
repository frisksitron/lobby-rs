//! Persistent client database (`<data_dir>/lobby.redb`) backed by `redb` + CBOR.
//!
//! Holds both device-local state (`Persisted`, banner framing) and per-Lobby cached snapshots +
//! bounded contiguous message tails for instant cold start and single-cursor delta catch-up.

mod cache;
mod codec;
mod device;
mod migrate;
mod open;
pub mod schema;
#[cfg(test)]
mod tests;

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64},
    },
};

use lobby_protocol::{Emote, LobbyInfo, Member, Message, MessageId, UserId};
use redb::{Database, ReadableDatabase as _, ReadableTable as _, backends::InMemoryBackend};
use tracing::{info, warn};

use self::{
    codec::StoreErr,
    migrate::import_legacy_state,
    open::{OpenErr, bad_path, init_fresh, open_or_create},
    schema::{META, META_LEGACY_IMPORTED},
};
use crate::{Paths, PersistError, Persisted};

/// What [`ClientStore::open`] produced. A corrupt or unreadable database never stops the app: the
/// bad file is moved aside to `lobby.redb.bad-<local time>`, a fresh database opens in its place,
/// and `problem` surfaces as an Issue.
pub struct OpenedStore {
    pub store: ClientStore,
    pub persisted: Persisted,
    pub problem: Option<PersistError>,
}

/// Cached per-Lobby state loaded from `lobby.redb` before the WebSocket connects.
#[derive(Debug, Clone)]
pub struct LoadedLobbyCache {
    pub info: LobbyInfo,
    pub me: UserId,
    pub members: Vec<Member>,
    pub emotes: Vec<Emote>,
    pub cursor: u64,
    pub has_older: bool,
    pub messages: BTreeMap<MessageId, Arc<Message>>,
}

/// Shared handle to the client's `redb` database. Cheap to clone (`Arc`).
#[derive(Clone)]
pub struct ClientStore {
    pub(super) db: Arc<Database>,
    path: Option<Arc<Path>>,
    /// Monotonic counter for ordering device-state saves across background tasks and quit flushes.
    pub(super) next_gen: Arc<AtomicU64>,
    /// Last committed device-state generation; also serializes concurrent device-state writes.
    pub(super) written_gen: Arc<Mutex<u64>>,
    /// Set after any `Durability::None` cache commit until a durable commit promotes it.
    pub(super) cache_dirty: Arc<AtomicBool>,
}

impl std::fmt::Debug for ClientStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientStore")
            .field("path", &self.path)
            .finish()
    }
}

impl ClientStore {
    fn from_db(db: Database, path: Option<Arc<Path>>) -> Self {
        Self {
            db: Arc::new(db),
            path,
            next_gen: Arc::new(AtomicU64::new(0)),
            written_gen: Arc::new(Mutex::new(0)),
            cache_dirty: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Ephemeral in-memory `redb` store for unit tests and clients constructed without `Paths`.
    pub fn in_memory() -> Self {
        let db = Database::builder()
            .create_with_backend(InMemoryBackend::new())
            .expect("in-memory redb database");
        init_fresh(&db).expect("init in-memory redb schema");
        Self::from_db(db, None)
    }

    /// Opens `<data_dir>/lobby.redb`. Whenever a legacy `state.json` is present alongside it and
    /// has not yet been imported, imports it (plus any `cache/banner/*/meta.json`) once and
    /// renames `state.json` to `state.json.migrated`.
    pub fn open(paths: &Paths) -> OpenedStore {
        Self::open_at(paths.store_file(), Some(paths))
    }

    /// Opens a `redb` file at an explicit path (without looking for `state.json` unless `paths`
    /// is provided).
    pub fn open_at(path: PathBuf, paths: Option<&Paths>) -> OpenedStore {
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty())
            && let Err(e) = fs::create_dir_all(dir)
        {
            warn!(path = %path.display(), error = %e, "cannot create data directory; using memory store");
            return OpenedStore {
                store: Self::in_memory(),
                persisted: Persisted::default(),
                problem: Some(PersistError::Read(e)),
            };
        }

        let (mut store, mut problem) = match open_or_create(&path) {
            Ok(db) => (Self::from_db(db, Some(path.clone().into())), None),
            Err(OpenErr::Corrupt(reason)) => match recover_corrupt_file(&path, reason) {
                Ok((store, prob)) => (store, Some(prob)),
                Err(prob) => {
                    return OpenedStore {
                        store: Self::in_memory(),
                        persisted: Persisted::default(),
                        problem: Some(prob),
                    };
                }
            },
            Err(OpenErr::Io(e)) => {
                warn!(path = %path.display(), error = %e, "cannot open client store; using memory store");
                return OpenedStore {
                    store: Self::in_memory(),
                    persisted: Persisted::default(),
                    problem: Some(PersistError::Read(e)),
                };
            }
        };

        // Trigger legacy import whenever `state.json` still exists and has not already been
        // imported (`META_LEGACY_IMPORTED` guards against a failed rename overwriting newer state).
        if let Some(paths) = paths
            && paths.state_file().exists()
            && !store.is_legacy_imported()
            && let Some(p) = import_legacy_state(&store, paths)
            && problem.is_none()
        {
            problem = Some(p);
        }

        let persisted = match store.load_persisted_inner() {
            Ok(p) => {
                info!(lobbies = p.lobbies.len(), "client store loaded");
                p
            }
            Err(StoreErr::Decode(reason)) => {
                // Corrupt CBOR inside `APP_STATE` means this `lobby.redb` cannot be read or
                // updated cleanly: drop the handle, move it aside, and recreate a fresh store.
                drop(store);
                match recover_corrupt_file(&path, reason) {
                    Ok((fresh, prob)) => {
                        store = fresh;
                        if problem.is_none() {
                            problem = Some(prob);
                        }
                    }
                    Err(prob) => {
                        store = Self::in_memory();
                        if problem.is_none() {
                            problem = Some(prob);
                        }
                    }
                }
                Persisted::default()
            }
            Err(other) => {
                let err = PersistError::from(other);
                warn!(error = %err, "failed to read client store; starting from defaults");
                if problem.is_none() {
                    problem = Some(err);
                }
                Persisted::default()
            }
        };

        OpenedStore {
            store,
            persisted,
            problem,
        }
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    fn is_legacy_imported(&self) -> bool {
        let Ok(tx) = self.db.begin_read() else {
            return false;
        };
        let Ok(meta) = tx.open_table(META) else {
            return false;
        };
        meta.get(META_LEGACY_IMPORTED).ok().flatten().is_some()
    }
}

fn recover_corrupt_file(
    path: &Path,
    reason: String,
) -> Result<(ClientStore, PersistError), PersistError> {
    let moved_to = bad_path(path, chrono::Local::now().naive_local());
    let prob = match fs::rename(path, &moved_to) {
        Ok(()) => PersistError::Corrupt {
            moved_to,
            cause: reason,
        },
        Err(e) => PersistError::Read(e),
    };
    warn!(path = %path.display(), error = %prob, "client store is corrupt; starting fresh");
    match open_or_create(path) {
        Ok(db) => Ok((ClientStore::from_db(db, Some(path.into())), prob)),
        Err(e) => {
            warn!(path = %path.display(), error = ?e, "cannot recreate store; using memory store");
            Err(prob)
        }
    }
}
