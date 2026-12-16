import "@typespec/http";
import "@typespec/openapi";
import "./models.tsp";

using TypeSpec.Http;
using TypeSpec.OpenAPI;

namespace Lobby;

model VoiceFlags {
  muted: boolean;
  deafened: boolean;
}

model VoiceJoined {
  voiceSessionId: VoiceSessionId;
  muted: boolean;
  deafened: boolean;
}

model RtcTrack {
  mid: RtcMid;
  userId: UserId;
  purpose: TrackPurpose;
}

model RtcOffer {
  voiceSessionId: VoiceSessionId;
  rev: OfferRev;
  sdp: Sdp;
  /** Complete RTP media mid table for this offer (excludes the `m=application` DataChannel). */
  tracks: RtcTrack[];
}

model RtcAnswer {
  voiceSessionId: VoiceSessionId;
  rev: OfferRev;
  sdp: Sdp;
}

model RtcRestart {
  voiceSessionId: VoiceSessionId;
}

model VoiceSpeaking {
  userId: UserId;
  speaking: boolean;
}

model VoiceEnded {
  voiceSessionId: VoiceSessionId;
  reason: VoiceEndReason;
}

@route("/api/v1/connections/{connId}/voice")
@useAuth(BearerAuth)
interface Voice {
  @post
  @operationId("joinVoice")
  @extension("x-lobby-capability", "voice")
  joinVoice(@path connId: ConnId, @body body: VoiceFlags): VoiceJoined | ErrorEnvelope;

  @patch(#{ implicitOptionality: false })
  @operationId("setVoiceFlags")
  @extension("x-lobby-capability", "voice")
  setVoiceFlags(@path connId: ConnId, @body body: VoiceFlags): VoiceFlags | ErrorEnvelope;

  @delete
  @operationId("leaveVoice")
  @extension("x-lobby-capability", "voice")
  leaveVoice(@path connId: ConnId): NoContentResponse | ErrorEnvelope;

  @route("/answer")
  @post
  @operationId("sendVoiceAnswer")
  @extension("x-lobby-capability", "voice")
  sendVoiceAnswer(@path connId: ConnId, @body body: RtcAnswer): NoContentResponse | ErrorEnvelope;

  @route("/restart")
  @post
  @operationId("restartVoice")
  @extension("x-lobby-capability", "voice")
  restartVoice(@path connId: ConnId, @body body: RtcRestart): NoContentResponse | ErrorEnvelope;
}
