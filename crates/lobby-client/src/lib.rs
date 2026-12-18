//! The Lobby client without pixels. GPUI-free.
//!
//! The public API is runtime-agnostic by construction: outside [`testing`] nothing here
//! is a `pub async fn` or a reactor-bound future. Every entry point that does IO spawns on the
//! runtime handle given to [`Client::new`] and returns a [`ClientTask`] or a channel, which a
//! GPUI executor may await without a Tokio reactor.

mod api;
mod atomic;
pub mod banner;
mod client;
pub mod compose;
mod connection;
pub mod copy;
pub mod drafts;
pub mod emote_cache;
mod entry;
pub mod files;
pub mod ink;
pub mod issues;
pub mod links;
pub mod media;
pub mod media_cache;
pub mod message_text;
mod netwatch;
mod origin;
pub mod os_toast;
mod paths;
mod persist;
mod session;
mod settings;
pub mod seventv;
pub mod state;
mod store;
mod task;
mod time;
mod tokens;
pub mod update;
mod volume;

#[cfg(feature = "test-support")]
pub mod testing;

pub use api::{ApiError, ApiKind, LobbyInfoError, Page};
pub use client::{BuildError, Client, StoredSession};
pub use connection::{ConnError, Connection, Phase, ReconnectPolicy, SignedOutWhy};
pub use drafts::{
    AttachError, DraftAttachment, DraftId, DraftSource, DraftState, Drafts, PastedFormat,
    SendBlock, paste_png,
};
pub use emote_cache::{DecodedEmote, DecodedFrame, EmoteCache, EmoteCacheError};
pub use entry::{
    Chip, ChipAt, Closed, EntryHandle, EntryIntent, EntryStep, EntryUpdates, EntryView, Fill,
    NamePath, Resend, Said, Stage,
};
pub use issues::{Issue, IssueAction, IssueKind, Issues, Severity, Source};
#[cfg(windows)]
pub use media::hardware_encoder;
pub use media::sounds::{Sound, SoundPlayer};
pub use media::{
    DEVICE_POLL, DeviceChoice, DeviceKind, DeviceList, DeviceSetup, DeviceSource, DeviceWatch,
    DspConfig, DspControl, Endpoints, FakeDevices, MediaConfig, MediaError, MediaPath, MicLevel,
    MicTest, MonitorControl, NamedDevice, PaintSize, PttControl, RouteProbe, ScreenSource,
    SourceId, SourceKind, SystemDevices, TestMotion, Tone, VideoFeed, VideoFrame, VideoStats,
    VoiceStats, list_sources, share_blocked, watch_blocked,
};
pub use media::{GainUnavailable, MicGain, MicMeter, MicQuality, MicReading, MicVolume, Zone};
pub use media::{Thumbnail, Thumbnails, request_thumbnails, synthetic_thumbnail};
pub use media_cache::{
    DECODED_BUDGET_BYTES, DecodedImage, Lru, MediaCache, MediaCacheError, Variant, picture,
};
pub use origin::{DEEP_LINK_SCHEME, HttpPolicy, LobbyOrigin, OriginError};
pub use paths::{DataDirMigration, Paths, PathsError};
pub use persist::{Lobby, PersistError, Persisted, SavedWindow, Upserted};
pub use session::{
    Clock, Intent, PictureError, SessionHandle, SessionUpdate, Snapshot, UiEffect, UiEffects,
    Updates,
};
pub use settings::{
    Compressor, CompressorAmount, GlobalHotkey, GlobalHotkeys, HotkeyTrigger, InputMode,
    NoiseEngine, NoiseSuppression, Settings, UI_SCALE_DEFAULT, UI_SCALE_MAX, UI_SCALE_MIN,
    step_ui_scale,
};
pub use seventv::{
    SevenTvClient, SevenTvEmote, SevenTvError, SevenTvLookup, looks_like_url_or_id,
    sanitize_emote_name,
};
pub use state::{
    AccountOp, Capabilities, History, LobbyState, Older, OwnerAction, PendingMessage, SearchState,
    Shortfall, StrainCause, StrainRole, StrainWarning, VoicePhase, WatchUi,
};
pub use store::{ClientStore, LoadedLobbyCache, OpenedStore, schema::SavedBannerMeta};
pub use task::{ClientTask, TaskGone};
pub use time::{
    day_label, full_time, local_date, local_date_time, local_day, local_stamp, local_time,
    time_ago, today, until_tomorrow,
};
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub use tokens::KeyringTokenStore;
pub use tokens::{MemoryTokenStore, TokenStore, TokenStoreError};
pub use volume::Volume;

/// The Linux app id: the Wayland app id of the window, the name of the launcher entry and icon an
/// install writes, and what the sound server's mixer knows Lobby's streams by, so the desktop
/// matches all of them to one app.
#[cfg(target_os = "linux")]
pub const APP_ID: &str = "io.github.frisksitron.Lobby";

#[cfg(feature = "test-support")]
pub use connection::{CmdId, CommandOk, ConnCommand, ConnEvent, LiveEvent, ReadySnapshot};
#[cfg(feature = "test-support")]
pub use entry::{JOIN_CHECK_EVERY, RESEND_AFTER};
#[cfg(all(windows, feature = "test-support"))]
pub use media::CaptureFaults;
#[cfg(feature = "test-support")]
pub use media::{
    AudioSink, AudioSource, PathState, RouteChange, ShareOpId, StunTimings, VoiceCallId,
    VoiceEvent, WatchLoad,
};
#[cfg(feature = "test-support")]
pub use session::{COMMAND_DEADLINE, Completion, SessionEvent};
