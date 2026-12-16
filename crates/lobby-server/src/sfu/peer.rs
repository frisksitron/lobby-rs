//! One Member's connection to the SFU: its `Rtc` and the m-lines negotiated on it.

use std::time::Instant;

use lobby_protocol::{
    DrawingEpoch, Quality, RtcTrack, ShareId, SourceSize, TrackPurpose, UserId, VoiceSessionId,
};
use str0m::{Rtc, change::SdpPendingOffer, channel::ChannelId, media::Mid};
use tracing::info;

use super::{
    MediaPath,
    bitrate::AudioRate,
    ingress::AudioBudget,
    restart::{DeadPeer, IceRestart},
    speech::Speech,
    timeline::Timeline,
};
use crate::limits::SlidingWindow;

#[derive(Debug)]
pub(super) enum DownlinkSource {
    Inactive,
    /// In the outstanding offer's tracks, but nothing is written to the m-line until the peer
    /// answers: before that the client's mid table cannot route its media.
    Pending(UserId),
    Committed(UserId),
}

impl DownlinkSource {
    pub(super) fn assigned(&self) -> Option<&UserId> {
        match self {
            Self::Inactive => None,
            Self::Pending(user) | Self::Committed(user) => Some(user),
        }
    }

    pub(super) fn committed(&self) -> Option<&UserId> {
        match self {
            Self::Committed(user) => Some(user),
            Self::Inactive | Self::Pending(_) => None,
        }
    }

    pub(super) fn assign(&mut self, user: UserId) {
        *self = Self::Pending(user);
    }

    pub(super) fn deactivate(&mut self) {
        *self = Self::Inactive;
    }

    pub(super) fn commit(&mut self) {
        *self = match std::mem::replace(self, Self::Inactive) {
            Self::Pending(user) => Self::Committed(user),
            other => other,
        };
    }
}

#[derive(Debug)]
pub(super) struct Downlink {
    pub(super) mid: Mid,
    pub(super) source: DownlinkSource,
}

/// A Viewer's watch m-lines: the share on screen, and the next one getting ready.
pub(super) const WATCH_LINES: usize = 2;

#[derive(Debug, Clone, Copy)]
pub(super) struct ShareWanted {
    pub(super) quality: Quality,
    pub(super) audio: bool,
    pub(super) source: Option<SourceSize>,
}

impl ShareWanted {
    pub(super) fn bps(&self) -> u32 {
        match self.source {
            Some(s) => self.quality.bps_from((s.width.get(), s.height.get())),
            None => self.quality.bps(),
        }
    }
}

/// Stays receiving between shares: an inactive m-line drops what the Sharer sent before hearing
/// of the stop, and the next share's first frame would wait on that hole.
#[derive(Debug)]
pub(super) struct ShareUplink {
    pub(super) mid: Mid,
    pub(super) audio_mid: Mid,
    pub(super) audio_in: AudioBudget,
    pub(super) video_seen: bool,
    pub(super) last_keyframe_req: Option<Instant>,
}

impl ShareUplink {
    pub(super) fn new(mid: Mid, audio_mid: Mid) -> Self {
        Self {
            mid,
            audio_mid,
            audio_in: AudioBudget::new(),
            video_seen: false,
            last_keyframe_req: None,
        }
    }
}

/// What a watch line sends its Viewer. At most one line of a Viewer is on screen (`Live`,
/// `Recovering` or `Behind`): another line only goes live once it carries the share asked for,
/// and then every other line stops.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Shows {
    /// Nothing until a keyframe, since a decoder cannot start from a delta frame: the line was
    /// just pointed at its Sharer, or a Watch resumed it. It waits only while its Sharer is the
    /// one asked for.
    NotYet,
    /// Its Sharer's picture is on screen, and goes on while the next share gets ready.
    Live,
    Recovering,
    Behind,
    /// Nothing: its Watch ended, its share ended, or another line took over.
    Stopped,
}

impl Shows {
    pub(super) fn on_screen(self) -> bool {
        matches!(self, Self::Live | Self::Recovering | Self::Behind)
    }
}

#[derive(Debug)]
pub(super) struct WatchDownlink {
    pub(super) mid: Mid,
    pub(super) audio_mid: Mid,
    pub(super) source: DownlinkSource,
    pub(super) shows: Shows,
    pub(super) asked_at: Option<Instant>,
    /// The last keyframe written to the line, in bytes: its time on the downlink is no backlog.
    pub(super) keyframe_bytes: usize,
    pub(super) dropped: u32,
    /// The downlink's own media timeline: whatever Sharer (or new encoder of the same one) it
    /// carries, its RTP time only moves forward. A receiver drops frames whose time went back
    /// after its stream paused, which a re-pointed downlink otherwise does.
    pub(super) timeline: Timeline,
    pub(super) audio_timeline: Timeline,
}

