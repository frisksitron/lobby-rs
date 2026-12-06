// UniFFI proc-macro scaffolding expands `extern "C"` and unsafe FFI conversions.
#![allow(unsafe_code)]

//! Thin UniFFI facade over `lobby-client` for mobile clients.
//!
//! Owns the Tokio runtime and translates `EntryHandle` and `SessionHandle` snapshots into flat
//! UniFFI records so mobile views stay presentation-only and never re-decide client rules.

#[cfg(target_os = "android")]
mod android_jni;
mod entry;
mod session;

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
};

use lobby_client::{
    Client, EmoteCache, HttpPolicy, LobbyOrigin, LobbyState, MediaCache, Paths, Persisted,
    StateFile, TokenStore, TokenStoreError, Variant,
};
use lobby_protocol::{BlobId, SessionTokens, SevenTvId};

pub use crate::{
    entry::{
        EntryListener, MobileEntry, MobileEntryStep, MobileEntryView, MobileResend, MobileSaid,
        MobileSaidKind,
    },
    session::{
        MobileAccessRequest, MobileAttachment, MobileEmote, MobileMember, MobileMessage,
        MobilePendingMessage, MobilePhase, MobilePresence, MobileSession, MobileSessionSnapshot,
        MobileVoicePhase, MobileVoiceState, SessionListener,
    },
};

uniffi::setup_scaffolding!();

#[derive(Debug, Clone, thiserror::Error, uniffi::Error)]
pub enum FfiError {
    #[error("{detail}")]
    Runtime { detail: String },
    #[error("{detail}")]
    Client { detail: String },
    #[error("{detail}")]
    Origin { detail: String },
    #[error("{detail}")]
    TokenStore { detail: String },
    #[error("{detail}")]
    Persist { detail: String },
}

/// Platform token storage implemented on Kotlin/Swift (Android Keystore, iOS Keychain).
#[uniffi::export(with_foreign)]
pub trait MobileTokenStore: Send + Sync {
    fn load(&self, origin: String) -> Result<Option<String>, FfiError>;
    fn save(&self, origin: String, tokens_json: String) -> Result<(), FfiError>;
    fn clear(&self, origin: String) -> Result<(), FfiError>;
}

struct ForeignTokenStore(Arc<dyn MobileTokenStore>);

impl TokenStore for ForeignTokenStore {
    fn load(&self, origin: &LobbyOrigin) -> Result<Option<SessionTokens>, TokenStoreError> {
        let raw = self
            .0
            .load(origin.as_str().to_owned())
            .map_err(|e| TokenStoreError::Unavailable(e.to_string()))?;
        raw.map(|json| {
            serde_json::from_str(&json).map_err(|e| {
                TokenStoreError::Unavailable(format!("stored tokens are unreadable: {e}"))
            })
        })
        .transpose()
    }

    fn save(&self, origin: &LobbyOrigin, tokens: &SessionTokens) -> Result<(), TokenStoreError> {
        let json = serde_json::to_string(tokens).expect("tokens serialize");
        self.0
            .save(origin.as_str().to_owned(), json)
            .map_err(|e| TokenStoreError::Unavailable(e.to_string()))
    }

