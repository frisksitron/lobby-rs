//! Embedded `redb` storage: one serialized writer thread in `crate::domain`, and lock-free MVCC
//! concurrent readers everywhere else.

pub mod admission;
pub mod blobs;
pub mod codec;
pub mod emotes;
mod error;
pub mod messages;
pub mod push;
pub mod schema;
pub mod sessions;
pub mod settings;
#[cfg(test)]
mod tests;
pub mod users;

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

pub use error::DbError;
use lobby_protocol::{LobbyInstanceId, UnixMs};
use redb::{
    Database, DatabaseError, ReadOnlyDatabase, ReadTransaction, ReadableDatabase as _,
    ReadableTable as _, WriteTransaction,
};
use tracing::info;

use self::schema::{
    APP_ID, LOBBY_SETTINGS, LobbySettingsRow, META, META_APP_ID, META_SCHEMA_VERSION,
    SCHEMA_VERSION, SETTINGS_KEY,
};

#[derive(Debug, thiserror::Error)]
pub enum DbOpenError {
    #[error("database at {} is already open by another lobby-server", .path.display())]
    Locked { path: PathBuf },
    #[error("database at {} was not created by lobby-server", .path.display())]
    Foreign { path: PathBuf },
    #[error("database at {} failed its integrity check: {finding}", .path.display())]
    Integrity { path: PathBuf, finding: String },
    #[error("cannot create the database directory {}: {source}", .path.display())]
    Dir {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("cannot open the database at {}: {detail}", .path.display())]
    Open { path: PathBuf, detail: String },
    #[error("database schema version {found} is unsupported (expected {expected})")]
    UnsupportedSchema { found: u32, expected: u32 },
}

/// Shared handle to the `redb` database. Cloning is cheap (`Arc`); readers run lock-free MVCC
/// snapshots while `crate::domain` serializes every write transaction.
#[derive(Clone)]
pub struct Db {
    inner: Arc<Database>,
    #[cfg(feature = "test-support")]
    fast_writes: bool,
}

impl Db {
    /// Opens or initializes the `redb` file at `path`, refusing foreign files before writing a
    /// single byte, verifying the schema version, and running `redb`'s integrity check.
    pub fn open(path: &Path) -> Result<Db, DbOpenError> {
        Self::open_inner(path, false)
    }

    /// Test-only: opens `path` with `redb::Durability::None` on write transactions so parallel
    /// integration tests do not serialize behind OS `fsync` / `FlushFileBuffers`.
    #[cfg(feature = "test-support")]
    pub fn open_fast(path: &Path) -> Result<Db, DbOpenError> {
        Self::open_inner(path, true)
    }