impl WatchDownlink {
    pub(super) fn new(mid: Mid, audio_mid: Mid, source: UserId) -> Self {
        Self {
            mid,
            audio_mid,
            source: DownlinkSource::Pending(source),
            shows: Shows::NotYet,
            asked_at: None,
            keyframe_bytes: 0,
            dropped: 0,
            timeline: Timeline::video(),
            audio_timeline: Timeline::audio(),
        }
    }

    pub(super) fn repoint(&mut self, source: UserId) {
        self.source.assign(source);
        self.shows = Shows::NotYet;
        self.asked_at = None;
        self.timeline.reanchor();
        self.audio_timeline.reanchor();
    }

    pub(super) fn admits(&mut self, keyframe: bool) -> bool {
        match self.shows {
            Shows::Live => true,
            Shows::Behind | Shows::Recovering if !keyframe => {
                self.dropped += 1;
                false
            }
            _ => keyframe,
        }
    }

    pub(super) fn keyframe_sent(&mut self, bytes: usize) {
        self.shows = Shows::Live;
        self.keyframe_bytes = bytes;
    }

    pub(super) fn lost(&mut self) {
        if self.shows == Shows::Live {
            self.shows = Shows::Recovering;
        }
    }

    pub(super) fn fall_behind_newly(&mut self) -> bool {
        if !self.shows.on_screen() {
            return false;
        }
        self.dropped += 1;
        std::mem::replace(&mut self.shows, Shows::Behind) != Shows::Behind
    }
}

pub(super) struct Peer {
    pub(super) user: UserId,
    pub(super) vsid: VoiceSessionId,
    pub(super) rtc: Rtc,
    pub(super) pending: Option<(u32, SdpPendingOffer)>,
    pub(super) rev: u32,
    pub(super) answered: bool,
    pub(super) connected: bool,
    /// Joined while another peer still had a line for this Member. The others are offered it
    /// only once it connects, so their old lines go inactive first and a client never plays the
    /// new stream in the old one's slot. An old peer may be reaped before anyone looks.
    pub(super) rejoined: bool,
    pub(super) muted: bool,
    /// The server's one verdict on whether the Member speaks, which the Lobby broadcasts.
    pub(super) speech: Speech,
    pub(super) closing: bool,
    pub(super) uplink: Mid,
    pub(super) downlinks: Vec<Downlink>,
    /// Server-offered unreliable unordered DataChannel (`ink`) for Screen Share drawing.
    pub(super) ink_channel: Option<ChannelId>,
    pub(super) ink_open: bool,
    /// Active streaming share id and epoch while "Let viewers draw" is enabled.
    pub(super) ink_drawing: Option<(ShareId, DrawingEpoch)>,
    pub(super) ink_budget: SlidingWindow,
    pub(super) share_wanted: Option<ShareWanted>,
    pub(super) share: Option<ShareUplink>,
    pub(super) watch_wanted: Option<UserId>,
    /// At most [`WATCH_LINES`]: on a switch the share on screen keeps its line while the next
    /// one gets ready on the other.
    pub(super) watch: Vec<WatchDownlink>,
    /// The latest BWE estimate of the SFU's sending to this peer, its downlink.
    pub(super) downlink_bps: Option<u64>,
    pub(super) audio_out: AudioRate,
    pub(super) need_bps: u64,
    pub(super) next_timeout: Instant,
    /// The last datagram from the client: STUN, DTLS, RTP or RTCP.
    pub(super) last_heard: Option<Instant>,
    /// How DTLS and media go to the client: ICE's nominated pair.
    pub(super) path: Option<MediaPath>,
    pub(super) restart: IceRestart,
    pub(super) received: u64,
    pub(super) forwarded: u64,
    pub(super) muted_dropped: u64,
    /// What the voice uplink may still send before it is cut to its budget.
    pub(super) audio_in: AudioBudget,
    pub(super) over_budget_dropped: u64,
    pub(super) video_received: u64,
    pub(super) video_forwarded: u64,
    pub(super) share_audio_received: u64,
    pub(super) share_audio_forwarded: u64,
    pub(super) keyframe_requests: u64,
}

impl Peer {
    /// Graceful close: the DTLS close_notify goes out on the next drain. str0m closes locally
    /// without awaiting the peer's reply, so the `Rtc` dies within one loop turn.
    pub(super) fn close(&mut self) {
        self.closing = true;
        let _ = self.rtc.close();
    }

    /// ICE-lite reports `Disconnected` only after 15 s without a binding request, and str0m keeps
    /// the `Rtc` alive after it, so silence is timed here. The clock starts at the first
    /// datagram; until then the join watchdog bounds the peer.
    pub(super) fn dead_at(&self, limits: DeadPeer) -> Option<Instant> {
        if self.closing || !self.rtc.is_alive() {
            return None;
        }
        Some(self.last_heard? + self.restart.dead_after(limits))
    }

