import "@typespec/http";
import "@typespec/openapi";
import "./models.tsp";

using TypeSpec.Http;
using TypeSpec.OpenAPI;

namespace Lobby;

model ShareStart {
  audio: boolean;
  quality: Quality;
}

model ShareUpdate {
  audio?: boolean;
  source?: SourceSize;
  drawing?: boolean;
}

model ShareWatch {
  sharerId: UserId;
}

model WatchDropped {
  frames: uint32;
  downlinkBps?: uint64;
}

/** Normalized point on the shared source (0..65535 on each axis). Sent over DataChannel `ink`. */
model InkPoint {
  x: uint16;
  y: uint16;
}

/** Lossy Ink stroke batch sent over the `ink` WebRTC DataChannel. */
model InkBatch {
  shareId: ShareId;
  epoch: DrawingEpoch;
  stroke: StrokeId;
  seq: uint32;
  prev?: InkPoint;
  points: InkPoint[];
  end: boolean;
}

/** Relayed Ink batch sent by the SFU over the `ink` WebRTC DataChannel. */
model InkRelay {
  authorId: UserId;
  batch: InkBatch;
}

@route("/api/v1/connections/{connId}")
@useAuth(BearerAuth)
interface ScreenShareOps {
  @route("/screen-share")
  @post
  @operationId("startScreenShare")
  @extension("x-lobby-capability", "screen_share")
  startScreenShare(@path connId: ConnId, @body body: ShareStart): NoContentResponse | ErrorEnvelope;

  @route("/screen-share")
  @patch(#{ implicitOptionality: false })
  @operationId("updateScreenShare")
  @extension("x-lobby-capability", "screen_share")
  updateScreenShare(
    @path connId: ConnId,
    @body body: ShareUpdate,
  ): NoContentResponse | ErrorEnvelope;

  @route("/screen-share")
  @delete
  @operationId("stopScreenShare")
  @extension("x-lobby-capability", "screen_share")
  stopScreenShare(@path connId: ConnId): NoContentResponse | ErrorEnvelope;

  @route("/watch")
  @put
  @operationId("watchScreenShare")
  @extension("x-lobby-capability", "screen_share")
  watchScreenShare(@path connId: ConnId, @body body: ShareWatch): NoContentResponse | ErrorEnvelope;

  @route("/watch")
  @delete
  @operationId("unwatchScreenShare")
  @extension("x-lobby-capability", "screen_share")
  unwatchScreenShare(@path connId: ConnId): NoContentResponse | ErrorEnvelope;
}
