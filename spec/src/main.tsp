import "@typespec/http";
import "@typespec/openapi";
import "./scalars.tsp";
import "./models.tsp";
import "./core_slice.tsp";

using TypeSpec.Http;
using TypeSpec.OpenAPI;

@service(#{ title: "Lobby Protocol" })
@info(#{ version: "1.0.0" })
namespace Lobby;

/**
 * Registry schema mapping every SSE `event:` name to its JSON payload model.
 * Never sent as a single JSON object on the wire.
 */
model SseEvents {
  ready: Ready;
  pong: Pong;
  closed: Closed;
  chat: SequencedEvent;
  member_upsert: MemberUpsert;
}
