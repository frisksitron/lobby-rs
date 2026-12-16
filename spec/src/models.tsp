import "@typespec/http";
import "@typespec/openapi";
import "./scalars.tsp";

using TypeSpec.Http;
using TypeSpec.OpenAPI;

namespace Lobby;

// --- Error Envelope ---

model ErrorBody {
  code: ErrorCode;
  message: string;
  detail?: ErrorDetail;
  /** How long until a retry is accepted, relative to the server clock. */
  retryAfterMs?: uint64;
}

@error
model ErrorEnvelope {
  error: ErrorBody;
}

// --- Discovery & Core Entities ---

model LobbyInfo {
  instanceId: LobbyInstanceId;
  name: LobbyName;
  icon?: BlobId;
  uploadMaxBytes: uint64;
  /** Magic Codes mailed per email and client in the send window. */
  magicCodeSends: uint32;
  /** `false` when the Lobby is locked against Ask to Join. */
  joinRequestsEnabled: boolean;
  /** `false` until the Lobby's first Member joins with its bootstrap email. */
  setUp: boolean;
  /** Current owner; absent before set-up. */
  owner?: UserId;
  protocolVersion: uint32;
  serverVersion: ServerVersion;
  /** Sorted unique list of optional capabilities advertised by this server. */
  capabilities: string[];
}

model User {
  id: UserId;
  username: Username;
  avatar?: BlobId;
  createdAt: UnixMs;
}

model SourceSize {
  width: NonZeroU32;
  height: NonZeroU32;
}

model ScreenShare {
  shareId: ShareId;
  audio: boolean;
  /** Absent until the Sharer reports the source size. */
  source?: SourceSize;
  /** Present only while viewers may draw; absent means drawing is off. */
  drawing?: DrawingEpoch;
  quality: Quality;
}

model VoiceState {
  joining: boolean;
  muted: boolean;
  deafened: boolean;
  speaking: boolean;
  screenShare?: ScreenShare;
}

model Member {
  id: UserId;
  username: Username;
  avatar?: BlobId;
  createdAt: UnixMs;
  presence: Presence;
  /** Absent when not in Voice or when the `voice` capability is not advertised. */
  voice?: VoiceState;
}

model AccessRequest {
  id: AccessRequestId;
  username: Username;
  requesterLabel: RequesterLabel;
  createdAt: UnixMs;
}

model Emote {
  name: EmoteName;
  sevenTvId: SevenTvId;
  @minValue(1)
  @maxValue(512)
  width: uint16;
  @minValue(1)
  @maxValue(512)
  height: uint16;
  animated?: boolean = false;
  addedBy: UserId;
  createdAt: UnixMs;
}

model Preview {
  width: uint32;
  height: uint32;
}

model Attachment {
  id: BlobId;
  name: FileName;
  mimeType: MimeType;
  size: uint64;
  preview?: Preview;
}

model AuthorRef {
  id: UserId;
  /** Display copy; plain string so deactivated or legacy names always decode. */
  username: string;
  avatar?: BlobId;
  deactivated?: boolean = false;
}

model ReplyRef {
  id: MessageId;
  author?: AuthorRef;
  content?: string;
  deleted?: boolean = false;
}

model Reaction {
  emoji: ReactionEmoji;
  users: UserId[];
}

model Message {
  id: MessageId;
  author: AuthorRef;
  /** Free-text Markdown; length and nesting enforced by the domain layer. */
  content: string;
  attachments?: Attachment[];
  replyTo?: ReplyRef;
  reactions?: Reaction[];
  nonce: Nonce;
  createdAt: UnixMs;
  editedAt?: UnixMs;
}

model MessagePage {
  messages: Message[];
  hasMore: boolean;
  cursor: ChatCursor;
}

// --- Chat Events ---

model ChatCreated {
  kind: "created";
  message: Message;
}

model ChatEdited {
  kind: "edited";
  messageId: MessageId;
  content: string;
  editedAt: UnixMs;
}

