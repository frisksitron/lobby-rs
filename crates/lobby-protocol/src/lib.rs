//! The Lobby protocol: the REST and WebSocket contract shared by `lobby-server` and
//! `lobby-client`: serde types, the routes and the Message Markdown dialect. It never does IO.

pub mod auth;
pub mod close;
pub mod content;
pub mod drawing;
pub mod encoder;
pub mod entities;
pub mod error;
pub mod generated;
pub mod ids;
pub mod limits;
pub mod media_profile;
pub mod push;
pub mod routes;
pub mod secret;
pub mod time;
pub mod values;
pub mod voice;
pub mod ws;

pub use auth::{
    JoinOutcome, JoinRequest, JoinStatus, JoinStatusRequest, MagicCodeRequest, MagicCodeRequested,
    MagicCodeVerify, RefreshRequest, SessionTokens, SignOutRequest, SignedIn, VerifyOutcome,
};
pub use drawing::{
    DrawingEpoch, DrawingSet, INK_BUFFERED_AMOUNT_MAX, INK_CHANNEL_LABEL, INK_MAX_MESSAGE_BYTES,
    InkBatch, InkPoint, InkRelay, StrokeId,
};
pub use encoder::Quality;
pub use entities::{
    AccessRequest, AccessRequestOutcome, Attachment, AuthorRef, Emote, EmoteAdd, LobbyInfo, Member,
    Message, MessagePage, OwnerTransfer, Preview, Reaction, ReplyRef, ScreenShare, User,
    UsernameChange, VoiceState,
};
pub use error::{ErrorBody, ErrorCode, ErrorDetail, ErrorEnvelope};
pub use ids::{
    AccessRequestId, BlobId, ChatCursor, ConnId, IdError, LobbyInstanceId, MessageId, Nonce,
    OfferRev, Rid, ShareId, UserId, VoiceSessionId,
};
pub use push::{
    NotificationLevel, PushSubscriptionRequest, PushWakeup, PushWakeupKind, RestMessageSend,
};
pub use secret::{AccessToken, JoinTicket, MagicChallenge, MagicCode, RefreshToken, WaitToken};
pub use time::UnixMs;
pub use values::{
    EVERYONE, Email, EmoteName, Presence, RequestLabel, SEVENTV_REACTION_PREFIX, SevenTvId,
    Username, ValueError, parse_seventv_reaction, seventv_reaction,
};
pub use voice::{
    RestartPolicy, RtcAnswer, RtcOffer, RtcRestart, RtcTrack, SPEAKING_HANGOVER, Sdp, ShareSource,
    ShareStart, ShareWatch, SourceSize, TrackPurpose, VoiceEndReason, VoiceEnded, VoiceFlags,
    VoiceSpeaking, WatchDropped,
};
pub use ws::{
    AccessRequestRemoved, Ack, ChatEvent, ClientFrame, ClientMsg, DecodeError, Hello, Identify,
    MemberRemoved, MessageDelete, MessageEdit, MessageSend, PresenceSet, RawClientFrame,
    ReactionSet, Ready, ReadySync, SequencedEvent, ServerMsg, SyncCursor, TypingStart,
};

/// Reported by `GET /api/v1/lobby` and SSE `ready`. REST and SSE live under `/api/v1`.
pub const PROTOCOL_VERSION: u32 = 1;
