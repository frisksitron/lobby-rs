// Generated from `spec/generated/openapi.json` by `cargo xtask gen-protocol`. Do not edit by hand.

use std::{borrow::Borrow, fmt, ops::Deref};

use serde::{Deserialize, Serialize};
use zeroize::Zeroize as _;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessRequest {
    pub created_at: crate::UnixMs,
    pub id: crate::AccessRequestId,
    pub requester_label: RequesterLabel,
    pub username: crate::Username,
}

/// Outcome of an Ask to Join request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AccessRequestOutcome {
    #[serde(rename = "vouched_in")]
    VouchedIn,
    #[serde(rename = "declined")]
    Declined,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessRequestRemoved {
    pub handled_at: crate::UnixMs,
    pub handled_by: crate::UserId,
    pub id: crate::AccessRequestId,
    pub outcome: AccessRequestOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessRequestUpsert {
    pub request: AccessRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    pub id: crate::BlobId,
    pub mime_type: MimeType,
    pub name: FileName,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<Preview>,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthorRef {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<crate::BlobId>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deactivated: bool,
    pub id: crate::UserId,
    /// Display copy; plain string so deactivated or legacy names always decode.
    pub username: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind")]
pub enum ChatEvent {
    #[serde(rename = "created", rename_all = "camelCase")]
    Created {
        message: Box<Message>,
    },
    #[serde(rename = "deleted", rename_all = "camelCase")]
    Deleted {
        message_id: crate::MessageId,
    },
    #[serde(rename = "edited", rename_all = "camelCase")]
    Edited {
        content: String,
        edited_at: crate::UnixMs,
        message_id: crate::MessageId,
    },
    #[serde(rename = "reaction_set", rename_all = "camelCase")]
    ReactionSet {
        active: bool,
        emoji: ReactionEmoji,
        message_id: crate::MessageId,
        user_id: crate::UserId,
    },
    Unknown,
}

impl<'de> Deserialize<'de> for ChatEvent {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = serde_json::Value::deserialize(deserializer)?;
        let tag = raw
            .get("kind")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| serde::de::Error::missing_field("kind"))?;
        match tag {
            "created" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Fields {
                    message: Box<Message>,
                }
                let f: Fields = serde_json::from_value(raw).map_err(serde::de::Error::custom)?;
                Ok(Self::Created { message: f.message })
            }
            "deleted" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Fields {
                    message_id: crate::MessageId,
                }
                let f: Fields = serde_json::from_value(raw).map_err(serde::de::Error::custom)?;
                Ok(Self::Deleted {
                    message_id: f.message_id,
                })
            }
            "edited" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Fields {
                    content: String,
                    edited_at: crate::UnixMs,
                    message_id: crate::MessageId,
                }
                let f: Fields = serde_json::from_value(raw).map_err(serde::de::Error::custom)?;
                Ok(Self::Edited {
                    content: f.content,
                    edited_at: f.edited_at,
                    message_id: f.message_id,
                })
            }
            "reaction_set" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Fields {
                    active: bool,
                    emoji: ReactionEmoji,
                    message_id: crate::MessageId,
                    user_id: crate::UserId,
                }
                let f: Fields = serde_json::from_value(raw).map_err(serde::de::Error::custom)?;
                Ok(Self::ReactionSet {
                    active: f.active,
                    emoji: f.emoji,
                    message_id: f.message_id,
                    user_id: f.user_id,
                })
            }
            _ => Ok(Self::Unknown),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Closed {
    pub reason: ClosedReason,
}

/// Terminal reason sent in SSE `event: closed` before ending the stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ClosedReason {
    #[serde(rename = "session_revoked")]
    SessionRevoked,
    #[serde(rename = "removed")]
    Removed,
    #[serde(rename = "replaced")]
    Replaced,
    #[serde(rename = "slow_consumer")]
    SlowConsumer,
    #[serde(rename = "auth_expired")]
    AuthExpired,
    #[serde(rename = "heartbeat_timeout")]
    HeartbeatTimeout,
    #[serde(rename = "going_away")]
    GoingAway,
    #[serde(other)]
    Unknown,
}

/// Client-chosen opaque device identifier for push subscriptions (1-128 chars).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DeviceId(Box<str>);

impl DeviceId {
    pub fn new(value: impl Into<Box<str>>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0.into_string()
    }
}