    fn clear(&self, origin: &LobbyOrigin) -> Result<(), TokenStoreError> {
        self.0
            .clear(origin.as_str().to_owned())
            .map_err(|e| TokenStoreError::Unavailable(e.to_string()))
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct MobileLobby {
    pub origin: String,
    pub name: String,
    pub icon_blob_id: Option<String>,
    pub upload_max_bytes: u64,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct MobileLobbyProbe {
    pub origin: String,
    pub name: String,
    pub set_up: bool,
    pub join_requests_enabled: bool,
    pub protocol_version: u32,
}

pub(crate) struct PersistedStore {
    file: StateFile,
    state: Mutex<(u64, Persisted)>,
}

impl PersistedStore {
    fn load(paths: &Paths) -> Self {
        let file = StateFile::new(paths);
        let loaded = file.load();
        Self {
            file,
            state: Mutex::new((0, loaded.state)),
        }
    }

    pub(crate) fn update(&self, mutate: impl FnOnce(&mut Persisted)) -> Result<(), FfiError> {
        let (generation, snapshot) = {
            let mut guard = lock(&self.state);
            guard.0 += 1;
            mutate(&mut guard.1);
            (guard.0, guard.1.clone())
        };
        let _ = self
            .file
            .write(generation, &snapshot)
            .map_err(|e| FfiError::Persist {
                detail: e.to_string(),
            })?;
        Ok(())
    }

    fn snapshot(&self) -> Persisted {
        lock(&self.state).1.clone()
    }
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Composition root for mobile clients: owns the Tokio runtime, HTTP client, and persisted Lobbies.
#[derive(uniffi::Object)]
pub struct LobbyCore {
    rt: tokio::runtime::Runtime,
    client: Client,
    paths: Paths,
    emotes: EmoteCache,
    media_caches: Mutex<HashMap<LobbyOrigin, MediaCache>>,
    last_states: Arc<Mutex<HashMap<LobbyOrigin, Arc<LobbyState>>>>,
    persisted: Arc<PersistedStore>,
    policy: HttpPolicy,
}

#[uniffi::export]
impl LobbyCore {
    #[uniffi::constructor]
    pub fn new(
        data_dir: String,
        allow_http: bool,
        token_store: Arc<dyn MobileTokenStore>,
    ) -> Result<Arc<Self>, FfiError> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("lobby-mobile")
            .build()
            .map_err(|e| FfiError::Runtime {
                detail: e.to_string(),
            })?;
        let paths = Paths::resolve(None, Some(&PathBuf::from(&data_dir))).map_err(|e| {
            FfiError::Persist {
                detail: e.to_string(),
            }
        })?;
        let persisted = Arc::new(PersistedStore::load(&paths));
        let policy = HttpPolicy::from_allow_http(allow_http);
        let store: Arc<dyn TokenStore> = Arc::new(ForeignTokenStore(token_store));
        let client =
            Client::new(rt.handle().clone(), store, policy).map_err(|e| FfiError::Client {
                detail: e.to_string(),
            })?;
        let emotes = client.emotes(&paths);
        Ok(Arc::new(Self {
            rt,
            client,
            paths,
            emotes,
            media_caches: Mutex::new(HashMap::new()),
            last_states: Arc::new(Mutex::new(HashMap::new())),
            persisted,
            policy,
        }))
    }

    pub fn client_version(&self) -> String {
        env!("CARGO_PKG_VERSION").to_owned()
    }

    pub fn saved_lobbies(&self) -> Vec<MobileLobby> {
        self.persisted
            .snapshot()
            .lobbies
            .into_iter()
            .map(|lobby| MobileLobby {
                origin: lobby.origin.as_str().to_owned(),
                name: lobby.name,
                icon_blob_id: lobby.icon.map(|id| id.as_str().to_owned()),
                upload_max_bytes: lobby.upload_max_bytes,
            })
            .collect()
    }

    pub fn last_active_origin(&self) -> Option<String> {
        self.persisted
            .snapshot()
            .last_active
            .map(|origin| origin.as_str().to_owned())
    }

    pub fn remove_saved_lobby(&self, origin: String) -> Result<(), FfiError> {
        let parsed = LobbyOrigin::parse(&origin, self.policy).map_err(|e| FfiError::Origin {
            detail: e.to_string(),
        })?;
        lock(&self.last_states).remove(&parsed);
        self.persisted.update(|state| {
            state.remove(&parsed);
        })
    }

    pub fn unsent_draft(&self, origin: String) -> String {
        let Ok(parsed) = LobbyOrigin::parse(&origin, self.policy) else {
            return String::new();
        };
        self.persisted
            .snapshot()
            .unsent
            .get(&parsed)
            .cloned()
            .unwrap_or_default()
    }

    pub fn save_unsent_draft(&self, origin: String, text: String) {
        let Ok(parsed) = LobbyOrigin::parse(&origin, self.policy) else {
            return;
        };
        let _ = self.persisted.update(|state| {
            if text.is_empty() {
                state.unsent.remove(&parsed);
            } else {
                state.unsent.insert(parsed, text);
            }
        });
    }

    pub fn has_session(&self, origin: String) -> Result<bool, FfiError> {
        let parsed = LobbyOrigin::parse(&origin, self.policy).map_err(|e| FfiError::Origin {
            detail: e.to_string(),
        })?;
        let task = self.client.has_session(&parsed);
        self.rt
            .block_on(task)
            .map_err(|e| FfiError::Runtime {
                detail: e.to_string(),
            })?
            .map_err(|e| FfiError::TokenStore {
                detail: e.to_string(),
            })
    }

    /// Probes a Lobby address directly over HTTPS/HTTP and returns its public `LobbyInfo`.
    pub fn probe_lobby(&self, address: String) -> Result<MobileLobbyProbe, FfiError> {
        let parsed = LobbyOrigin::parse(&address, self.policy).map_err(|e| FfiError::Origin {
            detail: e.to_string(),
        })?;
        let task = self.client.lobby_info(&parsed);
        let info = self
            .rt
            .block_on(task)
            .map_err(|e| FfiError::Runtime {
                detail: e.to_string(),
            })?
            .map_err(|e| FfiError::Client {
                detail: e.to_string(),
            })?;
        Ok(MobileLobbyProbe {
            origin: parsed.as_str().to_owned(),
            name: info.name,
            set_up: info.set_up,
            join_requests_enabled: info.join_requests_enabled,
            protocol_version: info.protocol_version,
        })
    }

    pub fn start_entry(&self, listener: Arc<dyn EntryListener>) -> Arc<MobileEntry> {
        entry::start(
            self.rt.handle(),
            &self.client,
            self.persisted.clone(),
            listener,
        )
    }

    pub fn connect_lobby(
        &self,
        origin: String,
        listener: Arc<dyn SessionListener>,
    ) -> Result<Arc<MobileSession>, FfiError> {
        let parsed = LobbyOrigin::parse(&origin, self.policy).map_err(|e| FfiError::Origin {
            detail: e.to_string(),
        })?;
        let _ = self.persisted.update(|state| {
            state.last_active = Some(parsed.clone());
        });
        let cached = lock(&self.last_states).get(&parsed).cloned();
        let stored = self
            .rt
            .block_on(self.client.stored_session(&parsed))
            .ok()
            .and_then(Result::ok)
            .flatten();
        Ok(session::start(
            self.rt.handle(),
            &self.client,
            self.persisted.clone(),
            self.last_states.clone(),
            parsed,
            stored,
            cached,
            listener,
        ))
    }

    /// Fetches a media blob (banner, preview, or full attachment) via `lobby-client`'s disk
    /// `MediaCache` and returns its cached file path. Pass `full_size = 0` for `Variant::Square`
    /// (Member banners and Lobby icons).
    pub fn fetch_media_path(
        &self,
        origin: String,
        blob_id: String,
        preview: bool,
        full_size: u64,
    ) -> Result<String, FfiError> {
        let parsed = LobbyOrigin::parse(&origin, self.policy).map_err(|e| FfiError::Origin {
            detail: e.to_string(),
        })?;
        let blob: BlobId =
            blob_id
                .parse()
                .map_err(|e: lobby_protocol::IdError| FfiError::Client {
                    detail: e.to_string(),
                })?;
        let cache = {
            let mut map = lock(&self.media_caches);
            map.entry(parsed.clone())
                .or_insert_with(|| self.client.media(&parsed, &self.paths))
                .clone()
        };
        let variant = if preview {
            Variant::Preview
        } else if full_size > 0 {
            Variant::Full { size: full_size }
        } else {
            Variant::Square
        };
        let task = cache.file(&blob, variant);
        let path = self
            .rt
            .block_on(task)
            .map_err(|e| FfiError::Runtime {
                detail: e.to_string(),
            })?
            .map_err(|e| FfiError::Client {
                detail: e.to_string(),
            })?;
        Ok(path.to_string_lossy().into_owned())
    }

    /// Fetches a 7TV emote via `lobby-client`'s disk `EmoteCache` and returns its cached file path.
    pub fn fetch_emote_path(&self, seven_tv_id: String) -> Result<String, FfiError> {
        let id = SevenTvId::parse(&seven_tv_id).map_err(|e| FfiError::Client {
            detail: e.to_string(),
        })?;
        let task = self.emotes.file(&id);
        let path = self
            .rt
            .block_on(task)
            .map_err(|e| FfiError::Runtime {
                detail: e.to_string(),
            })?
            .map_err(|e| FfiError::Client {
                detail: e.to_string(),
            })?;
        Ok(path.to_string_lossy().into_owned())
    }

    /// Fetches a small cached media blob (Member banner, Lobby banner, or attachment preview) from
    /// disk or the Lobby server via `lobby-client`'s `MediaCache`.
    pub fn fetch_media_bytes(
        &self,
        origin: String,
        blob_id: String,
        preview: bool,
    ) -> Result<Vec<u8>, FfiError> {
        let path = self.fetch_media_path(origin, blob_id, preview, 0)?;
        std::fs::read(&path).map_err(|e| FfiError::Persist {
            detail: e.to_string(),
        })
    }
}
