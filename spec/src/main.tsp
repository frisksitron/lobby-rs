import "@typespec/http";
import "@typespec/openapi";
import "./scalars.tsp";
import "./models.tsp";
import "./core_slice.tsp";
import "./chat.tsp";
import "./presence.tsp";
import "./admission_media.tsp";
import "./emotes_push.tsp";
import "./voice.tsp";
import "./screen_share.tsp";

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
  member_removed: MemberRemoved;
  access_request_upsert: AccessRequestUpsert;
  access_request_removed: AccessRequestRemoved;
  lobby_update: LobbyUpdate;
  emote_upsert: EmoteUpsert;
  emote_removed: EmoteRemoved;
  typing_start: TypingStart;
  voice_speaking: VoiceSpeaking;
  rtc_offer: RtcOffer;
  voice_ended: VoiceEnded;
  watch_dropped: WatchDropped;
}