impl Deref for DeviceId {
    type Target = str;
    fn deref(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for DeviceId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Borrow<str> for DeviceId {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl From<String> for DeviceId {
    fn from(value: String) -> Self {
        Self(value.into_boxed_str())
    }
}

impl From<&str> for DeviceId {
    fn from(value: &str) -> Self {
        Self(value.into())
    }
}

impl From<DeviceId> for String {
    fn from(value: DeviceId) -> String {
        value.0.into_string()
    }
}

impl PartialEq<str> for DeviceId {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for DeviceId {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl PartialEq<String> for DeviceId {
    fn eq(&self, other: &String) -> bool {
        self.as_str() == other.as_str()
    }
}

impl fmt::Display for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Emote {
    pub added_by: crate::UserId,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub animated: bool,
    pub created_at: crate::UnixMs,
    pub height: u16,
    pub name: crate::EmoteName,
    pub seven_tv_id: crate::SevenTvId,
    pub width: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmoteAdd {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub animated: bool,
    pub height: u16,
    pub name: crate::EmoteName,
    pub seven_tv_id: crate::SevenTvId,
    pub width: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmoteRemoved {
    pub name: crate::EmoteName,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmoteUpsert {
    pub emote: Emote,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ErrorBody {
    pub code: ErrorCode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<ErrorDetail>,
    pub message: String,
    /// How long until a retry is accepted, relative to the server clock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_ms: Option<u64>,
}

/// Stable wire error codes shared across all HTTP endpoints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ErrorCode {
    #[serde(rename = "AUTH_FAILED")]
    AuthFailed,
    #[serde(rename = "AUTH_EXPIRED")]
    AuthExpired,
    #[serde(rename = "FORBIDDEN")]
    Forbidden,
    #[serde(rename = "INVALID_REQUEST")]
    InvalidRequest,
    #[serde(rename = "PAYLOAD_TOO_LARGE")]
    PayloadTooLarge,
    #[serde(rename = "NOT_FOUND")]
    NotFound,
    #[serde(rename = "CONFLICT")]
    Conflict,
    #[serde(rename = "RATE_LIMITED")]
    RateLimited,
    #[serde(rename = "LIMIT_REACHED")]
    LimitReached,
    #[serde(rename = "UNAVAILABLE")]
    Unavailable,
    #[serde(rename = "INTERNAL_ERROR")]
    InternalError,
    #[serde(rename = "CONNECTION_CLOSED")]
    ConnectionClosed,
    #[serde(rename = "ATTACHMENT_INVALID")]
    AttachmentInvalid,
    #[serde(rename = "MESSAGE_TOO_LONG")]
    MessageTooLong,
    #[serde(rename = "MESSAGE_TOO_NESTED")]
    MessageTooNested,
    #[serde(rename = "VOICE_JOIN_COOLDOWN")]
    VoiceJoinCooldown,
    #[serde(rename = "VOICE_STATE_COOLDOWN")]
    VoiceStateCooldown,
    #[serde(rename = "VOICE_JOIN_FAILED")]
    VoiceJoinFailed,
    #[serde(rename = "NOT_IN_VOICE")]
    NotInVoice,
    #[serde(rename = "VOICE_STATE_INVALID_TRANSITION")]
    VoiceStateInvalidTransition,
    #[serde(rename = "VOICE_NEGOTIATION_INVALID_STATE")]
    VoiceNegotiationInvalidState,
    #[serde(rename = "VOICE_NEGOTIATION_FAILED")]
    VoiceNegotiationFailed,
    #[serde(rename = "VOICE_NEGOTIATION_TIMEOUT")]
    VoiceNegotiationTimeout,
    #[serde(rename = "SIGNALING_RATE_LIMITED")]
    SignalingRateLimited,
    #[serde(other)]
    Unknown,
}

/// Specific reason refining an `ErrorCode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ErrorDetail {
    #[serde(rename = "USERNAME_TAKEN")]
    UsernameTaken,
    #[serde(rename = "EMAIL_TAKEN")]
    EmailTaken,
    #[serde(rename = "LOCKED")]
    Locked,
    #[serde(rename = "NOT_SET_UP")]
    NotSetUp,
    #[serde(rename = "NOT_OWNER")]
    NotOwner,
    #[serde(rename = "CANNOT_REMOVE_OWNER")]
    CannotRemoveOwner,
    #[serde(rename = "TOO_MANY_ATTEMPTS")]
    TooManyAttempts,
    #[serde(rename = "EMOTE_NAME_TAKEN")]
    EmoteNameTaken,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ErrorEnvelope {
    pub error: ErrorBody,
}

/// Sanitized attachment filename.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct FileName(Box<str>);

impl FileName {
    pub fn new(value: impl Into<Box<str>>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0.into_string()
    }
}

impl Deref for FileName {
    type Target = str;
    fn deref(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for FileName {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Borrow<str> for FileName {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl From<String> for FileName {
    fn from(value: String) -> Self {
        Self(value.into_boxed_str())
    }
}

impl From<&str> for FileName {
    fn from(value: &str) -> Self {
        Self(value.into())
    }
}

impl From<FileName> for String {
    fn from(value: FileName) -> String {
        value.0.into_string()
    }
}

impl PartialEq<str> for FileName {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for FileName {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl PartialEq<String> for FileName {
    fn eq(&self, other: &String) -> bool {
        self.as_str() == other.as_str()
    }
}

impl fmt::Display for FileName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Lossy Ink stroke batch sent over the `ink` WebRTC DataChannel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InkBatch {
    pub end: bool,
    pub epoch: crate::DrawingEpoch,
    pub points: Vec<InkPoint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prev: Option<InkPoint>,
    pub seq: u32,
    pub share_id: crate::ShareId,
    pub stroke: crate::StrokeId,
}

/// Normalized point on the shared source (0..65535 on each axis). Sent over DataChannel `ink`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InkPoint {
    pub x: u16,
    pub y: u16,
}

/// Relayed Ink batch sent by the SFU over the `ink` WebRTC DataChannel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InkRelay {
    pub author_id: crate::UserId,
    pub batch: InkBatch,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "next")]
pub enum JoinOutcome {
    #[serde(rename = "pending_approval", rename_all = "camelCase")]
    PendingApproval { wait_token: crate::WaitToken },
    #[serde(rename = "session", rename_all = "camelCase")]
    Session { session: SignedIn },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JoinRequest {
    pub ticket: crate::JoinTicket,
    pub username: crate::Username,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "next")]
pub enum JoinStatus {
    #[serde(rename = "declined")]
    Declined,
    #[serde(rename = "pending_approval")]
    PendingApproval,
    #[serde(rename = "session", rename_all = "camelCase")]
    Session { session: SignedIn },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JoinStatusRequest {
    pub wait_token: crate::WaitToken,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LobbyInfo {
    /// Sorted unique list of optional capabilities advertised by this server.
    pub capabilities: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<crate::BlobId>,
    pub instance_id: crate::LobbyInstanceId,
    /// `false` when the Lobby is locked against Ask to Join.
    pub join_requests_enabled: bool,
    /// Magic Codes mailed per email and client in the send window.
    pub magic_code_sends: u32,
    pub name: LobbyName,
    /// Current owner; absent before set-up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<crate::UserId>,
    pub protocol_version: u32,
    pub server_version: ServerVersion,
    /// `false` until the Lobby's first Member joins with its bootstrap email.
    pub set_up: bool,
    pub upload_max_bytes: u64,
}

/// Human-readable Lobby title.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct LobbyName(Box<str>);

impl LobbyName {
    pub fn new(value: impl Into<Box<str>>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0.into_string()
    }
}

impl Deref for LobbyName {
    type Target = str;
    fn deref(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for LobbyName {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Borrow<str> for LobbyName {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl From<String> for LobbyName {
    fn from(value: String) -> Self {
        Self(value.into_boxed_str())
    }
}

impl From<&str> for LobbyName {
    fn from(value: &str) -> Self {
        Self(value.into())
    }
}

impl From<LobbyName> for String {
    fn from(value: LobbyName) -> String {
        value.0.into_string()
    }
}

impl PartialEq<str> for LobbyName {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for LobbyName {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl PartialEq<String> for LobbyName {
    fn eq(&self, other: &String) -> bool {
        self.as_str() == other.as_str()
    }
}

impl fmt::Display for LobbyName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LobbyUpdate {
    pub lobby: LobbyInfo,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MagicCodeRequest {
    pub email: crate::Email,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MagicCodeRequested {
    pub challenge: crate::MagicChallenge,
    pub label: crate::RequestLabel,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MagicCodeVerify {
    pub challenge: crate::MagicChallenge,
    pub code: crate::MagicCode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<crate::BlobId>,
    pub created_at: crate::UnixMs,
    pub id: crate::UserId,
    pub presence: crate::Presence,
    pub username: crate::Username,
    /// Absent when not in Voice or when the `voice` capability is not advertised.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<VoiceState>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemberRemoved {
    pub user_id: crate::UserId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemberUpsert {
    pub member: Member,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
    pub author: AuthorRef,
    /// Free-text Markdown; length and nesting enforced by the domain layer.
    pub content: String,
    pub created_at: crate::UnixMs,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited_at: Option<crate::UnixMs>,
    pub id: crate::MessageId,
    pub nonce: crate::Nonce,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reactions: Vec<Reaction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<Box<ReplyRef>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageEdit {
    /// Replacement Markdown content; length and nesting enforced by the domain layer.
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessagePage {
    pub cursor: crate::ChatCursor,
    pub has_more: bool,
    pub messages: Vec<Message>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageSend {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachment_ids: Vec<crate::BlobId>,
    pub content: String,
    pub nonce: crate::SendNonce,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<crate::MessageId>,
}

/// MIME media type string (e.g. `image/png`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MimeType(Box<str>);

impl MimeType {
    pub fn new(value: impl Into<Box<str>>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0.into_string()
    }
}

impl Deref for MimeType {
    type Target = str;
    fn deref(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for MimeType {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Borrow<str> for MimeType {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl From<String> for MimeType {
    fn from(value: String) -> Self {
        Self(value.into_boxed_str())
    }
}

impl From<&str> for MimeType {
    fn from(value: &str) -> Self {
        Self(value.into())
    }
}

impl From<MimeType> for String {
    fn from(value: MimeType) -> String {
        value.0.into_string()
    }
}

impl PartialEq<str> for MimeType {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for MimeType {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl PartialEq<String> for MimeType {
    fn eq(&self, other: &String) -> bool {
        self.as_str() == other.as_str()
    }
}

impl fmt::Display for MimeType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Per-device notification preference for push wake-ups.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum NotificationLevel {
    #[serde(rename = "mentions")]
    Mentions,
    #[serde(rename = "all")]
    All,
    #[serde(rename = "muted")]
    Muted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnerTransfer {
    pub user_id: crate::UserId,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pong {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PresenceSet {
    /// Requested presence: `online`, `idle`, or `dnd`; `offline` is rejected with `400`.
    pub presence: crate::Presence,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    pub height: u32,
    pub width: u32,
}

/// Push relay HTTPS URL registered by a client device (1-512 chars).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PushEndpoint(Box<str>);

impl PushEndpoint {
    pub fn new(value: impl Into<Box<str>>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0.into_string()
    }
}

impl Deref for PushEndpoint {
    type Target = str;
    fn deref(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for PushEndpoint {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Borrow<str> for PushEndpoint {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl From<String> for PushEndpoint {
    fn from(value: String) -> Self {
        Self(value.into_boxed_str())
    }
}

impl From<&str> for PushEndpoint {
    fn from(value: &str) -> Self {
        Self(value.into())
    }
}

impl From<PushEndpoint> for String {
    fn from(value: PushEndpoint) -> String {
        value.0.into_string()
    }
}

impl PartialEq<str> for PushEndpoint {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for PushEndpoint {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl PartialEq<String> for PushEndpoint {
    fn eq(&self, other: &String) -> bool {
        self.as_str() == other.as_str()
    }
}

impl fmt::Display for PushEndpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushSubscriptionRequest {
    pub device_id: DeviceId,
    pub endpoint: PushEndpoint,
    pub level: NotificationLevel,
    pub token: PushToken,
}

/// Push subscription authentication token (generated secret newtype, 1-512 chars).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PushToken(String);

impl PushToken {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl Drop for PushToken {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl fmt::Debug for PushToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PushToken(***)")
    }
}

/// Opaque wake-up payload POSTed by the server to a device's registered push endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushWakeup {
    pub kind: PushWakeupKind,
    pub lobby_instance_id: crate::LobbyInstanceId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<crate::MessageId>,
    pub token: PushToken,
}

/// Why a Lobby woke a device via push.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PushWakeupKind {
    #[serde(rename = "mention")]
    Mention,
    #[serde(rename = "reply")]
    Reply,
    #[serde(rename = "message")]
    Message,
    #[serde(rename = "access_request")]
    AccessRequest,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reaction {
    pub emoji: ReactionEmoji,
    pub users: Vec<crate::UserId>,
}

/// Reaction emoji string (Unicode grapheme or `7tv:<SevenTvId>`). Domain handler validates.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ReactionEmoji(Box<str>);

impl ReactionEmoji {
    pub fn new(value: impl Into<Box<str>>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0.into_string()
    }
}

impl Deref for ReactionEmoji {
    type Target = str;
    fn deref(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for ReactionEmoji {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Borrow<str> for ReactionEmoji {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl From<String> for ReactionEmoji {
    fn from(value: String) -> Self {
        Self(value.into_boxed_str())
    }
}

impl From<&str> for ReactionEmoji {
    fn from(value: &str) -> Self {
        Self(value.into())
    }
}

impl From<ReactionEmoji> for String {
    fn from(value: ReactionEmoji) -> String {
        value.0.into_string()
    }
}

impl PartialEq<str> for ReactionEmoji {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for ReactionEmoji {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl PartialEq<String> for ReactionEmoji {
    fn eq(&self, other: &String) -> bool {
        self.as_str() == other.as_str()
    }
}

impl fmt::Display for ReactionEmoji {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReactionSet {
    pub active: bool,
    pub emoji: ReactionEmoji,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ready {
    pub access_requests: Vec<AccessRequest>,
    pub conn_id: crate::ConnId,
    pub cursor: crate::ChatCursor,
    pub email: crate::Email,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub emotes: Vec<Emote>,
    pub heartbeat_ms: u32,
    pub lobby: LobbyInfo,
    pub me: crate::UserId,
    pub members: Vec<Member>,
    pub protocol_version: u32,
    pub server_version: ServerVersion,
    pub sync: ReadySync,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum ReadySync {
    #[serde(rename = "delta", rename_all = "camelCase")]
    Delta { through: crate::ChatCursor },
    #[serde(rename = "reset")]
    Reset,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RefreshRequest {
    pub refresh_token: crate::RefreshToken,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplyRef {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<AuthorRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deleted: bool,
    pub id: crate::MessageId,
}

/// Masked email label shown on an Ask to Join request.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RequesterLabel(Box<str>);

impl RequesterLabel {
    pub fn new(value: impl Into<Box<str>>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0.into_string()
    }
}

impl Deref for RequesterLabel {
    type Target = str;
    fn deref(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for RequesterLabel {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Borrow<str> for RequesterLabel {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl From<String> for RequesterLabel {
    fn from(value: String) -> Self {
        Self(value.into_boxed_str())
    }
}

impl From<&str> for RequesterLabel {
    fn from(value: &str) -> Self {
        Self(value.into())
    }
}

impl From<RequesterLabel> for String {
    fn from(value: RequesterLabel) -> String {
        value.0.into_string()
    }
}

impl PartialEq<str> for RequesterLabel {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for RequesterLabel {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl PartialEq<String> for RequesterLabel {
    fn eq(&self, other: &String) -> bool {
        self.as_str() == other.as_str()
    }
}

impl fmt::Display for RequesterLabel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RtcAnswer {
    pub rev: crate::OfferRev,
    pub sdp: crate::Sdp,
    pub voice_session_id: crate::VoiceSessionId,
}

/// WebRTC SDP media identifier (`a=mid:<mid>`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RtcMid(Box<str>);

impl RtcMid {
    pub fn new(value: impl Into<Box<str>>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0.into_string()
    }
}

impl Deref for RtcMid {
    type Target = str;
    fn deref(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for RtcMid {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Borrow<str> for RtcMid {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl From<String> for RtcMid {
    fn from(value: String) -> Self {
        Self(value.into_boxed_str())
    }
}

impl From<&str> for RtcMid {
    fn from(value: &str) -> Self {
        Self(value.into())
    }
}

impl From<RtcMid> for String {
    fn from(value: RtcMid) -> String {
        value.0.into_string()
    }
}

impl PartialEq<str> for RtcMid {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for RtcMid {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl PartialEq<String> for RtcMid {
    fn eq(&self, other: &String) -> bool {
        self.as_str() == other.as_str()
    }
}

impl fmt::Display for RtcMid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RtcOffer {
    pub rev: crate::OfferRev,
    pub sdp: crate::Sdp,
    /// Complete RTP media mid table for this offer (excludes the `m=application` DataChannel).
    pub tracks: Vec<RtcTrack>,
    pub voice_session_id: crate::VoiceSessionId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RtcRestart {
    pub voice_session_id: crate::VoiceSessionId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RtcTrack {
    pub mid: RtcMid,
    pub purpose: TrackPurpose,
    pub user_id: crate::UserId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenShare {
    pub audio: bool,
    /// Present only while viewers may draw; absent means drawing is off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drawing: Option<crate::DrawingEpoch>,
    pub quality: crate::Quality,
    pub share_id: crate::ShareId,
    /// Absent until the Sharer reports the source size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<SourceSize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SequencedEvent {
    pub cursor: crate::ChatCursor,
    pub event: ChatEvent,
}

/// Server software version string (e.g. `0.5.2`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ServerVersion(Box<str>);

impl ServerVersion {
    pub fn new(value: impl Into<Box<str>>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0.into_string()
    }
}

impl Deref for ServerVersion {
    type Target = str;
    fn deref(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for ServerVersion {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Borrow<str> for ServerVersion {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl From<String> for ServerVersion {
    fn from(value: String) -> Self {
        Self(value.into_boxed_str())
    }
}

impl From<&str> for ServerVersion {
    fn from(value: &str) -> Self {
        Self(value.into())
    }
}

impl From<ServerVersion> for String {
    fn from(value: ServerVersion) -> String {
        value.0.into_string()
    }
}

impl PartialEq<str> for ServerVersion {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for ServerVersion {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl PartialEq<String> for ServerVersion {
    fn eq(&self, other: &String) -> bool {
        self.as_str() == other.as_str()
    }
}

impl fmt::Display for ServerVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionTokens {
    pub access_expires_at: crate::UnixMs,
    pub access_token: crate::AccessToken,
    pub refresh_expires_at: crate::UnixMs,
    pub refresh_token: crate::RefreshToken,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShareStart {
    pub audio: bool,
    pub quality: crate::Quality,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShareUpdate {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drawing: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<SourceSize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShareWatch {
    pub sharer_id: crate::UserId,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignOutRequest {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub everywhere: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignedIn {
    pub tokens: SessionTokens,
    pub user: User,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceSize {
    pub height: std::num::NonZeroU32,
    pub width: std::num::NonZeroU32,
}

/// Semantic role of an RTP m-line inside an `RtcOffer`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TrackPurpose {
    #[serde(rename = "voice-audio")]
    VoiceAudio,
    #[serde(rename = "screen-video")]
    ScreenVideo,
    #[serde(rename = "screen-audio")]
    ScreenAudio,
    #[serde(rename = "watch-video")]
    WatchVideo,
    #[serde(rename = "watch-audio")]
    WatchAudio,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TypingStart {
    pub user_id: crate::UserId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct User {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<crate::BlobId>,
    pub created_at: crate::UnixMs,
    pub id: crate::UserId,
    pub username: crate::Username,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsernameChange {
    pub username: crate::Username,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "next")]
pub enum VerifyOutcome {
    #[serde(rename = "ask_to_join", rename_all = "camelCase")]
    AskToJoin { ticket: crate::JoinTicket },
    #[serde(rename = "create_lobby", rename_all = "camelCase")]
    CreateLobby { ticket: crate::JoinTicket },
    #[serde(rename = "pending_approval", rename_all = "camelCase")]
    PendingApproval { wait_token: crate::WaitToken },
    #[serde(rename = "session", rename_all = "camelCase")]
    Session { session: SignedIn },
}

/// Why the server ended a Member's Voice session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum VoiceEndReason {
    #[serde(rename = "timeout")]
    Timeout,
    #[serde(rename = "failed")]
    Failed,
    #[serde(rename = "connection_lost")]
    ConnectionLost,
    #[serde(rename = "replaced")]
    Replaced,
    #[serde(rename = "kicked")]
    Kicked,
    #[serde(rename = "shutdown")]
    Shutdown,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceEnded {
    pub reason: VoiceEndReason,
    pub voice_session_id: crate::VoiceSessionId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceFlags {
    pub deafened: bool,
    pub muted: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceJoined {
    pub deafened: bool,
    pub muted: bool,
    pub voice_session_id: crate::VoiceSessionId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceSpeaking {
    pub speaking: bool,
    pub user_id: crate::UserId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceState {
    pub deafened: bool,
    pub joining: bool,
    pub muted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen_share: Option<ScreenShare>,
    pub speaking: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchDropped {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub downlink_bps: Option<u64>,
    pub frames: u32,
}

#[derive(Debug, thiserror::Error)]
pub enum SseDecodeError {
    #[error("invalid SSE payload for event `{event}`: {source}")]
    BadPayload {
        event: String,
        #[source]
        source: serde_json::Error,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SseEvent {
    AccessRequestRemoved(AccessRequestRemoved),
    AccessRequestUpsert(AccessRequestUpsert),
    Chat(SequencedEvent),
    Closed(Closed),
    EmoteRemoved(EmoteRemoved),
    EmoteUpsert(EmoteUpsert),
    LobbyUpdate(LobbyUpdate),
    MemberRemoved(MemberRemoved),
    MemberUpsert(MemberUpsert),
    Pong(Pong),
    Ready(Box<Ready>),
    RtcOffer(RtcOffer),
    TypingStart(TypingStart),
    VoiceEnded(VoiceEnded),
    VoiceSpeaking(VoiceSpeaking),
    WatchDropped(WatchDropped),
}

impl SseEvent {
    pub fn event_name(&self) -> &'static str {
        match self {
            Self::AccessRequestRemoved(_) => "access_request_removed",
            Self::AccessRequestUpsert(_) => "access_request_upsert",
            Self::Chat(_) => "chat",
            Self::Closed(_) => "closed",
            Self::EmoteRemoved(_) => "emote_removed",
            Self::EmoteUpsert(_) => "emote_upsert",
            Self::LobbyUpdate(_) => "lobby_update",
            Self::MemberRemoved(_) => "member_removed",
            Self::MemberUpsert(_) => "member_upsert",
            Self::Pong(_) => "pong",
            Self::Ready(_) => "ready",
            Self::RtcOffer(_) => "rtc_offer",
            Self::TypingStart(_) => "typing_start",
            Self::VoiceEnded(_) => "voice_ended",
            Self::VoiceSpeaking(_) => "voice_speaking",
            Self::WatchDropped(_) => "watch_dropped",
        }
    }

    pub fn encode(&self) -> (&'static str, String) {
        let data = match self {
            Self::AccessRequestRemoved(v) => serde_json::to_string(v).expect("SseEvent serializes"),
            Self::AccessRequestUpsert(v) => serde_json::to_string(v).expect("SseEvent serializes"),
            Self::Chat(v) => serde_json::to_string(v).expect("SseEvent serializes"),
            Self::Closed(v) => serde_json::to_string(v).expect("SseEvent serializes"),
            Self::EmoteRemoved(v) => serde_json::to_string(v).expect("SseEvent serializes"),
            Self::EmoteUpsert(v) => serde_json::to_string(v).expect("SseEvent serializes"),
            Self::LobbyUpdate(v) => serde_json::to_string(v).expect("SseEvent serializes"),
            Self::MemberRemoved(v) => serde_json::to_string(v).expect("SseEvent serializes"),
            Self::MemberUpsert(v) => serde_json::to_string(v).expect("SseEvent serializes"),
            Self::Pong(v) => serde_json::to_string(v).expect("SseEvent serializes"),
            Self::Ready(v) => serde_json::to_string(v).expect("SseEvent serializes"),
            Self::RtcOffer(v) => serde_json::to_string(v).expect("SseEvent serializes"),
            Self::TypingStart(v) => serde_json::to_string(v).expect("SseEvent serializes"),
            Self::VoiceEnded(v) => serde_json::to_string(v).expect("SseEvent serializes"),
            Self::VoiceSpeaking(v) => serde_json::to_string(v).expect("SseEvent serializes"),
            Self::WatchDropped(v) => serde_json::to_string(v).expect("SseEvent serializes"),
        };
        (self.event_name(), data)
    }

    pub fn decode(event_name: &str, data: &str) -> Result<Option<Self>, SseDecodeError> {
        let parsed = match event_name {
            "access_request_removed" => Self::AccessRequestRemoved(
                serde_json::from_str::<AccessRequestRemoved>(data).map_err(|source| {
                    SseDecodeError::BadPayload {
                        event: event_name.to_owned(),
                        source,
                    }
                })?,
            ),
            "access_request_upsert" => Self::AccessRequestUpsert(
                serde_json::from_str::<AccessRequestUpsert>(data).map_err(|source| {
                    SseDecodeError::BadPayload {
                        event: event_name.to_owned(),
                        source,
                    }
                })?,
            ),
            "chat" => Self::Chat(serde_json::from_str::<SequencedEvent>(data).map_err(
                |source| SseDecodeError::BadPayload {
                    event: event_name.to_owned(),
                    source,
                },
            )?),
            "closed" => Self::Closed(serde_json::from_str::<Closed>(data).map_err(|source| {
                SseDecodeError::BadPayload {
                    event: event_name.to_owned(),
                    source,
                }
            })?),
            "emote_removed" => {
                Self::EmoteRemoved(serde_json::from_str::<EmoteRemoved>(data).map_err(
                    |source| SseDecodeError::BadPayload {
                        event: event_name.to_owned(),
                        source,
                    },
                )?)
            }
            "emote_upsert" => {
                Self::EmoteUpsert(serde_json::from_str::<EmoteUpsert>(data).map_err(|source| {
                    SseDecodeError::BadPayload {
                        event: event_name.to_owned(),
                        source,
                    }
                })?)
            }
            "lobby_update" => {
                Self::LobbyUpdate(serde_json::from_str::<LobbyUpdate>(data).map_err(|source| {
                    SseDecodeError::BadPayload {
                        event: event_name.to_owned(),
                        source,
                    }
                })?)
            }
            "member_removed" => {
                Self::MemberRemoved(serde_json::from_str::<MemberRemoved>(data).map_err(
                    |source| SseDecodeError::BadPayload {
                        event: event_name.to_owned(),
                        source,
                    },
                )?)
            }
            "member_upsert" => {
                Self::MemberUpsert(serde_json::from_str::<MemberUpsert>(data).map_err(
                    |source| SseDecodeError::BadPayload {
                        event: event_name.to_owned(),
                        source,
                    },
                )?)
            }
            "pong" => Self::Pong(serde_json::from_str::<Pong>(data).map_err(|source| {
                SseDecodeError::BadPayload {
                    event: event_name.to_owned(),
                    source,
                }
            })?),
            "ready" => Self::Ready(Box::new(serde_json::from_str::<Ready>(data).map_err(
                |source| SseDecodeError::BadPayload {
                    event: event_name.to_owned(),
                    source,
                },
            )?)),
            "rtc_offer" => {
                Self::RtcOffer(serde_json::from_str::<RtcOffer>(data).map_err(|source| {
                    SseDecodeError::BadPayload {
                        event: event_name.to_owned(),
                        source,
                    }
                })?)
            }
            "typing_start" => {
                Self::TypingStart(serde_json::from_str::<TypingStart>(data).map_err(|source| {
                    SseDecodeError::BadPayload {
                        event: event_name.to_owned(),
                        source,
                    }
                })?)
            }
            "voice_ended" => {
                Self::VoiceEnded(serde_json::from_str::<VoiceEnded>(data).map_err(|source| {
                    SseDecodeError::BadPayload {
                        event: event_name.to_owned(),
                        source,
                    }
                })?)
            }
            "voice_speaking" => {
                Self::VoiceSpeaking(serde_json::from_str::<VoiceSpeaking>(data).map_err(
                    |source| SseDecodeError::BadPayload {
                        event: event_name.to_owned(),
                        source,
                    },
                )?)
            }
            "watch_dropped" => {
                Self::WatchDropped(serde_json::from_str::<WatchDropped>(data).map_err(
                    |source| SseDecodeError::BadPayload {
                        event: event_name.to_owned(),
                        source,
                    },
                )?)
            }
            _ => return Ok(None),
        };
        Ok(Some(parsed))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Operation {
    AddEmote,
    CheckJoinStatus,
    ConnectionHeartbeat,
    DeclineAccessRequest,
    DeleteMessage,
    DeletePushSubscription,
    EditMessage,
    GetLobby,
    GetMedia,
    GetMediaPreview,
    GetMessage,
    JoinLobby,
    JoinVoice,
    LeaveLobby,
    LeaveVoice,
    ListMessages,
    RefreshSession,
    RemoveAvatar,
    RemoveEmote,
    RemoveLobbyIcon,
    RemoveMember,
    RenameMe,
    RequestMagicCode,
    RestartVoice,
    SearchMessages,
    SendMessage,
    SendTyping,
    SendVoiceAnswer,
    SetAvatar,
    SetLobbyIcon,
    SetPresence,
    SetReaction,
    SetVoiceFlags,
    SignOut,
    StartScreenShare,
    StopScreenShare,
    StreamEvents,
    TransferOwnership,
    UnwatchScreenShare,
    UpdateScreenShare,
    UploadAttachment,
    UpsertPushSubscription,
    VerifyMagicCode,
    VouchAccessRequest,
    WatchScreenShare,
}

impl Operation {
    pub const ALL: &'static [Operation] = &[
        Operation::AddEmote,
        Operation::CheckJoinStatus,
        Operation::ConnectionHeartbeat,
        Operation::DeclineAccessRequest,
        Operation::DeleteMessage,
        Operation::DeletePushSubscription,
        Operation::EditMessage,
        Operation::GetLobby,
        Operation::GetMedia,
        Operation::GetMediaPreview,
        Operation::GetMessage,
        Operation::JoinLobby,
        Operation::JoinVoice,
        Operation::LeaveLobby,
        Operation::LeaveVoice,
        Operation::ListMessages,
        Operation::RefreshSession,
        Operation::RemoveAvatar,
        Operation::RemoveEmote,
        Operation::RemoveLobbyIcon,
        Operation::RemoveMember,
        Operation::RenameMe,
        Operation::RequestMagicCode,
        Operation::RestartVoice,
        Operation::SearchMessages,
        Operation::SendMessage,
        Operation::SendTyping,
        Operation::SendVoiceAnswer,
        Operation::SetAvatar,
        Operation::SetLobbyIcon,
        Operation::SetPresence,
        Operation::SetReaction,
        Operation::SetVoiceFlags,
        Operation::SignOut,
        Operation::StartScreenShare,
        Operation::StopScreenShare,
        Operation::StreamEvents,
        Operation::TransferOwnership,
        Operation::UnwatchScreenShare,
        Operation::UpdateScreenShare,
        Operation::UploadAttachment,
        Operation::UpsertPushSubscription,
        Operation::VerifyMagicCode,
        Operation::VouchAccessRequest,
        Operation::WatchScreenShare,
    ];

    pub const fn method(self) -> &'static str {
        match self {
            Operation::AddEmote => "POST",
            Operation::CheckJoinStatus => "POST",
            Operation::ConnectionHeartbeat => "POST",
            Operation::DeclineAccessRequest => "POST",
            Operation::DeleteMessage => "DELETE",
            Operation::DeletePushSubscription => "DELETE",
            Operation::EditMessage => "PATCH",
            Operation::GetLobby => "GET",
            Operation::GetMedia => "GET",
            Operation::GetMediaPreview => "GET",
            Operation::GetMessage => "GET",
            Operation::JoinLobby => "POST",
            Operation::JoinVoice => "POST",
            Operation::LeaveLobby => "DELETE",
            Operation::LeaveVoice => "DELETE",
            Operation::ListMessages => "GET",
            Operation::RefreshSession => "POST",
            Operation::RemoveAvatar => "DELETE",
            Operation::RemoveEmote => "DELETE",
            Operation::RemoveLobbyIcon => "DELETE",
            Operation::RemoveMember => "POST",
            Operation::RenameMe => "PATCH",
            Operation::RequestMagicCode => "POST",
            Operation::RestartVoice => "POST",
            Operation::SearchMessages => "GET",
            Operation::SendMessage => "POST",
            Operation::SendTyping => "POST",
            Operation::SendVoiceAnswer => "POST",
            Operation::SetAvatar => "PUT",
            Operation::SetLobbyIcon => "PUT",
            Operation::SetPresence => "PUT",
            Operation::SetReaction => "PUT",
            Operation::SetVoiceFlags => "PATCH",
            Operation::SignOut => "POST",
            Operation::StartScreenShare => "POST",
            Operation::StopScreenShare => "DELETE",
            Operation::StreamEvents => "GET",
            Operation::TransferOwnership => "POST",
            Operation::UnwatchScreenShare => "DELETE",
            Operation::UpdateScreenShare => "PATCH",
            Operation::UploadAttachment => "POST",
            Operation::UpsertPushSubscription => "PUT",
            Operation::VerifyMagicCode => "POST",
            Operation::VouchAccessRequest => "POST",
            Operation::WatchScreenShare => "PUT",
        }
    }

    pub const fn path(self) -> &'static str {
        match self {
            Operation::AddEmote => "/api/v1/emotes",
            Operation::CheckJoinStatus => "/api/v1/auth/join/status",
            Operation::ConnectionHeartbeat => "/api/v1/connections/{connId}/heartbeat",
            Operation::DeclineAccessRequest => "/api/v1/access-requests/{id}/decline",
            Operation::DeleteMessage => "/api/v1/messages/{id}",
            Operation::DeletePushSubscription => "/api/v1/push/subscription/{deviceId}",
            Operation::EditMessage => "/api/v1/messages/{id}",
            Operation::GetLobby => "/api/v1/lobby",
            Operation::GetMedia => "/media/{id}",
            Operation::GetMediaPreview => "/media/{id}/preview",
            Operation::GetMessage => "/api/v1/messages/{id}",
            Operation::JoinLobby => "/api/v1/auth/join",
            Operation::JoinVoice => "/api/v1/connections/{connId}/voice",
            Operation::LeaveLobby => "/api/v1/users/me",
            Operation::LeaveVoice => "/api/v1/connections/{connId}/voice",
            Operation::ListMessages => "/api/v1/messages",
            Operation::RefreshSession => "/api/v1/auth/refresh",
            Operation::RemoveAvatar => "/api/v1/users/me/avatar",
            Operation::RemoveEmote => "/api/v1/emotes/{name}",
            Operation::RemoveLobbyIcon => "/api/v1/lobby/icon",
            Operation::RemoveMember => "/api/v1/members/{id}/remove",
            Operation::RenameMe => "/api/v1/users/me",
            Operation::RequestMagicCode => "/api/v1/auth/magic-code",
            Operation::RestartVoice => "/api/v1/connections/{connId}/voice/restart",
            Operation::SearchMessages => "/api/v1/messages/search",
            Operation::SendMessage => "/api/v1/messages",
            Operation::SendTyping => "/api/v1/connections/{connId}/typing",
            Operation::SendVoiceAnswer => "/api/v1/connections/{connId}/voice/answer",
            Operation::SetAvatar => "/api/v1/users/me/avatar",
            Operation::SetLobbyIcon => "/api/v1/lobby/icon",
            Operation::SetPresence => "/api/v1/connections/{connId}/presence",
            Operation::SetReaction => "/api/v1/messages/{id}/reactions",
            Operation::SetVoiceFlags => "/api/v1/connections/{connId}/voice",
            Operation::SignOut => "/api/v1/auth/sign-out",
            Operation::StartScreenShare => "/api/v1/connections/{connId}/screen-share",
            Operation::StopScreenShare => "/api/v1/connections/{connId}/screen-share",
            Operation::StreamEvents => "/api/v1/events",
            Operation::TransferOwnership => "/api/v1/lobby/owner",
            Operation::UnwatchScreenShare => "/api/v1/connections/{connId}/watch",
            Operation::UpdateScreenShare => "/api/v1/connections/{connId}/screen-share",
            Operation::UploadAttachment => "/api/v1/uploads",
            Operation::UpsertPushSubscription => "/api/v1/push/subscription",
            Operation::VerifyMagicCode => "/api/v1/auth/magic-code/verify",
            Operation::VouchAccessRequest => "/api/v1/access-requests/{id}/vouch",
            Operation::WatchScreenShare => "/api/v1/connections/{connId}/watch",
        }
    }

    pub const fn capability(self) -> Option<crate::Capability> {
        match self {
            Operation::AddEmote => Some(crate::Capability::Emotes7tv),
            Operation::CheckJoinStatus => None,
            Operation::ConnectionHeartbeat => None,
            Operation::DeclineAccessRequest => None,
            Operation::DeleteMessage => None,
            Operation::DeletePushSubscription => Some(crate::Capability::Push),
            Operation::EditMessage => None,
            Operation::GetLobby => None,
            Operation::GetMedia => None,
            Operation::GetMediaPreview => None,
            Operation::GetMessage => None,
            Operation::JoinLobby => None,
            Operation::JoinVoice => Some(crate::Capability::Voice),
            Operation::LeaveLobby => None,
            Operation::LeaveVoice => Some(crate::Capability::Voice),
            Operation::ListMessages => None,
            Operation::RefreshSession => None,
            Operation::RemoveAvatar => None,
            Operation::RemoveEmote => Some(crate::Capability::Emotes7tv),
            Operation::RemoveLobbyIcon => None,
            Operation::RemoveMember => None,
            Operation::RenameMe => None,
            Operation::RequestMagicCode => None,
            Operation::RestartVoice => Some(crate::Capability::Voice),
            Operation::SearchMessages => None,
            Operation::SendMessage => None,
            Operation::SendTyping => None,
            Operation::SendVoiceAnswer => Some(crate::Capability::Voice),
            Operation::SetAvatar => None,
            Operation::SetLobbyIcon => None,
            Operation::SetPresence => None,
            Operation::SetReaction => None,
            Operation::SetVoiceFlags => Some(crate::Capability::Voice),
            Operation::SignOut => None,
            Operation::StartScreenShare => Some(crate::Capability::ScreenShare),
            Operation::StopScreenShare => Some(crate::Capability::ScreenShare),
            Operation::StreamEvents => None,
            Operation::TransferOwnership => None,
            Operation::UnwatchScreenShare => Some(crate::Capability::ScreenShare),
            Operation::UpdateScreenShare => Some(crate::Capability::ScreenShare),
            Operation::UploadAttachment => None,
            Operation::UpsertPushSubscription => Some(crate::Capability::Push),
            Operation::VerifyMagicCode => None,
            Operation::VouchAccessRequest => None,
            Operation::WatchScreenShare => Some(crate::Capability::ScreenShare),
        }
    }
}

pub fn percent_encode_segment(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for b in raw.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else {
            let _ = fmt::Write::write_fmt(&mut out, format_args!("%{b:02X}"));
        }
    }
    out
}

pub mod paths {
    use super::percent_encode_segment;
    pub fn connection_heartbeat(conn_id: &crate::ConnId) -> String {
        format!(
            "/api/v1/connections/{}/heartbeat",
            percent_encode_segment(conn_id.as_str())
        )
    }
    pub fn decline_access_request(id: &crate::AccessRequestId) -> String {
        format!(
            "/api/v1/access-requests/{}/decline",
            percent_encode_segment(id.as_str())
        )
    }
    pub fn delete_message(id: &crate::MessageId) -> String {
        format!(
            "/api/v1/messages/{}",
            percent_encode_segment(&id.to_string())
        )
    }
    pub fn delete_push_subscription(device_id: &super::DeviceId) -> String {
        format!(
            "/api/v1/push/subscription/{}",
            percent_encode_segment(device_id.as_str())
        )
    }
    pub fn edit_message(id: &crate::MessageId) -> String {
        format!(
            "/api/v1/messages/{}",
            percent_encode_segment(&id.to_string())
        )
    }
    pub fn get_media(id: &crate::BlobId) -> String {
        format!("/media/{}", percent_encode_segment(id.as_str()))
    }
    pub fn get_media_preview(id: &crate::BlobId) -> String {
        format!("/media/{}/preview", percent_encode_segment(id.as_str()))
    }
    pub fn get_message(id: &crate::MessageId) -> String {
        format!(
            "/api/v1/messages/{}",
            percent_encode_segment(&id.to_string())
        )
    }
    pub fn join_voice(conn_id: &crate::ConnId) -> String {
        format!(
            "/api/v1/connections/{}/voice",
            percent_encode_segment(conn_id.as_str())
        )
    }
    pub fn leave_voice(conn_id: &crate::ConnId) -> String {
        format!(
            "/api/v1/connections/{}/voice",
            percent_encode_segment(conn_id.as_str())
        )
    }
    pub fn remove_emote(name: &crate::EmoteName) -> String {
        format!("/api/v1/emotes/{}", percent_encode_segment(name.as_str()))
    }
    pub fn remove_member(id: &crate::UserId) -> String {
        format!(
            "/api/v1/members/{}/remove",
            percent_encode_segment(id.as_str())
        )
    }
    pub fn restart_voice(conn_id: &crate::ConnId) -> String {
        format!(
            "/api/v1/connections/{}/voice/restart",
            percent_encode_segment(conn_id.as_str())
        )
    }
    pub fn send_typing(conn_id: &crate::ConnId) -> String {
        format!(
            "/api/v1/connections/{}/typing",
            percent_encode_segment(conn_id.as_str())
        )
    }
    pub fn send_voice_answer(conn_id: &crate::ConnId) -> String {
        format!(
            "/api/v1/connections/{}/voice/answer",
            percent_encode_segment(conn_id.as_str())
        )
    }
    pub fn set_presence(conn_id: &crate::ConnId) -> String {
        format!(
            "/api/v1/connections/{}/presence",
            percent_encode_segment(conn_id.as_str())
        )
    }
    pub fn set_reaction(id: &crate::MessageId) -> String {
        format!(
            "/api/v1/messages/{}/reactions",
            percent_encode_segment(&id.to_string())
        )
    }
    pub fn set_voice_flags(conn_id: &crate::ConnId) -> String {
        format!(
            "/api/v1/connections/{}/voice",
            percent_encode_segment(conn_id.as_str())
        )
    }
    pub fn start_screen_share(conn_id: &crate::ConnId) -> String {
        format!(
            "/api/v1/connections/{}/screen-share",
            percent_encode_segment(conn_id.as_str())
        )
    }
    pub fn stop_screen_share(conn_id: &crate::ConnId) -> String {
        format!(
            "/api/v1/connections/{}/screen-share",
            percent_encode_segment(conn_id.as_str())
        )
    }
    pub fn unwatch_screen_share(conn_id: &crate::ConnId) -> String {
        format!(
            "/api/v1/connections/{}/watch",
            percent_encode_segment(conn_id.as_str())
        )
    }
    pub fn update_screen_share(conn_id: &crate::ConnId) -> String {
        format!(
            "/api/v1/connections/{}/screen-share",
            percent_encode_segment(conn_id.as_str())
        )
    }
    pub fn vouch_access_request(id: &crate::AccessRequestId) -> String {
        format!(
            "/api/v1/access-requests/{}/vouch",
            percent_encode_segment(id.as_str())
        )
    }
    pub fn watch_screen_share(conn_id: &crate::ConnId) -> String {
        format!(
            "/api/v1/connections/{}/watch",
            percent_encode_segment(conn_id.as_str())
        )
    }
}

#[cfg(test)]
mod generated_tests {
    use super::*;

    #[test]
    fn all_generated_secrets_redact_debug() {
        assert_eq!(
            format!("{:?}", PushToken::new("top-secret")),
            "PushToken(***)"
        );
    }

    #[test]
    fn replaced_scalar_examples_match_parsers() {
        assert!(
            serde_json::from_str::<crate::AccessRequestId>("\"acr_0123456789abcdef01234567\"")
                .is_ok(),
            "AccessRequestId: expected valid example \"acr_0123456789abcdef01234567\""
        );
        assert!(
            serde_json::from_str::<crate::AccessRequestId>("\"\"").is_err(),
            "AccessRequestId: expected invalid example \"\""
        );
        assert!(
            serde_json::from_str::<crate::AccessRequestId>("\"acr_123\"").is_err(),
            "AccessRequestId: expected invalid example \"acr_123\""
        );
        assert!(
            serde_json::from_str::<crate::AccessRequestId>("\"usr_0123456789abcdef01234567\"")
                .is_err(),
            "AccessRequestId: expected invalid example \"usr_0123456789abcdef01234567\""
        );
        assert!(
            serde_json::from_str::<crate::BlobId>("\"blb_0123456789abcdef01234567\"").is_ok(),
            "BlobId: expected valid example \"blb_0123456789abcdef01234567\""
        );
        assert!(
            serde_json::from_str::<crate::BlobId>("\"\"").is_err(),
            "BlobId: expected invalid example \"\""
        );
        assert!(
            serde_json::from_str::<crate::BlobId>("\"blb_zzzzzzzzzzzzzzzzzzzzzzzz\"").is_err(),
            "BlobId: expected invalid example \"blb_zzzzzzzzzzzzzzzzzzzzzzzz\""
        );
        assert!(
            serde_json::from_str::<crate::BlobId>("\"usr_0123456789abcdef01234567\"").is_err(),
            "BlobId: expected invalid example \"usr_0123456789abcdef01234567\""
        );
        assert!(
            serde_json::from_str::<crate::ConnId>("\"1\"").is_ok(),
            "ConnId: expected valid example \"1\""
        );
        assert!(
            serde_json::from_str::<crate::ConnId>("\"conn_42\"").is_ok(),
            "ConnId: expected valid example \"conn_42\""
        );
        assert!(
            serde_json::from_str::<crate::ConnId>("\"550e8400-e29b-41d4-a716-446655440000\"")
                .is_ok(),
            "ConnId: expected valid example \"550e8400-e29b-41d4-a716-446655440000\""
        );
        assert!(
            serde_json::from_str::<crate::ConnId>("\"\"").is_err(),
            "ConnId: expected invalid example \"\""
        );
        assert!(
            serde_json::from_str::<crate::ConnId>("\"has space\"").is_err(),
            "ConnId: expected invalid example \"has space\""
        );
        assert!(
            serde_json::from_str::<crate::ConnId>("\"a/b\"").is_err(),
            "ConnId: expected invalid example \"a/b\""
        );
        assert!(
            serde_json::from_str::<crate::DrawingEpoch>("0").is_ok(),
            "DrawingEpoch: expected valid example 0"
        );
        assert!(
            serde_json::from_str::<crate::DrawingEpoch>("1").is_ok(),
            "DrawingEpoch: expected valid example 1"
        );
        assert!(
            serde_json::from_str::<crate::DrawingEpoch>("3").is_ok(),
            "DrawingEpoch: expected valid example 3"
        );
        assert!(
            serde_json::from_str::<crate::DrawingEpoch>("-1").is_err(),
            "DrawingEpoch: expected invalid example -1"
        );
        assert!(
            serde_json::from_str::<crate::Email>("\"alice@example.com\"").is_ok(),
            "Email: expected valid example \"alice@example.com\""
        );
        assert!(
            serde_json::from_str::<crate::Email>("\"a+tag@sub.example.org\"").is_ok(),
            "Email: expected valid example \"a+tag@sub.example.org\""
        );
        assert!(
            serde_json::from_str::<crate::Email>("\"\"").is_err(),
            "Email: expected invalid example \"\""
        );
        assert!(
            serde_json::from_str::<crate::Email>("\"alice\"").is_err(),
            "Email: expected invalid example \"alice\""
        );
        assert!(
            serde_json::from_str::<crate::Email>("\"@example.com\"").is_err(),
            "Email: expected invalid example \"@example.com\""
        );
        assert!(
            serde_json::from_str::<crate::Email>("\"alice@example\"").is_err(),
            "Email: expected invalid example \"alice@example\""
        );
        assert!(
            serde_json::from_str::<crate::EmoteName>("\"kekw\"").is_ok(),
            "EmoteName: expected valid example \"kekw\""
        );
        assert!(
            serde_json::from_str::<crate::EmoteName>("\"Cat_Jam-1\"").is_ok(),
            "EmoteName: expected valid example \"Cat_Jam-1\""
        );
        assert!(
            serde_json::from_str::<crate::EmoteName>("\"\"").is_err(),
            "EmoteName: expected invalid example \"\""
        );
        assert!(
            serde_json::from_str::<crate::EmoteName>("\"bad space\"").is_err(),
            "EmoteName: expected invalid example \"bad space\""
        );
        assert!(
            serde_json::from_str::<crate::EmoteName>("\"no:colon\"").is_err(),
            "EmoteName: expected invalid example \"no:colon\""
        );
        assert!(
            serde_json::from_str::<crate::LobbyInstanceId>("\"lby_0123456789abcdef01234567\"")
                .is_ok(),
            "LobbyInstanceId: expected valid example \"lby_0123456789abcdef01234567\""
        );
        assert!(
            serde_json::from_str::<crate::LobbyInstanceId>("\"\"").is_err(),
            "LobbyInstanceId: expected invalid example \"\""
        );
        assert!(
            serde_json::from_str::<crate::LobbyInstanceId>("\"lby_0123\"").is_err(),
            "LobbyInstanceId: expected invalid example \"lby_0123\""
        );
        assert!(
            serde_json::from_str::<crate::LobbyInstanceId>("\"lby_0123456789ABCDEF01234567\"")
                .is_err(),
            "LobbyInstanceId: expected invalid example \"lby_0123456789ABCDEF01234567\""
        );
        assert!(
            serde_json::from_str::<crate::MagicCode>("\"12345678\"").is_ok(),
            "MagicCode: expected valid example \"12345678\""
        );
        assert!(
            serde_json::from_str::<crate::MagicCode>("\"00000000\"").is_ok(),
            "MagicCode: expected valid example \"00000000\""
        );
        assert!(
            serde_json::from_str::<crate::MagicCode>("\"\"").is_err(),
            "MagicCode: expected invalid example \"\""
        );
        assert!(
            serde_json::from_str::<crate::MagicCode>("\"1234567\"").is_err(),
            "MagicCode: expected invalid example \"1234567\""
        );
        assert!(
            serde_json::from_str::<crate::MagicCode>("\"1234567a\"").is_err(),
            "MagicCode: expected invalid example \"1234567a\""
        );
        assert!(
            serde_json::from_str::<crate::MessageId>("1").is_ok(),
            "MessageId: expected valid example 1"
        );
        assert!(
            serde_json::from_str::<crate::MessageId>("42").is_ok(),
            "MessageId: expected valid example 42"
        );
        assert!(
            serde_json::from_str::<crate::MessageId>("0").is_err(),
            "MessageId: expected invalid example 0"
        );
        assert!(
            serde_json::from_str::<crate::MessageId>("-1").is_err(),
            "MessageId: expected invalid example -1"
        );
        assert!(
            serde_json::from_str::<std::num::NonZeroU32>("1").is_ok(),
            "NonZeroU32: expected valid example 1"
        );
        assert!(
            serde_json::from_str::<std::num::NonZeroU32>("1920").is_ok(),
            "NonZeroU32: expected valid example 1920"
        );
        assert!(
            serde_json::from_str::<std::num::NonZeroU32>("0").is_err(),
            "NonZeroU32: expected invalid example 0"
        );
        assert!(
            serde_json::from_str::<crate::Nonce>("\"nonce-0123456789abcdef\"").is_ok(),
            "Nonce: expected valid example \"nonce-0123456789abcdef\""
        );
        assert!(
            serde_json::from_str::<crate::Nonce>("\"n1\"").is_ok(),
            "Nonce: expected valid example \"n1\""
        );
        assert!(
            serde_json::from_str::<crate::Nonce>("\"\"").is_err(),
            "Nonce: expected invalid example \"\""
        );
        assert!(
            serde_json::from_str::<crate::Nonce>("\"bad nonce\"").is_err(),
            "Nonce: expected invalid example \"bad nonce\""
        );
        assert!(
            serde_json::from_str::<crate::Nonce>("\"a/b\"").is_err(),
            "Nonce: expected invalid example \"a/b\""
        );
        assert!(
            serde_json::from_str::<crate::RequestLabel>("\"KQV\"").is_ok(),
            "RequestLabel: expected valid example \"KQV\""
        );
        assert!(
            serde_json::from_str::<crate::RequestLabel>("\"BCD\"").is_ok(),
            "RequestLabel: expected valid example \"BCD\""
        );
        assert!(
            serde_json::from_str::<crate::RequestLabel>("\"\"").is_err(),
            "RequestLabel: expected invalid example \"\""
        );
        assert!(
            serde_json::from_str::<crate::RequestLabel>("\"AAA\"").is_err(),
            "RequestLabel: expected invalid example \"AAA\""
        );
        assert!(
            serde_json::from_str::<crate::RequestLabel>("\"kq2\"").is_err(),
            "RequestLabel: expected invalid example \"kq2\""
        );
        assert!(
            serde_json::from_str::<crate::RequestLabel>("\"BCDF\"").is_err(),
            "RequestLabel: expected invalid example \"BCDF\""
        );
        assert!(
            serde_json::from_str::<crate::SendNonce>("\"nonce-0123456789abcdef\"").is_ok(),
            "SendNonce: expected valid example \"nonce-0123456789abcdef\""
        );
        assert!(
            serde_json::from_str::<crate::SendNonce>("\"\"").is_err(),
            "SendNonce: expected invalid example \"\""
        );
        assert!(
            serde_json::from_str::<crate::SendNonce>("\"too-short\"").is_err(),
            "SendNonce: expected invalid example \"too-short\""
        );
        assert!(
            serde_json::from_str::<crate::SendNonce>("\"bad nonce 0123456789\"").is_err(),
            "SendNonce: expected invalid example \"bad nonce 0123456789\""
        );
        assert!(
            serde_json::from_str::<crate::SevenTvId>("\"01F6M38F000000000000000000\"").is_ok(),
            "SevenTvId: expected valid example \"01F6M38F000000000000000000\""
        );
        assert!(
            serde_json::from_str::<crate::SevenTvId>("\"\"").is_err(),
            "SevenTvId: expected invalid example \"\""
        );
        assert!(
            serde_json::from_str::<crate::SevenTvId>("\"too-short\"").is_err(),
            "SevenTvId: expected invalid example \"too-short\""
        );
        assert!(
            serde_json::from_str::<crate::SevenTvId>("\"01F6M38F00000000000000000!\"").is_err(),
            "SevenTvId: expected invalid example \"01F6M38F00000000000000000!\""
        );
        assert!(
            serde_json::from_str::<crate::ShareId>("1").is_ok(),
            "ShareId: expected valid example 1"
        );
        assert!(
            serde_json::from_str::<crate::ShareId>("7").is_ok(),
            "ShareId: expected valid example 7"
        );
        assert!(
            serde_json::from_str::<crate::ShareId>("0").is_err(),
            "ShareId: expected invalid example 0"
        );
        assert!(
            serde_json::from_str::<crate::UserId>("\"usr_0123456789abcdef01234567\"").is_ok(),
            "UserId: expected valid example \"usr_0123456789abcdef01234567\""
        );
        assert!(
            serde_json::from_str::<crate::UserId>("\"\"").is_err(),
            "UserId: expected invalid example \"\""
        );
        assert!(
            serde_json::from_str::<crate::UserId>("\"usr_short\"").is_err(),
            "UserId: expected invalid example \"usr_short\""
        );
        assert!(
            serde_json::from_str::<crate::UserId>("\"USR_0123456789abcdef01234567\"").is_err(),
            "UserId: expected invalid example \"USR_0123456789abcdef01234567\""
        );
        assert!(
            serde_json::from_str::<crate::UserId>("\"blb_0123456789abcdef01234567\"").is_err(),
            "UserId: expected invalid example \"blb_0123456789abcdef01234567\""
        );
        assert!(
            serde_json::from_str::<crate::Username>("\"alice\"").is_ok(),
            "Username: expected valid example \"alice\""
        );
        assert!(
            serde_json::from_str::<crate::Username>("\"Bob_42\"").is_ok(),
            "Username: expected valid example \"Bob_42\""
        );
        assert!(
            serde_json::from_str::<crate::Username>("\"foo-bar\"").is_ok(),
            "Username: expected valid example \"foo-bar\""
        );
        assert!(
            serde_json::from_str::<crate::Username>("\"ab\"").is_err(),
            "Username: expected invalid example \"ab\""
        );
        assert!(
            serde_json::from_str::<crate::Username>("\"has space\"").is_err(),
            "Username: expected invalid example \"has space\""
        );
        assert!(
            serde_json::from_str::<crate::Username>("\"bad!\"").is_err(),
            "Username: expected invalid example \"bad!\""
        );
        assert!(
            serde_json::from_str::<crate::VoiceSessionId>("1").is_ok(),
            "VoiceSessionId: expected valid example 1"
        );
        assert!(
            serde_json::from_str::<crate::VoiceSessionId>("99").is_ok(),
            "VoiceSessionId: expected valid example 99"
        );
        assert!(
            serde_json::from_str::<crate::VoiceSessionId>("0").is_err(),
            "VoiceSessionId: expected invalid example 0"
        );
    }

    #[test]
    fn percent_encode_segment_escapes_delimiters() {
        assert_eq!(
            percent_encode_segment("a/b?c#d%20 e"),
            "a%2Fb%3Fc%23d%2520%20e"
        );
    }
}
