import "@typespec/openapi";

using TypeSpec.OpenAPI;

namespace Lobby;

// --- Hand-written validated primitives (replaced in Rust codegen) ---

/** Prefixed Member identifier: `usr_` followed by 24 lowercase hex characters. */
@pattern("^usr_[0-9a-f]{24}$")
@extension("x-lobby-examples-valid", #["usr_0123456789abcdef01234567"])
@extension("x-lobby-examples-invalid", #["", "usr_short", "USR_0123456789abcdef01234567", "blb_0123456789abcdef01234567"])
scalar UserId extends string;

/** Prefixed Ask to Join identifier: `acr_` followed by 24 lowercase hex characters. */
@pattern("^acr_[0-9a-f]{24}$")
@extension("x-lobby-examples-valid", #["acr_0123456789abcdef01234567"])
@extension("x-lobby-examples-invalid", #["", "acr_123", "usr_0123456789abcdef01234567"])
scalar AccessRequestId extends string;

/** Media capability identifier: `blb_` followed by 24 lowercase hex characters. */
@pattern("^blb_[0-9a-f]{24}$")
@extension("x-lobby-examples-valid", #["blb_0123456789abcdef01234567"])
@extension("x-lobby-examples-invalid", #["", "blb_zzzzzzzzzzzzzzzzzzzzzzzz", "usr_0123456789abcdef01234567"])
scalar BlobId extends string;

/** Per-database Lobby identifier: `lby_` followed by 24 lowercase hex characters. */
@pattern("^lby_[0-9a-f]{24}$")
@extension("x-lobby-examples-valid", #["lby_0123456789abcdef01234567"])
@extension("x-lobby-examples-invalid", #["", "lby_0123", "lby_0123456789ABCDEF01234567"])
scalar LobbyInstanceId extends string;

/** Live SSE connection identifier assigned by the server in `ready`. */
@pattern("^[A-Za-z0-9_-]{1,64}$")
@extension("x-lobby-examples-valid", #["1", "conn_42", "550e8400-e29b-41d4-a716-446655440000"])
@extension("x-lobby-examples-invalid", #["", "has space", "a/b"])
scalar ConnId extends string;

/** Client-chosen idempotency key returned on `Message` (1-64 chars). */
@pattern("^[A-Za-z0-9_-]{1,64}$")
@extension("x-lobby-examples-valid", #["nonce-0123456789abcdef", "n1"])
@extension("x-lobby-examples-invalid", #["", "bad nonce", "a/b"])
scalar Nonce extends string;

/** Client-chosen idempotency key required by `POST /api/v1/messages` (16-64 chars). */
@pattern("^[A-Za-z0-9_-]{16,64}$")
@extension("x-lobby-examples-valid", #["nonce-0123456789abcdef"])
@extension("x-lobby-examples-invalid", #["", "too-short", "bad nonce 0123456789"])
scalar SendNonce extends string;

/** Positive message sequence number in the Lobby's single chat (monotonic, `<= 2^53 - 1`). */
@minValue(1)
@extension("x-lobby-examples-valid", #[1, 42])
@extension("x-lobby-examples-invalid", #[0, -1])
scalar MessageId extends int64;

/** Monotonic chat event log cursor (`0` before the first chat event, `<= 2^53 - 1`). */
@minValue(0)
scalar ChatCursor extends uint64;

/** Positive server-assigned Voice session identifier (monotonic, `<= 2^53 - 1`). */
@minValue(1)
@extension("x-lobby-examples-valid", #[1, 99])
@extension("x-lobby-examples-invalid", #[0])
scalar VoiceSessionId extends uint64;

/** Monotonic SDP offer revision within a Voice session. */
scalar OfferRev extends uint32;

/** Positive server-assigned Screen Share identifier (monotonic, `<= 2^53 - 1`). */
@minValue(1)
@extension("x-lobby-examples-valid", #[1, 7])
@extension("x-lobby-examples-invalid", #[0])
scalar ShareId extends uint64;

/** Monotonic drawing epoch counter for Screen Share Ink. */
@minValue(0)
@extension("x-lobby-examples-valid", #[0, 1, 3])
@extension("x-lobby-examples-invalid", #[-1])
scalar DrawingEpoch extends uint32;

/** Author-chosen Ink stroke identifier, unique per author per share. */
@minValue(0)
scalar StrokeId extends uint32;

/** Positive pixel dimension. */
@minValue(1)
@extension("x-lobby-examples-valid", #[1, 1920])
@extension("x-lobby-examples-invalid", #[0])
scalar NonZeroU32 extends uint32;

/** Milliseconds since the Unix epoch (`<= 2^53 - 1`). */
scalar UnixMs extends int64;

/** Normalized email address (`local@domain.tld`, up to 254 chars). */
@maxLength(254)
@extension("x-lobby-examples-valid", #["alice@example.com", "a+tag@sub.example.org"])
@extension("x-lobby-examples-invalid", #["", "alice", "@example.com", "alice@example"])
scalar Email extends string;

/** Member display name: 3-32 characters of `[A-Za-z0-9_-]`. */
@pattern("^[A-Za-z0-9_-]{3,32}$")
@extension("x-lobby-examples-valid", #["alice", "Bob_42", "foo-bar"])
@extension("x-lobby-examples-invalid", #["ab", "has space", "bad!"])
scalar Username extends string;

/** 7TV emote short name: 1-32 characters of `[A-Za-z0-9_-]`. */
@pattern("^[A-Za-z0-9_-]{1,32}$")
@extension("x-lobby-examples-valid", #["kekw", "Cat_Jam-1"])
@extension("x-lobby-examples-invalid", #["", "bad space", "no:colon"])
scalar EmoteName extends string;

/** 7TV emote identifier: 20-32 ASCII alphanumeric characters. */
@pattern("^[A-Za-z0-9]{20,32}$")
@extension("x-lobby-examples-valid", #["01F6M38F000000000000000000"])
@extension("x-lobby-examples-invalid", #["", "too-short", "01F6M38F00000000000000000!"])
scalar SevenTvId extends string;

/** Three capital consonants naming one Magic Code request (e.g. `KQV`). */
@pattern("^[BCDFGHJKLMNPQRSTVWXZ]{3}$")
@extension("x-lobby-examples-valid", #["KQV", "BCD"])
@extension("x-lobby-examples-invalid", #["", "AAA", "kq2", "BCDF"])
scalar RequestLabel extends string;

// --- Secret scalars (redacted in Debug, zeroized on drop) ---

/** Opaque bearer access token. */
@secret
scalar AccessToken extends string;

/** Opaque rotating refresh token. */
@secret
scalar RefreshToken extends string;

/** Opaque Magic Code challenge identifier bound to the requesting device. */
@secret
scalar MagicChallenge extends string;

/** Eight ASCII digits mailed to the requester. */
@secret
@pattern("^[0-9]{8}$")
@extension("x-lobby-examples-valid", #["12345678", "00000000"])
@extension("x-lobby-examples-invalid", #["", "1234567", "1234567a"])
scalar MagicCode extends string;

/** One-time ticket proving email ownership before choosing a username. */
@secret
scalar JoinTicket extends string;

/** Secret token used to poll an Ask to Join request until Vouched or Declined. */
@secret
scalar WaitToken extends string;

/** Push subscription authentication token (generated secret newtype, 1-512 chars). */
@secret
@minLength(1)
@maxLength(512)
scalar PushToken extends string;

/** WebRTC Session Description Protocol payload. */
@secret
scalar Sdp extends string;

// --- Generated non-secret branded scalars ---

/** Human-readable Lobby title. */
scalar LobbyName extends string;

/** Server software version string (e.g. `0.5.2`). */
scalar ServerVersion extends string;

/** Sanitized attachment filename. */
scalar FileName extends string;

/** MIME media type string (e.g. `image/png`). */
scalar MimeType extends string;

/** Masked email label shown on an Ask to Join request. */
scalar RequesterLabel extends string;

/** Reaction emoji string (Unicode grapheme or `7tv:<SevenTvId>`). Domain handler validates. */
scalar ReactionEmoji extends string;

/** Client-chosen opaque device identifier for push subscriptions (1-128 chars). */
@pattern("^[A-Za-z0-9_.-]{1,128}$")
scalar DeviceId extends string;

/** Push relay HTTPS URL registered by a client device (1-512 chars). */
@minLength(1)
@maxLength(512)
scalar PushEndpoint extends string;

/** WebRTC SDP media identifier (`a=mid:<mid>`). */
scalar RtcMid extends string;

// --- Enums ---

/** Member presence state. `offline` cannot be set by a client. */
enum Presence {
  online: "online",
  idle: "idle",
  dnd: "dnd",
  offline: "offline",
}

/** Maximum Screen Share resolution tier. */
enum Quality {
  UpTo1080: "1080",
  UpTo1440: "1440",
  UpTo2160: "2160",
}

/** Outcome of an Ask to Join request. */
enum AccessRequestOutcome {
  vouched_in: "vouched_in",
  declined: "declined",
}

/** Per-device notification preference for push wake-ups. */
enum NotificationLevel {
  mentions: "mentions",
  all: "all",
  muted: "muted",
}

/** Why a Lobby woke a device via push. */
@extension("x-lobby-extensible", true)
enum PushWakeupKind {
  mention: "mention",
  reply: "reply",
  message: "message",
  access_request: "access_request",
}

/** Semantic role of an RTP m-line inside an `RtcOffer`. */
@extension("x-lobby-extensible", true)
enum TrackPurpose {
  voice_audio: "voice-audio",
  screen_video: "screen-video",
  screen_audio: "screen-audio",
  watch_video: "watch-video",
  watch_audio: "watch-audio",
}

/** Why the server ended a Member's Voice session. */
@extension("x-lobby-extensible", true)
enum VoiceEndReason {
  timeout: "timeout",
  failed: "failed",
  connection_lost: "connection_lost",
  replaced: "replaced",
  kicked: "kicked",
  shutdown: "shutdown",
}

/** Stable wire error codes shared across all HTTP endpoints. */
@extension("x-lobby-extensible", true)
enum ErrorCode {
  AuthFailed: "AUTH_FAILED",
  AuthExpired: "AUTH_EXPIRED",
  Forbidden: "FORBIDDEN",
  InvalidRequest: "INVALID_REQUEST",
  PayloadTooLarge: "PAYLOAD_TOO_LARGE",
  NotFound: "NOT_FOUND",
  Conflict: "CONFLICT",
  RateLimited: "RATE_LIMITED",
  LimitReached: "LIMIT_REACHED",
  Unavailable: "UNAVAILABLE",
  InternalError: "INTERNAL_ERROR",
  ConnectionClosed: "CONNECTION_CLOSED",
  AttachmentInvalid: "ATTACHMENT_INVALID",
  MessageTooLong: "MESSAGE_TOO_LONG",
  MessageTooNested: "MESSAGE_TOO_NESTED",
  VoiceJoinCooldown: "VOICE_JOIN_COOLDOWN",
  VoiceStateCooldown: "VOICE_STATE_COOLDOWN",
  VoiceJoinFailed: "VOICE_JOIN_FAILED",
  NotInVoice: "NOT_IN_VOICE",
  VoiceStateInvalidTransition: "VOICE_STATE_INVALID_TRANSITION",
  VoiceNegotiationInvalidState: "VOICE_NEGOTIATION_INVALID_STATE",
  VoiceNegotiationFailed: "VOICE_NEGOTIATION_FAILED",
  VoiceNegotiationTimeout: "VOICE_NEGOTIATION_TIMEOUT",
  SignalingRateLimited: "SIGNALING_RATE_LIMITED",
}

/** Specific reason refining an `ErrorCode`. */
@extension("x-lobby-extensible", true)
enum ErrorDetail {
  UsernameTaken: "USERNAME_TAKEN",
  EmailTaken: "EMAIL_TAKEN",
  Locked: "LOCKED",
  NotSetUp: "NOT_SET_UP",
  NotOwner: "NOT_OWNER",
  CannotRemoveOwner: "CANNOT_REMOVE_OWNER",
  TooManyAttempts: "TOO_MANY_ATTEMPTS",
  EmoteNameTaken: "EMOTE_NAME_TAKEN",
}

/** Terminal reason sent in SSE `event: closed` before ending the stream. */
@extension("x-lobby-extensible", true)
enum ClosedReason {
  SessionRevoked: "session_revoked",
  Removed: "removed",
  Replaced: "replaced",
  SlowConsumer: "slow_consumer",
  AuthExpired: "auth_expired",
  HeartbeatTimeout: "heartbeat_timeout",
  GoingAway: "going_away",
}
