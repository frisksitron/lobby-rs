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
    Capabilities, Client, ClientStore, Compressor, CompressorAmount, DspConfig, DspControl,
    EmoteCache, HttpPolicy, LobbyOrigin, MediaCache, NoiseEngine, NoiseSuppression, Paths,
    SevenTvEmote, SevenTvLookup, TokenStore, TokenStoreError, Variant,
    banner::{BannerFraming, BannerSource},
    copy, os_toast,
};
use lobby_protocol::{
    BlobId, MessageId, MessageSend, NotificationLevel, PushSubscriptionRequest, PushToken,
    SendNonce, SessionTokens, SevenTvId,
};

pub use crate::{
    entry::{
        EntryListener, MobileChip, MobileChipState, MobileEntry, MobileEntryStep, MobileEntryView,
        MobileResend, MobileSaid, MobileSaidKind, MobileStage,
    },
    session::{
        MobileAccessRequest, MobileAttachment, MobileCapabilities, MobileDraftAttachment,
        MobileDraftStatus, MobileEmote, MobileHistoryStatus, MobileMember, MobileMessage,
        MobilePendingAttachment, MobilePendingMessage, MobilePhase, MobilePresence, MobileReaction,
        MobileSearchState, MobileSession, MobileSessionEvent, MobileSessionSnapshot,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum MobileNotificationLevel {
    Mentions,
    All,
    Muted,
}

impl From<NotificationLevel> for MobileNotificationLevel {
    fn from(level: NotificationLevel) -> Self {
        match level {
            NotificationLevel::Mentions => Self::Mentions,
            NotificationLevel::All => Self::All,
            NotificationLevel::Muted => Self::Muted,
        }
    }
}

impl From<MobileNotificationLevel> for NotificationLevel {
    fn from(level: MobileNotificationLevel) -> Self {
        match level {
            MobileNotificationLevel::Mentions => Self::Mentions,
            MobileNotificationLevel::All => Self::All,
            MobileNotificationLevel::Muted => Self::Muted,
        }
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct MobileNotificationPreview {
    pub lobby_origin: String,
    pub lobby_name: String,
    pub author_name: String,
    pub title: String,
    pub body: String,
    pub kind: String,
    pub message_id: Option<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct MobileLobby {
    pub origin: String,
    pub name: String,
    pub icon_blob_id: Option<String>,
    pub upload_max_bytes: u64,
    pub capabilities: MobileCapabilities,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum MobileNoiseEngine {
    Gentle,
    Standard,
    Strong,
}

impl From<NoiseEngine> for MobileNoiseEngine {
    fn from(engine: NoiseEngine) -> Self {
        match engine {
            NoiseEngine::Webrtc => Self::Gentle,
            NoiseEngine::Rnnoise => Self::Standard,
            NoiseEngine::Dpdfnet => Self::Strong,
        }
    }
}

impl From<MobileNoiseEngine> for NoiseEngine {
    fn from(engine: MobileNoiseEngine) -> Self {
        match engine {
            MobileNoiseEngine::Gentle => Self::Webrtc,
            MobileNoiseEngine::Standard => Self::Rnnoise,
            MobileNoiseEngine::Strong => Self::Dpdfnet,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct MobileVoiceSettings {
    pub noise_suppression: bool,
    pub noise_engine: MobileNoiseEngine,
    pub echo_cancellation: bool,
    pub compressor: bool,
    pub compressor_amount: u8,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct MobileSevenTvEmote {
    pub seven_tv_id: String,
    pub name: String,
    pub sanitized_name: Option<String>,
    pub width: u32,
    pub height: u32,
    pub animated: bool,
}

impl From<SevenTvEmote> for MobileSevenTvEmote {
    fn from(emote: SevenTvEmote) -> Self {
        let sanitized_name =
            lobby_client::sanitize_emote_name(&emote.name).map(|n| n.as_str().to_owned());
        Self {
            seven_tv_id: emote.id.as_str().to_owned(),
            name: emote.name,
            sanitized_name,
            width: u32::from(emote.width),
            height: u32::from(emote.height),
            animated: emote.animated,
        }
    }
}

#[derive(Debug, Clone, uniffi::Enum)]
pub enum MobileSevenTvLookup {
    Emote {
        emote: MobileSevenTvEmote,
    },
    Set {
        name: String,
        emotes: Vec<MobileSevenTvEmote>,
    },
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct MobileLobbyProbe {
    pub origin: String,
    pub name: String,
    pub set_up: bool,
    pub join_requests_enabled: bool,
    pub protocol_version: u32,
    pub capabilities: MobileCapabilities,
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
    store: ClientStore,
    policy: HttpPolicy,
    dsp: DspControl,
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
        let store = ClientStore::open(&paths).store;
        let policy = HttpPolicy::from_allow_http(allow_http);
        let tokens: Arc<dyn TokenStore> = Arc::new(ForeignTokenStore(token_store));
        let client = Client::new(rt.handle().clone(), tokens, policy)
            .map_err(|e| FfiError::Client {
                detail: e.to_string(),
            })?
            .with_store(store.clone());
        let emotes = client.emotes(&paths);
        let settings = store.load_persisted().unwrap_or_default().settings;
        let dsp = DspControl::new(DspConfig::from(&settings));
        Ok(Arc::new(Self {
            rt,
            client,
            paths,
            emotes,
            media_caches: Mutex::new(HashMap::new()),
            store,
            policy,
            dsp,
        }))
    }

    pub fn client_version(&self) -> String {
        env!("CARGO_PKG_VERSION").to_owned()
    }

    pub fn saved_lobbies(&self) -> Vec<MobileLobby> {
        self.store
            .load_persisted()
            .unwrap_or_default()
            .lobbies
            .into_iter()
            .map(|lobby| MobileLobby {
                origin: lobby.origin.as_str().to_owned(),
                name: lobby.name,
                icon_blob_id: lobby.icon.map(|id| id.as_str().to_owned()),
                upload_max_bytes: lobby.upload_max_bytes,
                capabilities: Capabilities::from_advertised(&lobby.capabilities).into(),
            })
            .collect()
    }

    pub fn last_active_origin(&self) -> Option<String> {
        self.store
            .load_persisted()
            .unwrap_or_default()
            .last_active
            .map(|origin| origin.as_str().to_owned())
    }

    pub fn remove_saved_lobby(&self, origin: String) -> Result<(), FfiError> {
        let parsed = LobbyOrigin::parse(&origin, self.policy).map_err(|e| FfiError::Origin {
            detail: e.to_string(),
        })?;
        self.store
            .remove_lobby(&parsed)
            .map(|_| ())
            .map_err(|e| FfiError::Persist {
                detail: e.to_string(),
            })
    }

    pub fn unsent_draft(&self, origin: String) -> String {
        let Ok(parsed) = LobbyOrigin::parse(&origin, self.policy) else {
            return String::new();
        };
        self.store
            .load_persisted()
            .unwrap_or_default()
            .unsent
            .get(&parsed)
            .cloned()
            .unwrap_or_default()
    }

    pub fn save_unsent_draft(&self, origin: String, text: String) {
        let Ok(parsed) = LobbyOrigin::parse(&origin, self.policy) else {
            return;
        };
        let _ = self.store.set_unsent(&parsed, &text);
    }

    pub fn notification_level(&self, origin: String) -> MobileNotificationLevel {
        let Ok(parsed) = LobbyOrigin::parse(&origin, self.policy) else {
            return MobileNotificationLevel::Mentions;
        };
        self.store
            .load_persisted()
            .unwrap_or_default()
            .notification_level(&parsed)
            .into()
    }

    pub fn set_notification_level(&self, origin: String, level: MobileNotificationLevel) {
        let Ok(parsed) = LobbyOrigin::parse(&origin, self.policy) else {
            return;
        };
        let _ = self.store.set_notification_level(&parsed, level.into());
    }

    pub fn voice_settings(&self) -> MobileVoiceSettings {
        let settings = self.store.load_persisted().unwrap_or_default().settings;
        MobileVoiceSettings {
            noise_suppression: settings.noise_suppression.on,
            noise_engine: settings.noise_suppression.engine.into(),
            echo_cancellation: settings.echo_cancellation,
            compressor: settings.compressor.on,
            compressor_amount: settings.compressor.amount.get(),
        }
    }

    pub fn set_voice_settings(&self, next: MobileVoiceSettings) {
        let mut settings = self.store.load_persisted().unwrap_or_default().settings;
        settings.noise_suppression = NoiseSuppression {
            on: next.noise_suppression,
            engine: next.noise_engine.into(),
        };
        settings.echo_cancellation = next.echo_cancellation;
        settings.compressor = Compressor {
            on: next.compressor,
            amount: CompressorAmount::new(next.compressor_amount),
        };
        self.dsp.set(DspConfig::from(&settings));
        let _ = self.store.set_settings(&settings);
    }

    pub fn seen_message_id(&self, origin: String) -> Option<String> {
        let parsed = LobbyOrigin::parse(&origin, self.policy).ok()?;
        self.store
            .load_persisted()
            .unwrap_or_default()
            .seen
            .get(&parsed)
            .map(|id| id.get().to_string())
    }

    pub fn mark_seen(&self, origin: String, message_id: String) {
        let Ok(parsed) = LobbyOrigin::parse(&origin, self.policy) else {
            return;
        };
        let Some(id) = message_id
            .parse::<i64>()
            .ok()
            .and_then(|n| MessageId::new(n).ok())
        else {
            return;
        };
        let _ = self.store.set_seen(&parsed, id);
    }

    /// Searches 7TV emotes (empty query returns popular emotes).
    pub fn search_seven_tv(
        &self,
        query: String,
        limit: u32,
    ) -> Result<Vec<MobileSevenTvEmote>, FfiError> {
        let task = self.client.seventv().search(query, limit);
        let items = self
            .rt
            .block_on(task)
            .map_err(|e| FfiError::Runtime {
                detail: e.to_string(),
            })?
            .map_err(|e| FfiError::Client {
                detail: e.to_string(),
            })?;
        Ok(items.into_iter().map(MobileSevenTvEmote::from).collect())
    }

    /// Looks up a pasted 7TV emote URL, emote-set URL, `"global"`, or raw 7TV ID.
    pub fn lookup_seven_tv(&self, input: String) -> Result<MobileSevenTvLookup, FfiError> {
        let task = self.client.seventv().lookup(&input);
        let found = self
            .rt
            .block_on(task)
            .map_err(|e| FfiError::Runtime {
                detail: e.to_string(),
            })?
            .map_err(|e| FfiError::Client {
                detail: e.to_string(),
            })?;
        Ok(match found {
            SevenTvLookup::Emote(emote) => MobileSevenTvLookup::Emote {
                emote: emote.into(),
            },
            SevenTvLookup::Set { name, emotes } => MobileSevenTvLookup::Set {
                name,
                emotes: emotes.into_iter().map(MobileSevenTvEmote::from).collect(),
            },
        })
    }

    /// Crops and encodes a chosen image to Lobby's canonical 6:1 (`720x120`) banner JPEG.
    pub fn encode_banner_jpeg(
        &self,
        bytes: Vec<u8>,
        zoom: f32,
        pan_x: f32,
        pan_y: f32,
    ) -> Result<Vec<u8>, FfiError> {
        let source = BannerSource::from_bytes("banner".to_owned(), &bytes).map_err(|e| {
            FfiError::Client {
                detail: e.to_string(),
            }
        })?;
        let framing = BannerFraming { zoom, pan_x, pan_y };
        let encoded = source.encode_jpeg(framing).map_err(|e| FfiError::Client {
            detail: e.to_string(),
        })?;
        Ok(encoded.to_vec())
    }

    /// Registers or updates this device's push subscription on the Lobby using its saved level.
    pub fn sync_push_subscription(
        &self,
        origin: String,
        device_id: String,
        endpoint: String,
        token: String,
    ) -> Result<(), FfiError> {
        let parsed = LobbyOrigin::parse(&origin, self.policy).map_err(|e| FfiError::Origin {
            detail: e.to_string(),
        })?;
        let level = self
            .store
            .load_persisted()
            .unwrap_or_default()
            .notification_level(&parsed);
        let req = PushSubscriptionRequest {
            device_id: device_id.into(),
            endpoint: endpoint.into(),
            token: PushToken::new(token),
            level,
        };
        let task = self.client.put_push_subscription(&parsed, req);
        self.rt
            .block_on(task)
            .map_err(|e| FfiError::Runtime {
                detail: e.to_string(),
            })?
            .map_err(|e| FfiError::Client {
                detail: e.to_string(),
            })
    }

    /// Removes this device's push subscription from the Lobby (e.g., on Sign Out).
    pub fn unregister_push_subscription(
        &self,
        origin: String,
        device_id: String,
    ) -> Result<(), FfiError> {
        let parsed = LobbyOrigin::parse(&origin, self.policy).map_err(|e| FfiError::Origin {
            detail: e.to_string(),
        })?;
        let task = self.client.delete_push_subscription(&parsed, device_id);
        self.rt
            .block_on(task)
            .map_err(|e| FfiError::Runtime {
                detail: e.to_string(),
            })?
            .map_err(|e| FfiError::Client {
                detail: e.to_string(),
            })
    }

    /// Resolves an opaque push wake-up (`lobby_instance_id`, `kind`, optional `message_id`) by
    /// fetching the Message directly from the matching saved Lobby over HTTPS.
    pub fn fetch_notification_preview(
        &self,
        lobby_instance_id: String,
        kind: String,
        message_id: Option<String>,
    ) -> Result<Option<MobileNotificationPreview>, FfiError> {
        let persisted = self.store.load_persisted().unwrap_or_default();
        let Some(lobby) = persisted
            .lobbies
            .iter()
            .find(|l| l.instance_id.as_str() == lobby_instance_id)
        else {
            return Ok(None);
        };
        let origin = lobby.origin.clone();
        let level = persisted.notification_level(&origin);
        match level {
            NotificationLevel::Muted => return Ok(None),
            NotificationLevel::Mentions if kind == "message" => return Ok(None),
            NotificationLevel::Mentions | NotificationLevel::All => {}
        }
        let lobby_name = lobby.name.clone();
        let many = persisted.lobbies.len() > 1;
        let title_lobby = many
            .then_some(lobby_name.as_str())
            .filter(|n| !n.is_empty());

        if kind == "access_request" {
            return Ok(Some(MobileNotificationPreview {
                lobby_origin: origin.as_str().to_owned(),
                lobby_name: lobby_name.clone(),
                author_name: lobby_name,
                title: "Ask to Join".to_owned(),
                body: "Someone asked to join. Tap to Vouch or Decline.".to_owned(),
                kind,
                message_id: None,
            }));
        }

        let Some(raw_id) = message_id else {
            return Ok(None);
        };
        let id = raw_id
            .parse::<i64>()
            .ok()
            .and_then(|n| MessageId::new(n).ok())
            .ok_or_else(|| FfiError::Client {
                detail: "invalid messageId".into(),
            })?;
        let task = self.client.fetch_message(&origin, id);
        let msg = self
            .rt
            .block_on(task)
            .map_err(|e| FfiError::Runtime {
                detail: e.to_string(),
            })?
            .map_err(|e| FfiError::Client {
                detail: e.to_string(),
            })?;
        let author = msg.author.username.clone();
        let title = match kind.as_str() {
            "mention" => copy::mention_toast_title(&author, title_lobby),
            "reply" => copy::reply_toast_title(&author, title_lobby),
            _ => copy::message_toast_title(&author, title_lobby),
        };
        let body = os_toast::message_body(&msg);
        Ok(Some(MobileNotificationPreview {
            lobby_origin: origin.as_str().to_owned(),
            lobby_name,
            author_name: author,
            title,
            body,
            kind,
            message_id: Some(msg.id.get().to_string()),
        }))
    }

    /// Sends a quick reply over REST without opening an SSE stream (used by Android inline reply).
    pub fn send_quick_reply(
        &self,
        origin: String,
        reply_to_id: Option<String>,
        content: String,
    ) -> Result<(), FfiError> {
        let parsed = LobbyOrigin::parse(&origin, self.policy).map_err(|e| FfiError::Origin {
            detail: e.to_string(),
        })?;
        let trimmed = content.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        let reply_to = reply_to_id
            .as_deref()
            .and_then(|s| s.parse::<i64>().ok())
            .and_then(|n| MessageId::new(n).ok());
        let nonce_raw = format!(
            "qr_{:016x}{:016x}",
            rand::random::<u64>(),
            rand::random::<u64>()
        );
        let nonce: SendNonce =
            nonce_raw
                .parse()
                .map_err(|e: lobby_protocol::IdError| FfiError::Client {
                    detail: e.to_string(),
                })?;
        let body = MessageSend {
            nonce,
            content: trimmed.to_owned(),
            attachment_ids: Vec::new(),
            reply_to,
        };
        let task = self.client.send_message_rest(&parsed, body);
        self.rt
            .block_on(task)
            .map_err(|e| FfiError::Runtime {
                detail: e.to_string(),
            })?
            .map_err(|e| FfiError::Client {
                detail: e.to_string(),
            })?;
        Ok(())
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
            name: info.name.into_string(),
            set_up: info.set_up,
            join_requests_enabled: info.join_requests_enabled,
            protocol_version: info.protocol_version,
            capabilities: Capabilities::from_advertised(&info.capabilities).into(),
        })
    }

    pub fn start_entry(&self, listener: Arc<dyn EntryListener>) -> Arc<MobileEntry> {
        entry::start(self.rt.handle(), &self.client, self.store.clone(), listener)
    }

    pub fn connect_lobby(
        &self,
        origin: String,
        listener: Arc<dyn SessionListener>,
    ) -> Result<Arc<MobileSession>, FfiError> {
        let parsed = LobbyOrigin::parse(&origin, self.policy).map_err(|e| FfiError::Origin {
            detail: e.to_string(),
        })?;
        let _ = self.store.set_last_active(Some(&parsed));
        let stored = self
            .rt
            .block_on(self.client.stored_session(&parsed))
            .ok()
            .and_then(Result::ok)
            .flatten();
        Ok(session::start(
            self.rt.handle(),
            &self.client,
            self.store.clone(),
            self.dsp.clone(),
            parsed,
            stored,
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
