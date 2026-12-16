import "@typespec/http";
import "@typespec/openapi";
import "./models.tsp";

using TypeSpec.Http;
using TypeSpec.OpenAPI;

namespace Lobby;

@route("/api/v1/lobby")
interface LobbyDiscovery {
  @get
  @operationId("getLobby")
  getLobby(): LobbyInfo | ErrorEnvelope;
}

@route("/api/v1/auth")
interface Auth {
  @route("/magic-code")
  @post
  @operationId("requestMagicCode")
  requestMagicCode(@body body: MagicCodeRequest): MagicCodeRequested | ErrorEnvelope;

  @route("/magic-code/verify")
  @post
  @operationId("verifyMagicCode")
  verifyMagicCode(@body body: MagicCodeVerify): VerifyOutcome | ErrorEnvelope;

  @route("/join")
  @post
  @operationId("joinLobby")
  joinLobby(@body body: JoinRequest): JoinOutcome | ErrorEnvelope;

  @route("/join/status")
  @post
  @operationId("checkJoinStatus")
  checkJoinStatus(@body body: JoinStatusRequest): JoinStatus | ErrorEnvelope;

  @route("/refresh")
  @post
  @operationId("refreshSession")
  refreshSession(@body body: RefreshRequest): SessionTokens | ErrorEnvelope;

  @route("/sign-out")
  @post
  @useAuth(BearerAuth)
  @operationId("signOut")
  signOut(@body body: SignOutRequest): NoContentResponse | ErrorEnvelope;
}

@route("/api/v1/events")
@useAuth(BearerAuth)
interface Events {
  @get
  @operationId("streamEvents")
  streamEvents(
    @query presence?: Presence,
    @header("Last-Event-ID") lastEventId?: string,
  ): {
    @statusCode statusCode: 200;
    @header("content-type") contentType: "text/event-stream";
    @body body: string;
  } | ErrorEnvelope;
}

@route("/api/v1/connections/{connId}")
@useAuth(BearerAuth)
interface ConnectionCore {
  @route("/heartbeat")
  @post
  @operationId("connectionHeartbeat")
  heartbeat(@path connId: ConnId): NoContentResponse | ErrorEnvelope;
}

@route("/api/v1/messages")
@useAuth(BearerAuth)
interface MessagesCore {
  /** Returns messages in ascending `id` order (oldest first), default limit 50, max 100. */
  @get
  @operationId("listMessages")
  listMessages(
    /** Exclusive upper bound (`id < before`). */
    @query before?: MessageId,
    @query limit?: uint8,
  ): MessagePage | ErrorEnvelope;

  @post
  @operationId("sendMessage")
  sendMessage(
    @body body: MessageSend,
  ):
    | {
        @statusCode statusCode: 201;
        @body body: Message;
      }
    | {
        @statusCode statusCode: 200;
        @body body: Message;
      }
    | ErrorEnvelope;

  @route("/{id}")
  @get
  @operationId("getMessage")
  getMessage(@path id: MessageId): Message | ErrorEnvelope;
}