    fn open_inner(path: &Path, fast_writes: bool) -> Result<Db, DbOpenError> {
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir).map_err(|source| DbOpenError::Dir {
                path: dir.to_owned(),
                source,
            })?;
        }
        let existed = match std::fs::metadata(path) {
            Ok(meta) if meta.len() == 0 => {
                // Treat a zero-byte placeholder file as fresh without clobbering non-empty files.
                std::fs::remove_file(path).map_err(|e| DbOpenError::Open {
                    path: path.to_owned(),
                    detail: e.to_string(),
                })?;
                false
            }
            Ok(_) => true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
            Err(e) => {
                return Err(DbOpenError::Open {
                    path: path.to_owned(),
                    detail: e.to_string(),
                });
            }
        };

        let existing = if existed {
            verify_existing_readonly(path)?
        } else {
            ExistingState::EmptyUninitialized
        };

        let mut db = if existed {
            Database::open(path).map_err(|e| map_open_err(path, e, true))?
        } else {
            Database::create(path).map_err(|e| map_open_err(path, e, false))?
        };

        let initialized = match existing {
            ExistingState::Initialized => true,
            ExistingState::EmptyUninitialized => false,
            ExistingState::NeedsRepair => {
                // `ReadOnlyDatabase::open` cannot run crash recovery on an uncleanly closed file;
                // `Database::open` above repaired it, so validate `META` now.
                let tx = db.begin_read().map_err(|e| DbOpenError::Open {
                    path: path.to_owned(),
                    detail: e.to_string(),
                })?;
                verify_meta_tx(path, &tx)?
            }
        };

        if !initialized {
            init_fresh(&db, fast_writes).map_err(|e| DbOpenError::Open {
                path: path.to_owned(),
                detail: e.to_string(),
            })?;
        } else {
            // Ensure tables added in newer versions exist on upgraded databases.
            let mut tx = db.begin_write().map_err(|e| DbOpenError::Open {
                path: path.to_owned(),
                detail: e.to_string(),
            })?;
            if fast_writes {
                tx.set_durability(redb::Durability::None)
                    .map_err(|e| DbOpenError::Open {
                        path: path.to_owned(),
                        detail: e.to_string(),
                    })?;
            }
            schema::ensure_tables(&tx).map_err(|e| DbOpenError::Open {
                path: path.to_owned(),
                detail: e.to_string(),
            })?;
            tx.commit().map_err(|e| DbOpenError::Open {
                path: path.to_owned(),
                detail: e.to_string(),
            })?;
        }

        let clean = db.check_integrity().map_err(|e| DbOpenError::Integrity {
            path: path.to_owned(),
            finding: e.to_string(),
        })?;
        if !clean {
            info!(path = %path.display(), "database repaired after unclean exit");
        }
        info!(path = %path.display(), fresh = !existed, "database ready");
        #[cfg(not(feature = "test-support"))]
        let _ = fast_writes;
        Ok(Db {
            inner: Arc::new(db),
            #[cfg(feature = "test-support")]
            fast_writes,
        })
    }

    pub fn read(&self) -> Result<ReadTransaction, DbError> {
        Ok(self.inner.begin_read()?)
    }

    /// Runs a read-only `redb` closure on Tokio's blocking pool so async HTTP/WS handlers and
    /// background jobs never stall Tokio worker threads.
    pub async fn read_async<T, F>(&self, f: F) -> Result<T, DbError>
    where
        T: Send + 'static,
        F: FnOnce(&Db) -> Result<T, DbError> + Send + 'static,
    {
        let db = self.clone();
        tokio::task::spawn_blocking(move || f(&db))
            .await
            .map_err(|e| DbError::Storage(format!("db read task failed: {e}")))?
    }

    pub fn write(&self) -> Result<WriteTransaction, DbError> {
        #[cfg_attr(not(feature = "test-support"), allow(unused_mut))]
        let mut tx = self.inner.begin_write()?;
        #[cfg(feature = "test-support")]
        if self.fast_writes {
            tx.set_durability(redb::Durability::None)
                .map_err(|e| DbError::Storage(e.to_string()))?;
        }
        Ok(tx)
    }

    pub fn ping(&self) -> bool {
        let Ok(tx) = self.inner.begin_read() else {
            return false;
        };
        let Ok(meta) = tx.open_table(META) else {
            return false;
        };
        meta.get(META_APP_ID)
            .ok()
            .flatten()
            .is_some_and(|v| v.value() == APP_ID)
    }

    pub fn instance_id(&self) -> Result<LobbyInstanceId, DbError> {
        let tx = self.read()?;
        let row = LOBBY_SETTINGS
            .get_read(&tx, SETTINGS_KEY)?
            .ok_or_else(|| DbError::Corrupt("missing lobby_settings row".into()))?;
        Ok(row.instance_id)
    }
}

