//! Voice signaling payloads. The server is the only SDP offerer: it emits `event: rtc_offer`
//! with the full mid table, and the client answers via `POST /connections/{connId}/voice/answer`.

use std::{fmt, num::NonZeroU32, time::Duration};

use serde::{Deserialize, Serialize};

pub use crate::generated::{
    RtcAnswer, RtcMid, RtcOffer, RtcRestart, RtcTrack, ShareStart, ShareUpdate, ShareWatch,
    SourceSize, TrackPurpose, VoiceEndReason, VoiceEnded, VoiceFlags, VoiceJoined, VoiceSpeaking,
    WatchDropped,
};

/// An SDP body. It carries ICE credentials and the DTLS fingerprint, so `Debug` prints only its
/// length: SDP reaches logs only deliberately, at `trace`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Sdp(String);

impl Sdp {
    pub fn new(sdp: impl Into<String>) -> Self {
        Self(sdp.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0
    }
}

impl fmt::Debug for Sdp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Sdp({} bytes)", self.0.len())
    }
}

/// How long a Member still counts as speaking after their last voice packet whose RFC 6464 V
/// flag was set, when no packet has said otherwise since: muted, DTX and loss send nothing. The
/// sender's VAD holds the flag through pauses itself; this only covers the gap.
pub const SPEAKING_HANGOVER: Duration = Duration::from_millis(200);

/// How long a client tries to get a broken media path back before it leaves Voice: `attempts`
/// ICE restarts of `timeout` each. Not on the wire; the server waits for a restarting client
/// from the same numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RestartPolicy {
    pub attempts: NonZeroU32,
    pub timeout: Duration,
}

impl RestartPolicy {
    pub const DEFAULT: RestartPolicy = RestartPolicy {
        attempts: NonZeroU32::new(3).unwrap(),
        timeout: Duration::from_secs(10),
    };

    /// Every attempt, back to back.
    pub const fn window(self) -> Duration {
        self.timeout.saturating_mul(self.attempts.get())
    }
}

impl Default for RestartPolicy {
    fn default() -> Self {
        Self::DEFAULT
    }
}
