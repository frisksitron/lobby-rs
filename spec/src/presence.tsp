import "@typespec/http";
import "@typespec/openapi";
import "./models.tsp";

using TypeSpec.Http;
using TypeSpec.OpenAPI;

namespace Lobby;

model PresenceSet {
  /** Requested presence: `online`, `idle`, or `dnd`; `offline` is rejected with `400`. */
  presence: Presence;
}

model TypingStart {
  userId: UserId;
}

@route("/api/v1/connections/{connId}")
@useAuth(BearerAuth)
interface ConnectionPresence {
  @route("/presence")
  @put
  @operationId("setPresence")
  setPresence(@path connId: ConnId, @body body: PresenceSet): NoContentResponse | ErrorEnvelope;

  @route("/typing")
  @post
  @operationId("sendTyping")
  sendTyping(@path connId: ConnId): NoContentResponse | ErrorEnvelope;
}