model ChatDeleted {
  kind: "deleted";
  messageId: MessageId;
}

model ChatReactionSet {
  kind: "reaction_set";
  messageId: MessageId;
  userId: UserId;
  emoji: ReactionEmoji;
  active: boolean;
}

@discriminated(#{ envelope: "none", discriminatorPropertyName: "kind" })
@extension("x-lobby-extensible", true)
union ChatEvent {
  created: ChatCreated,
  edited: ChatEdited,
  deleted: ChatDeleted,
  reaction_set: ChatReactionSet,
}

model SequencedEvent {
  cursor: ChatCursor;
  event: ChatEvent;
}

// --- Auth DTOs ---

model SessionTokens {
  accessToken: AccessToken;
  accessExpiresAt: UnixMs;
  refreshToken: RefreshToken;
  refreshExpiresAt: UnixMs;
}

model SignedIn {
  user: User;
  tokens: SessionTokens;
}

model MagicCodeRequest {
  email: Email;
}

model MagicCodeRequested {
  challenge: MagicChallenge;
  label: RequestLabel;
}

model MagicCodeVerify {
  challenge: MagicChallenge;
  code: MagicCode;
}

model VerifySession {
  next: "session";
  session: SignedIn;
}

model VerifyPendingApproval {
  next: "pending_approval";
  waitToken: WaitToken;
}

model VerifyCreateLobby {
  next: "create_lobby";
  ticket: JoinTicket;
}

model VerifyAskToJoin {
  next: "ask_to_join";
  ticket: JoinTicket;
}

@discriminated(#{ envelope: "none", discriminatorPropertyName: "next" })
union VerifyOutcome {
  session: VerifySession,
  pending_approval: VerifyPendingApproval,
  create_lobby: VerifyCreateLobby,
  ask_to_join: VerifyAskToJoin,
}

model JoinRequest {
  ticket: JoinTicket;
  username: Username;
}

model JoinSession {
  next: "session";
  session: SignedIn;
}

model JoinPendingApproval {
  next: "pending_approval";
  waitToken: WaitToken;
}

@discriminated(#{ envelope: "none", discriminatorPropertyName: "next" })
union JoinOutcome {
  session: JoinSession,
  pending_approval: JoinPendingApproval,
}

model JoinStatusRequest {
  waitToken: WaitToken;
}

model JoinStatusPending {
  next: "pending_approval";
}

model JoinStatusSession {
  next: "session";
  session: SignedIn;
}

model JoinStatusDeclined {
  next: "declined";
}

@discriminated(#{ envelope: "none", discriminatorPropertyName: "next" })
union JoinStatus {
  pending_approval: JoinStatusPending,
  session: JoinStatusSession,
  declined: JoinStatusDeclined,
}

model RefreshRequest {
  refreshToken: RefreshToken;
}

model SignOutRequest {
  everywhere?: boolean = false;
}

// --- Chat Request DTOs ---

model MessageSend {
  nonce: SendNonce;
  content: string;
  attachmentIds?: BlobId[];
  replyTo?: MessageId;
}

// --- SSE Event Payloads ---

model ReadySyncDelta {
  kind: "delta";
  through: ChatCursor;
}

model ReadySyncReset {
  kind: "reset";
}

@discriminated(#{ envelope: "none", discriminatorPropertyName: "kind" })
union ReadySync {
  delta: ReadySyncDelta,
  reset: ReadySyncReset,
}

model Ready {
  connId: ConnId;
  protocolVersion: uint32;
  serverVersion: ServerVersion;
  heartbeatMs: uint32;
  me: UserId;
  email: Email;
  lobby: LobbyInfo;
  members: Member[];
  accessRequests: AccessRequest[];
  emotes?: Emote[];
  cursor: ChatCursor;
  sync: ReadySync;
}

model Pong {}

model Closed {
  reason: ClosedReason;
}

model MemberUpsert {
  member: Member;
}
