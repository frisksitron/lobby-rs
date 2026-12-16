import "@typespec/http";
import "@typespec/openapi";
import "./models.tsp";

using TypeSpec.Http;
using TypeSpec.OpenAPI;

namespace Lobby;

model EmoteAdd {
  name: EmoteName;
  sevenTvId: SevenTvId;
  @minValue(1)
  @maxValue(512)
  width: uint16;
  @minValue(1)
  @maxValue(512)
  height: uint16;
  animated?: boolean = false;
}

model EmoteUpsert {
  emote: Emote;
}

model EmoteRemoved {
  name: EmoteName;
}

model PushSubscriptionRequest {
  deviceId: DeviceId;
  endpoint: PushEndpoint;
  token: PushToken;
  level: NotificationLevel;
}

/** Opaque wake-up payload POSTed by the server to a device's registered push endpoint. */
model PushWakeup {
  token: PushToken;
  lobbyInstanceId: LobbyInstanceId;
  kind: PushWakeupKind;
  messageId?: MessageId;
}

@route("/api/v1/emotes")
@useAuth(BearerAuth)
interface Emotes {
  @post
  @operationId("addEmote")
  @extension("x-lobby-capability", "emotes_7tv")
  addEmote(@body body: EmoteAdd): {
    @statusCode statusCode: 201;
    @body body: Emote;
  } | ErrorEnvelope;

  @route("/{name}")
  @delete
  @operationId("removeEmote")
  @extension("x-lobby-capability", "emotes_7tv")
  removeEmote(@path name: EmoteName): NoContentResponse | ErrorEnvelope;
}

@route("/api/v1/push/subscription")
@useAuth(BearerAuth)
interface Push {
  @put
  @operationId("upsertPushSubscription")
  @extension("x-lobby-capability", "push")
  upsertPushSubscription(@body body: PushSubscriptionRequest): NoContentResponse | ErrorEnvelope;

  @route("/{deviceId}")
  @delete
  @operationId("deletePushSubscription")
  @extension("x-lobby-capability", "push")
  deletePushSubscription(@path deviceId: DeviceId): NoContentResponse | ErrorEnvelope;
}