    pub(super) fn restart_wanted(&self, why: &str) {
        info!(user = %self.user, vsid = self.vsid.get(), why, "ice restart wanted");
    }

    pub(super) fn sharing(&self) -> bool {
        self.share_wanted.is_some() && self.share.is_some()
    }

    /// The Sharer whose video goes out on watch line `i` now: the share on screen, and the share
    /// asked for from its first keyframe on. The share on screen carries on until that one
    /// shows, so the Viewer is never left without a picture.
    pub(super) fn forwards(&self, i: usize) -> Option<&UserId> {
        let line = self.watch.get(i)?;
        let source = line.source.committed()?;
        match line.shows {
            Shows::Live | Shows::Recovering | Shows::Behind => Some(source),
            Shows::NotYet => (self.watch_wanted.as_ref() == Some(source)).then_some(source),
            Shows::Stopped => None,
        }
    }

    pub(super) fn watch_asked(&mut self, sharer: &UserId, now: Instant) -> bool {
        self.watch_wanted = Some(sharer.clone());
        let mut resumes = false;
        for w in &mut self.watch {
            if w.source.assigned() != Some(sharer) {
                if w.shows == Shows::NotYet {
                    w.shows = Shows::Stopped;
                }
                continue;
            }
            if w.shows == Shows::Stopped {
                w.shows = Shows::NotYet;
            }
            if w.source.committed().is_some() && w.shows != Shows::Live {
                w.asked_at = Some(now);
                resumes = true;
            }
        }
        resumes
    }

    /// Stop Watching: every line stops, and keeps its m-line for the next Watch.
    pub(super) fn unwatch(&mut self) {
        self.watch_wanted = None;
        for w in &mut self.watch {
            w.shows = Shows::Stopped;
        }
    }

    /// `sharer`'s share ended: their line stops, and so does a Watch of them, which the server
    /// forgets.
    pub(super) fn share_ended(&mut self, sharer: &UserId) {
        if self.watch_wanted.as_ref() == Some(sharer) {
            self.unwatch();
        }
        for w in &mut self.watch {
            if w.source.assigned() == Some(sharer) {
                w.shows = Shows::Stopped;
            }
        }
    }

    /// Line `i` showed its first picture of the share asked for: it is on screen now, and every
    /// other line stops.
    pub(super) fn shown(&mut self, i: usize) {
        for (j, w) in self.watch.iter_mut().enumerate() {
            if j != i {
                w.shows = Shows::Stopped;
            }
        }
    }

    pub(super) fn watched(&self) -> Vec<&UserId> {
        (0..self.watch.len())
            .filter_map(|i| self.forwards(i))
            .collect()
    }

    /// The Sharer whose share audio goes out on watch line `i`: the line on screen when one is
    /// showing, or the requested share before its first keyframe arrives, so two shares never
    /// play audio at once during a switch.
    pub(super) fn forwards_audio(&self, i: usize) -> Option<&UserId> {
        let line = self.watch.get(i)?;
        let source = line.source.committed()?;
        let any_on_screen = self.watch.iter().any(|w| w.shows.on_screen());
        if any_on_screen {
            line.shows.on_screen().then_some(source)
        } else {
            (line.shows == Shows::NotYet && self.watch_wanted.as_ref() == Some(source))
                .then_some(source)
        }
    }

    pub(super) fn mlines(&self) -> usize {
        // Voice uplink + optional ink application m-line + voice downlinks + share + watch lines.
        1 + usize::from(self.ink_channel.is_some())
            + self.downlinks.len()
            + 2 * usize::from(self.share.is_some())
            + 2 * self.watch.len()
    }

    pub(super) fn tracks(&self) -> Vec<RtcTrack> {
        let track = |mid: Mid, user: &UserId, purpose| RtcTrack {
            mid: mid.to_string().into(),
            user_id: user.clone(),
            purpose,
        };
        let mut tracks = vec![track(self.uplink, &self.user, TrackPurpose::VoiceAudio)];
        tracks.extend(self.downlinks.iter().filter_map(|d| {
            let source = d.source.assigned()?;
            Some(track(d.mid, source, TrackPurpose::VoiceAudio))
        }));
        if let Some(s) = &self.share {
            tracks.push(track(s.mid, &self.user, TrackPurpose::ScreenVideo));
            tracks.push(track(s.audio_mid, &self.user, TrackPurpose::ScreenAudio));
        }
        for w in &self.watch {
            if let Some(source) = w.source.assigned() {
                tracks.push(track(w.mid, source, TrackPurpose::WatchVideo));
                tracks.push(track(w.audio_mid, source, TrackPurpose::WatchAudio));
            }
        }
        tracks
    }
}