fn map_open_err(path: &Path, err: DatabaseError, existed: bool) -> DbOpenError {
    match err {
        DatabaseError::DatabaseAlreadyOpen => DbOpenError::Locked {
            path: path.to_owned(),
        },
        DatabaseError::Storage(redb::StorageError::Corrupted(_))
        | DatabaseError::UpgradeRequired(_)
            if existed =>
        {
            DbOpenError::Foreign {
                path: path.to_owned(),
            }
        }
        DatabaseError::Storage(redb::StorageError::Io(ref io))
            if existed
                && matches!(
                    io.kind(),
                    std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::InvalidData
                ) =>
        {
            DbOpenError::Foreign {
                path: path.to_owned(),
            }
        }
        other => DbOpenError::Open {
            path: path.to_owned(),
            detail: other.to_string(),
        },
    }
}

enum ExistingState {
    Initialized,
    EmptyUninitialized,
    NeedsRepair,
}

/// Validates an existing file without modifying it. Clean foreign files and junk bytes are
/// rejected read-only; an uncleanly closed `redb` file returns `NeedsRepair` so `Database::open`
/// can recover it before `META` is validated.
fn verify_existing_readonly(path: &Path) -> Result<ExistingState, DbOpenError> {
    let db = match ReadOnlyDatabase::open(path) {
        Ok(db) => db,
        Err(DatabaseError::RepairAborted) => return Ok(ExistingState::NeedsRepair),
        Err(e) => return Err(map_open_err(path, e, true)),
    };
    let tx = db.begin_read().map_err(|e| DbOpenError::Open {
        path: path.to_owned(),
        detail: e.to_string(),
    })?;
    if verify_meta_tx(path, &tx)? {
        Ok(ExistingState::Initialized)
    } else {
        Ok(ExistingState::EmptyUninitialized)
    }
}

fn verify_meta_tx(path: &Path, tx: &ReadTransaction) -> Result<bool, DbOpenError> {
    let foreign = || DbOpenError::Foreign {
        path: path.to_owned(),
    };
    let meta = match tx.open_table(META) {
        Ok(meta) => meta,
        Err(redb::TableError::TableDoesNotExist(_)) => {
            let empty = tx.list_tables().map_err(|_| foreign())?.next().is_none();
            return if empty { Ok(false) } else { Err(foreign()) };
        }
        Err(_) => return Err(foreign()),
    };
    let app_id = meta
        .get(META_APP_ID)
        .map_err(|_| foreign())?
        .ok_or_else(foreign)?;
    if app_id.value() != APP_ID {
        return Err(foreign());
    }
    let ver_bytes = meta
        .get(META_SCHEMA_VERSION)
        .map_err(|_| foreign())?
        .ok_or_else(foreign)?;
    let ver: [u8; 4] = ver_bytes.value().try_into().map_err(|_| foreign())?;
    let found = u32::from_le_bytes(ver);
    if found != SCHEMA_VERSION {
        return Err(DbOpenError::UnsupportedSchema {
            found,
            expected: SCHEMA_VERSION,
        });
    }
    Ok(true)
}

fn init_fresh(db: &Database, fast_writes: bool) -> Result<(), DbError> {
    let mut tx = db.begin_write()?;
    if fast_writes {
        tx.set_durability(redb::Durability::None)
            .map_err(|e| DbError::Storage(e.to_string()))?;
    }
    schema::ensure_tables(&tx)?;
    {
        let mut meta = tx.open_table(META)?;
        meta.insert(META_APP_ID, APP_ID)?;
        meta.insert(META_SCHEMA_VERSION, SCHEMA_VERSION.to_le_bytes().as_slice())?;
    }
    let now = UnixMs::now();
    {
        let mut settings = LOBBY_SETTINGS.open_write(&tx)?;
        LOBBY_SETTINGS.insert_in(
            &mut settings,
            SETTINGS_KEY,
            &LobbySettingsRow {
                instance_id: LobbyInstanceId::random(),
                icon_blob_id: None,
                default_avatar_blob_id: None,
                owner_id: None,
                created_at: now,
                updated_at: now,
            },
        )?;
    }
    tx.commit()?;
    Ok(())
}
