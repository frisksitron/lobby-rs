//! The Lobby protocol: the REST and SSE contract shared by `lobby-server` and `lobby-client`:
//! serde types, OpenAPI-generated wire definitions and the Message Markdown dialect. Never does IO.

pub mod auth;
pub mod capabilities;
pub mod content;
pub mod drawing;
pub mod encoder;
pub mod entities;
pub mod error;
pub mod events;
pub mod generated;
pub mod ids;
pub mod limits;
pub mod media_profile;
pub mod push;
pub mod secret;
pub mod sse;
pub mod time;
pub mod values;
pub mod voice;

pub use auth::{
    JoinOutcome, JoinRequest, JoinStatus, JoinStatusRequest, MagicCodeRequest, MagicCodeRequested,
    MagicCodeVerify, RefreshRequest, SessionTokens, SignOutRequest, SignedIn, VerifyOutcome,
};
pub use capabilities::{Capabilities, Capability, normalize_capabilities};
pub use drawing::{
    DrawingEpoch, INK_BUFFERED_AMOUNT_MAX, INK_CHANNEL_LABEL, INK_MAX_BATCH_BYTES,
    INK_MAX_MESSAGE_BYTES, InkBatch, InkPoint, InkRelay, StrokeId,
};
pub use encoder::Quality;
pub use entities::{
    AccessRequest, AccessRequestOutcome, Attachment, AuthorRef, Emote, EmoteAdd, FileName,
    LobbyInfo, LobbyName, Member, Message, MessagePage, MimeType, OwnerTransfer, Preview, Reaction,
    ReactionEmoji, ReplyRef, RequesterLabel, ScreenShare, ServerVersion, User, UsernameChange,
    VoiceState,
};
pub use error::{ErrorBody, ErrorCode, ErrorDetail, ErrorEnvelope};
pub use events::{
    AccessRequestRemoved, AccessRequestUpsert, ChatEvent, Closed, ClosedReason, EmoteRemoved,
    EmoteUpsert, HistoryQuery, LobbyUpdate, MemberRemoved, MemberUpsert, MessageEdit, MessageSend,
    Pong, PresenceSet, ReactionSet, Ready, ReadySync, SearchQuery, SequencedEvent, SseDecodeError,
    SseEvent, SyncCursor, TypingStart, UploadQuery,
};
pub use generated::{Operation, paths};
pub use ids::{
    AccessRequestId, BlobId, ChatCursor, ConnId, IdError, LobbyInstanceId, MessageId, Nonce,
    OfferRev, SendNonce, ShareId, UserId, VoiceSessionId,
};
pub use push::{
    DeviceId, NotificationLevel, PushEndpoint, PushSubscriptionRequest, PushToken, PushWakeup,
    PushWakeupKind,
};
pub use secret::{AccessToken, JoinTicket, MagicChallenge, MagicCode, RefreshToken, WaitToken};
pub use time::UnixMs;
pub use values::{
    EVERYONE, Email, EmoteName, Presence, RequestLabel, SEVENTV_REACTION_PREFIX, SevenTvId,
    Username, ValueError, parse_seventv_reaction, seventv_reaction,
};
pub use voice::{
    RestartPolicy, RtcAnswer, RtcMid, RtcOffer, RtcRestart, RtcTrack, SPEAKING_HANGOVER, Sdp,
    ShareStart, ShareUpdate, ShareWatch, SourceSize, TrackPurpose, VoiceEndReason, VoiceEnded,
    VoiceFlags, VoiceJoined, VoiceSpeaking, WatchDropped,
};

/// Reported by `GET /api/v1/lobby` and SSE `ready`. REST and SSE live under `/api/v1`.
pub const PROTOCOL_VERSION: u32 = 1;
