//! Voice: the Session's side of one call (Screen Share and Watch live in `share.rs`).

use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};

use lobby_protocol::{
    ErrorCode, Member, RtcAnswer, RtcOffer, RtcRestart, UserId, VoiceEndReason, VoiceEnded,
    VoiceFlags, VoiceSessionId,
};
use tracing::{debug, info, warn};

use super::recovery::{PathRecovery, Step};
use super::share::LocalShare;
use super::watch::Watch;
use super::{Command, Session, UiEffect};
use crate::{
    ApiError, ApiKind, ConnError, Phase,
    connection::{CommandOk, ConnCommand, LiveEvent},
    copy,
    issues::IssueKind,
    media::{
        DEVICE_START_TIMEOUT, DeviceChoice, DeviceKind, MediaConfig, MediaError, PathState,
        ShareOpId, VoiceCallId, VoiceEvent, sounds::Sound,
    },
    state::{LobbyState, VoicePhase, VoiceUi},
    volume::Volume,
};

pub(crate) const OFFER_TIMEOUT: Duration = Duration::from_secs(10);

pub(super) struct Ended {
    kind: IssueKind,
    message: String,
}

impl Ended {
    pub(super) fn voice(message: impl Into<String>) -> Ended {
        Ended {
            kind: IssueKind::VoiceEnded,
            message: message.into(),
        }
    }

    pub(super) fn media(e: &MediaError) -> Ended {
        let (kind, message) = copy::media_failure(e);
        Ended { kind, message }
    }
}

/// Why the Session refused a Voice or Screen Share action itself: the words of its Issue.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(super) enum VoiceError {
    #[error("{}", copy::NOT_CONNECTED)]
    NotConnected,
    #[error("You have already joined.")]
    AlreadyInVoice,
    #[error("You have not joined.")]
    NotInVoice,
    #[error("{}", copy::VOICE_NOT_ACTIVE)]
    NotActive,
    #[error("{}", copy::SHARE_NOT_AVAILABLE)]
    ShareNotAvailable,
    #[error("{}", copy::SENDING_TOO_FAST)]
    TooFast,
    #[error("{0}")]
    Media(MediaError),
}

pub(super) fn not_running() -> MediaError {
    MediaError::Transport("voice media is not running".into())
}

impl From<ConnError> for VoiceError {
    fn from(e: ConnError) -> Self {
        match e {
            ConnError::NotConnected => VoiceError::NotConnected,
            ConnError::QueueFull => VoiceError::TooFast,
        }
    }
}

/// What lives only as long as one call. Ending the call drops it, and with it the share's
/// own view.
pub(super) struct VoiceCall {
    pub(super) id: VoiceCallId,
    stage: CallStage,
    /// Until the devices report ready: `POST /voice` goes out beside their opening, and a call
    /// whose devices fail or take too long leaves again.
    devices_due: Option<Instant>,
    path: PathRecovery,
    /// This Member's VAD verdict, and the other Members speaking in what plays (`None` until the
    /// first playback report arrives, so peers' speaking rings do not blink off on Join).
    speaking: bool,
    heard: Option<Vec<UserId>>,
    /// Whether the microphone was muted when Deafen went on: Undeafen goes back to that.
    muted_before_deafen: bool,
    pub(super) share: Option<LocalShare>,
    pub(super) watch: Option<Watch>,
    /// Asks of shares that ended before the answer: a refusal still says why.
    pub(super) unanswered: Vec<ShareOpId>,
}

#[derive(Debug, Clone)]
enum CallStage {
    JoinSent {
        offer_due: Instant,
        /// An `event: rtc_offer` that arrived on SSE before `POST /voice` returned `200`.
        early_offer: Option<RtcOffer>,
    },
    AwaitingOffer {
        vsid: VoiceSessionId,
        offer_due: Instant,
    },
    /// The roster, not the offer, says when the server has the session Active.
    Offered { vsid: VoiceSessionId },
}

impl VoiceCall {
    fn vsid(&self) -> Option<VoiceSessionId> {
        match self.stage {
            CallStage::JoinSent { .. } => None,
            CallStage::AwaitingOffer { vsid, .. } | CallStage::Offered { vsid } => Some(vsid),
        }
    }

    /// The controls show Joining until the ACK names the Voice session.
    fn phase(&self) -> VoicePhase {
        match self.vsid() {
            None => VoicePhase::Joining,
            Some(vsid) => VoicePhase::InVoice {
                vsid,
                reconnecting: self.path.reconnecting(),
            },
        }
    }

    pub(super) fn next_deadline(&self) -> Option<Instant> {
        let stage = match &self.stage {
            CallStage::JoinSent { offer_due, .. } | CallStage::AwaitingOffer { offer_due, .. } => {
                Some(*offer_due)
            }
            CallStage::Offered { .. } => None,
        };
        let reports = self.share.as_ref().and_then(|s| s.reports.deadline());
        stage
            .into_iter()
            .chain(self.devices_due)
            .chain(self.path.deadline())
            .chain(reports)
            .min()
    }

    /// The call's speaking rings: this Member by its own VAD, the others by what plays (falling
    /// back to the roster until the first playback report arrives so peers do not blink off).
    fn show_speaking(
        &self,
        me: Option<&UserId>,
        members: &BTreeMap<UserId, Member>,
        shown: &mut BTreeSet<UserId>,
    ) {
        let next: BTreeSet<UserId> = match &self.heard {
            Some(heard) => heard
                .iter()
                .chain(me.filter(|_| self.speaking))
                .cloned()
                .collect(),
            None => members
                .values()
                .filter(|m| {
                    Some(&m.id) != me
                        && m.voice
                            .is_some_and(|v| v.speaking && !v.muted && !v.joining)
                })
                .map(|m| &m.id)
                .chain(me.filter(|_| self.speaking))
                .cloned()
                .collect(),
        };
        if *shown != next {
            *shown = next;
        }
    }
}

impl Session {
    /// A Join, mute or deafen refused before it reached the Lobby is one Issue here. A media
    /// fault is Voice ended, with its own words.
    fn raise_refusal(&mut self, result: Result<(), VoiceError>) {
        if let Err(e) = &result {
            let (kind, message) = match e {
                VoiceError::Media(media) => copy::media_failure(media),
                e => (IssueKind::VoiceRefused, e.to_string()),
            };
            self.raise(kind, message);
        }
    }

    pub(super) fn on_voice_event(&mut self, call: VoiceCallId, ev: VoiceEvent, now: Instant) {
        let Some(current) = self.call.as_mut().filter(|c| c.id == call) else {
            debug!(event = ?ev, "event from an ended voice session");
            return;
        };
        let vsid = current.vsid();
        match ev {
            VoiceEvent::DevicesReady => {
                current.devices_due = None;
            }
            VoiceEvent::DeviceFellBack { kind, wanted } => {
                warn!(?kind, %wanted, "the chosen audio device is gone; using the default");
                let (kind, message) = copy::device_fell_back(kind, &wanted);
                self.raise(kind, message);
            }
            VoiceEvent::Answer {
                vsid: answered,
                rev,
                sdp,
            } if Some(answered) == vsid => {
                let answer = ConnCommand::RtcAnswer(RtcAnswer {
                    voice_session_id: answered,
                    rev: lobby_protocol::OfferRev::new(rev),
                    sdp,
                });
                if let Err(e) = self.command(answer, Command::RtcAnswer { call }, now) {
                    warn!(error = %e, "could not send the voice answer");
                }
            }
            VoiceEvent::Answer { .. } => debug!("answer for an older voice session"),
            VoiceEvent::Speaking(speaking) => current.speaking = speaking,
            VoiceEvent::Speakers(heard) => current.heard = Some(heard),
            VoiceEvent::TalkingMuted => {
                // The Member may have unmuted in the frames the event was in flight, and a
                // deafened Member chose to be unreachable.
                let voice = &mut self.state.voice;
                if voice.muted && !voice.deafened {
                    voice.mute_nudges += 1;
                }
            }
            VoiceEvent::MicSilent => {
                if !self.state.voice.muted {
                    self.raise(IssueKind::MicSilent, copy::MIC_SILENT);
                }
            }
            VoiceEvent::Path(state) => self.path_step(
                |path| match state {
                    PathState::Down => path.path_down(now),
                    PathState::Up => path.path_up(),
                },
                now,
            ),
            VoiceEvent::NetworkChanged(change) => {
                info!(?change, "the network changed");
                self.path_step(|path| path.network_changed(change, now), now);
            }
            VoiceEvent::Stats(stats) => {
                if let Some(share) = current.share.as_mut() {
                    share.strain.on_stats(now, &stats);
                }
                if let Some(watch) = current.watch.as_mut() {
                    watch.strain.on_stats(now, &stats);
                }
                self.state.voice.stats = Some(stats);
            }
            VoiceEvent::Failed(e) => {
                warn!(error = %e, "voice media failed");
                self.leave_with(Ended::media(&e), now);
            }
            VoiceEvent::ShareFailed { share, error } => {
                // A capture of an earlier share that ends late never stops the current one.
                if self.is_current_share(call, share) {
                    warn!(%error, "screen share ended");
                    self.send_share_stop(now);
                    self.end_share(Some(error.to_string()));
                }
            }
            VoiceEvent::ShareSource { share, size } => {
                let local = current.share.as_mut().filter(|s| s.id == share);
                if let Some(size) = local.and_then(|s| s.reports.heard(size, now)) {
                    self.send_share_source(size);
                }
            }
            VoiceEvent::WatchShows { watch, sharer } => {
                if let Some(w) = self.watch_mut().filter(|w| w.id == watch) {
                    info!(%sharer, "the Watch shows a share");
                    w.shows(sharer);
                    self.settle_watch();
                }
            }
            VoiceEvent::WatchFailed { watch, error } => {
                if self.watch_mut().is_some_and(|w| w.id == watch) {
                    warn!(%error, "the Watch's media failed");
                    self.unwatch(now);
                    self.raise(IssueKind::ShareFailed, copy::WATCH_FAILED);
                }
            }
            VoiceEvent::WatchLoad { watch, load } => {
                if let Some(w) = self.watch_mut().filter(|w| w.id == watch) {
                    w.strain.on_watch_load(now, &load);
                }
                #[cfg(feature = "test-support")]
                self.watch_loads.push((now, load));
            }
            VoiceEvent::ShareLoad { share, load } => {
                let local = self
                    .call
                    .as_mut()
                    .and_then(|c| c.share.as_mut())
                    .filter(|s| s.id == share);
                if let Some(local) = local {
                    local.strain.on_share_load(now, &load);
                    if local.strain.take_exclusive_fullscreen() {
                        self.raise(IssueKind::ShareFailed, copy::SHARE_EXCLUSIVE_FULLSCREEN);
                    }
                }
            }
            VoiceEvent::Ink(relay) => self.on_ink(&relay, now),
        }
    }

    /// The one writer of what the snapshot shows of the call. Each of the Session's ways in runs
    /// it last, so code in the middle of a round reads the call, not these fields.
    pub(super) fn show_call(&mut self) {
        let watch = self.watch_ui();
        let call = self.call.as_ref();
        let LobbyState {
            me,
            members,
            voice,
            share,
            ..
        } = &mut self.state;
        voice.phase = call.map(VoiceCall::phase).unwrap_or_default();
        match call {
            Some(call) => call.show_speaking(me.as_ref(), members, &mut voice.speaking),
            None => voice.speaking.clear(),
        }
        let local = call.and_then(|c| c.share.as_ref());
        if share.sharing.as_ref() != local.map(|s| &s.source) {
            share.sharing = local.map(|s| s.source.clone());
        }
        share.sharing_audio = local.is_some_and(|s| s.audio);
        share.strain = local.and_then(|s| s.strain.warning());
        share.watch = watch;
    }

    /// Every change to the call's path recovery goes through here.
    pub(super) fn path_step(
        &mut self,
        step: impl FnOnce(&mut PathRecovery) -> Option<Step>,
        now: Instant,
    ) {
        let Some(call) = self.call.as_mut() else {
            return;
        };
        match step(&mut call.path) {
            None => {}
            Some(Step::Attempt(attempt)) => self.restart_path(attempt, now),
            Some(Step::Recovered) => info!("voice media path back"),
            Some(Step::GiveUp) => {
                warn!("voice media path not recovered");
                let lost = copy::voice_ended(VoiceEndReason::ConnectionLost);
                self.leave_with(Ended::voice(lost), now);
            }
        }
    }

    pub(super) fn tick_call(&mut self, now: Instant) {
        let devices_due = self.call.as_ref().and_then(|c| c.devices_due);
        if devices_due.is_some_and(|t| t <= now) {
            warn!("the audio devices did not start within 3 s");
            self.leave_with(Ended::media(&MediaError::DeviceTimeout), now);
        }
        match self.call.as_ref().map(|c| &c.stage) {
            Some(
                CallStage::JoinSent { offer_due, .. } | CallStage::AwaitingOffer { offer_due, .. },
            ) if *offer_due <= now => {
                warn!("no voice offer within 10 s");
                self.leave_with(Ended::voice(copy::VOICE_TIMED_OUT), now);
            }
            _ => {}
        }
        let held = self
            .call
            .as_mut()
            .and_then(|c| c.share.as_mut())
            .and_then(|s| s.reports.due(now));
        if let Some(size) = held {
            self.send_share_source(size);
        }
        self.path_step(|path| path.tick(now), now);
    }

    /// The SFU answers with an offer that restarts ICE; the transport moves to a new socket
    /// first if the route to the SFU changed.
    fn restart_path(&mut self, attempt: u32, now: Instant) {
        let Some(vsid) = self.call.as_ref().and_then(VoiceCall::vsid) else {
            return;
        };
        info!(attempt, "restarting the voice media path");
        let restart = ConnCommand::RtcRestart(RtcRestart {
            voice_session_id: vsid,
        });
        if let Err(e) = self.command(restart, Command::RtcRestart, now) {
            warn!(error = %e, "could not send POST /voice/restart");
        }
    }

    pub(super) fn is_current(&self, call: VoiceCallId) -> bool {
        self.call.as_ref().is_some_and(|c| c.id == call)
    }

    pub fn voice_call(&self) -> Option<VoiceCallId> {
        self.call.as_ref().map(|c| c.id)
    }

    pub(super) fn voice_active(&self) -> bool {
        self.call.as_ref().and_then(VoiceCall::vsid).is_some()
            && self.state.me_voice().is_some_and(|v| !v.joining)
    }

    /// Joins Voice: the media threads start, the devices open on their own thread, and
    /// `VOICE_JOIN` goes out at once, so opening them costs the join no time and a slow device
    /// never blocks the caller. Devices that fail leave Voice again, which the others see as a
    /// short visit. The controls show Joining until the ACK. `volumes` are how loud the person
    /// saved each other Member.
    pub(super) fn join_voice(
        &mut self,
        media: MediaConfig,
        volumes: impl IntoIterator<Item = (UserId, Volume)>,
        now: Instant,
    ) {
        let joined = self.try_join_voice(media, volumes, now);
        self.raise_refusal(joined);
    }

    fn try_join_voice(
        &mut self,
        media: MediaConfig,
        volumes: impl IntoIterator<Item = (UserId, Volume)>,
        now: Instant,
    ) -> Result<(), VoiceError> {
        if self.state.phase != Phase::Connected {
            return Err(VoiceError::NotConnected);
        }
        if self.call.is_some() {
            return Err(VoiceError::AlreadyInVoice);
        }
        let me = self.state.me.clone().ok_or(VoiceError::NotConnected)?;
        self.voice_calls += 1;
        let id = VoiceCallId(self.voice_calls);
        let path = PathRecovery::new(media.restart);
        self.io
            .start_voice(id, me, media, volumes.into_iter().collect())
            .map_err(|e| {
                warn!(error = %e, "voice media did not start");
                VoiceError::Media(e)
            })?;
        if let Some(v) = self.io.voice() {
            v.set_share_volume(self.share_volume);
        }
        let call = VoiceCall {
            id,
            stage: CallStage::JoinSent {
                offer_due: now + OFFER_TIMEOUT,
                early_offer: None,
            },
            devices_due: Some(now + DEVICE_START_TIMEOUT),
            path,
            speaking: false,
            heard: None,
            muted_before_deafen: false,
            share: None,
            watch: None,
            unanswered: Vec::new(),
        };
        self.call = Some(call);
        self.state.voice.leaving = false;
        let join = ConnCommand::VoiceJoin(self.voice_flags());
        if let Err(e) = self.command(join, Command::VoiceJoin { call: id }, now) {
            warn!(error = %e, "could not send POST /voice");
            self.end_call(None);
            return Err(e.into());
        }
        info!("joining voice while the audio devices open");
        Ok(())
    }

    /// Leaves Voice at once: the media stops without waiting for the ACK.
    pub(super) fn leave_voice(&mut self, now: Instant) {
        if self.call.is_none() {
            return;
        }
        info!("leaving voice");
        self.send_leave(now);
        self.end_call(None);
        self.state.voice.leaving = true;
    }

    /// What the controls show and the server is asked to hold.
    fn voice_flags(&self) -> VoiceFlags {
        VoiceFlags {
            muted: self.state.voice.muted,
            deafened: self.state.voice.deafened,
        }
    }

    /// The microphone and the speakers follow `flags` at once, before the server confirms.
    pub(super) fn apply_flags(&mut self, flags: VoiceFlags) {
        let shown = self.voice_flags();
        if let Some(v) = self.io.voice() {
            if flags.muted != shown.muted {
                v.set_muted(flags.muted);
            }
            if flags.deafened != shown.deafened {
                v.set_deafened(flags.deafened);
            }
        }
        self.state.voice.muted = flags.muted;
        self.state.voice.deafened = flags.deafened;
    }

    /// Unmuting while Deafened is an Undeafen too (the server couples them).
    pub(super) fn toggle_mute(&mut self, now: Instant) {
        let flags = VoiceFlags {
            muted: !self.state.voice.muted,
            deafened: false,
        };
        let set = self.send_flags(flags, now);
        self.raise_refusal(set);
    }

    /// Deafen mutes with it; Undeafen goes back to the mute the Member had before.
    pub(super) fn toggle_deafen(&mut self, now: Instant) {
        let set = self.try_set_deafened(!self.state.voice.deafened, now);
        self.raise_refusal(set);
    }

    fn try_set_deafened(&mut self, deafened: bool, now: Instant) -> Result<(), VoiceError> {
        let flags = if deafened {
            if let Some(call) = self.call.as_mut() {
                call.muted_before_deafen = self.state.voice.muted;
            }
            VoiceFlags {
                muted: true,
                deafened: true,
            }
        } else {
            VoiceFlags {
                muted: self.call.as_ref().is_some_and(|c| c.muted_before_deafen),
                deafened: false,
            }
        };
        self.send_flags(flags, now)
    }

    fn send_flags(&mut self, flags: VoiceFlags, now: Instant) -> Result<(), VoiceError> {
        let call = self.voice_call().ok_or(VoiceError::NotInVoice)?;
        if !self.voice_active() {
            return Err(VoiceError::NotActive);
        }
        let previous = self.voice_flags();
        self.command(
            ConnCommand::VoiceStateSet(flags),
            Command::VoiceStateSet { call, previous },
            now,
        )?;
        self.apply_flags(flags);
        // The sound is the click's answer, like the audio and the buttons: it does not wait for
        // the Lobby. Deafen and Undeafen change the mute too, but are one sound.
        let sound = if flags.deafened != previous.deafened {
            if flags.deafened {
                Sound::Deafen
            } else {
                Sound::Undeafen
            }
        } else if flags.muted {
            Sound::Mute
        } else {
            Sound::Unmute
        };
        self.queued.push(UiEffect::Sound(sound));
        Ok(())
    }

    /// How loud `user` plays in the running call. The next call takes the volumes it joins with.
    pub(super) fn set_member_volume(&mut self, user: UserId, volume: Volume) {
        if let Some(v) = self.io.voice() {
            v.set_volume(user, volume);
        }
    }

    pub(super) fn set_share_volume(&mut self, volume: Volume) {
        self.share_volume = volume;
        if let Some(v) = self.io.voice() {
            v.set_share_volume(volume);
        }
    }

    pub(super) fn choose_device(&mut self, kind: DeviceKind, choice: DeviceChoice) {
        if let Some(v) = self.io.voice() {
            v.choose_device(kind, choice);
        }
    }

    fn send_leave(&mut self, now: Instant) {
        let _ = self.command(ConnCommand::VoiceLeave, Command::VoiceLeave, now);
    }

    pub(super) fn leave_with(&mut self, why: Ended, now: Instant) {
        if self.call.is_none() {
            return;
        }
        self.send_leave(now);
        self.end_call(Some(why));
        self.state.voice.leaving = true;
    }

    pub(super) fn end_call(&mut self, why: Option<Ended>) {
        let Some(call) = self.call.take() else {
            return;
        };
        self.io.stop_voice();
        self.watch_feed = None;
        self.end_ink();
        self.state.voice = VoiceUi {
            join_after: self.state.voice.join_after,
            ..VoiceUi::default()
        };
        // The own-share feed closes after Voice is told to stop.
        drop(call);
        if let Some(Ended { kind, message }) = why {
            self.raise(kind, message);
        }
    }

    /// Every `voice_ended` the Lobby sent, the ones for a call already left included.
    #[cfg(feature = "test-support")]
    pub fn voice_ended_seen(&self) -> &[VoiceEnded] {
        &self.voice_ended_seen
    }

    /// Whether this Session's Voice media is running.
    #[cfg(feature = "test-support")]
    pub fn voice_media_running(&self) -> bool {
        self.io.voice().is_some()
    }

    #[cfg(feature = "test-support")]
    pub fn voice_media_addr(&self) -> Option<std::net::SocketAddr> {
        self.io.voice()?.local_addr()
    }

    #[cfg(feature = "test-support")]
    pub fn share_video_sent(&self) -> Option<(u64, u64)> {
        Some(self.io.voice()?.share_video_sent())
    }

    /// Bytes of every datagram the transport sent by UDP, all of Voice and Screen Share.
    #[cfg(feature = "test-support")]
    pub fn udp_bytes_sent(&self) -> Option<u64> {
        Some(self.io.voice()?.udp_bytes_sent())
    }

    #[cfg(feature = "test-support")]
    pub fn watch_loads(&self) -> &[(Instant, crate::media::WatchLoad)] {
        &self.watch_loads
    }

    /// The H.264 profile and level of the watched share, from the SPS the decoder was given.
    #[cfg(feature = "test-support")]
    pub fn watched_profile_level(&self) -> Option<u32> {
        self.io.voice()?.watched_profile_level()
    }

    /// What a roster change means for this call: a watched share that ended (stopped, its Sharer
    /// left Voice or the Lobby) stops its decoder, since the server already forgot the watch; and
    /// the media path's recovery starts once the session is Active.
    pub(super) fn follow_roster(&mut self, ev: &LiveEvent, was_active: bool, now: Instant) {
        if matches!(
            ev,
            LiveEvent::MemberUpsert(_)
                | LiveEvent::MemberRemoved(_)
                | LiveEvent::ReadyReset { .. }
                | LiveEvent::ReadyDelta { .. }
        ) {
            if self.state.voice.leaving && self.state.me_voice().is_none() {
                self.state.voice.leaving = false;
            }
            self.settle_watch();
        }
        if !was_active && self.voice_active() {
            self.path_step(|path| path.activate(now), now);
        }
    }

    pub(super) fn voice_acked(&mut self, command: Command, ok: CommandOk, now: Instant) {
        match command {
            Command::VoiceJoin { call } if self.is_current(call) => {
                let CommandOk::VoiceJoined(joined) = ok else {
                    return;
                };
                let vsid = joined.voice_session_id;
                let early = if let Some(call) = self.call.as_mut()
                    && let CallStage::JoinSent {
                        offer_due,
                        early_offer,
                    } = &mut call.stage
                {
                    let due = *offer_due;
                    let buffered = early_offer.take();
                    info!(vsid = vsid.get(), "voice session started");
                    call.stage = CallStage::AwaitingOffer {
                        vsid,
                        offer_due: due,
                    };
                    self.queued.push(UiEffect::Sound(Sound::Join));
                    buffered
                } else {
                    None
                };
                self.apply_flags(VoiceFlags {
                    muted: joined.muted,
                    deafened: joined.deafened,
                });
                if let Some(offer) = early {
                    self.on_offer(&offer, now);
                }
            }
            Command::VoiceStateSet { call, .. } if self.is_current(call) => {
                if let CommandOk::VoiceFlags(flags) = ok {
                    self.apply_flags(flags);
                }
            }
            Command::VoiceLeave => {
                if self.state.me_voice().is_none() {
                    self.state.voice.leaving = false;
                }
                self.queued.push(UiEffect::Sound(Sound::Leave));
            }
            Command::Watch { call, watch } => self.watch_taken(call, watch),
            command => debug!(?command, "outcome for an ended voice session"),
        }
    }

    /// A refused Voice command; `retry_at` when the refusal names when to try again.
    pub(super) fn voice_refused(
        &mut self,
        command: Command,
        e: &ApiError,
        retry_at: Option<Instant>,
        now: Instant,
    ) {
        let code = match e.kind {
            ApiKind::Server(code) => code,
            _ => ErrorCode::Unknown,
        };
        match command {
            Command::VoiceJoin { call } if self.is_current(call) => {
                // Unknown outcome on timeout: if our own `member_upsert` already shows us in
                // Voice, take truth from SSE rather than tearing down a joined call.
                if e.kind == ApiKind::Timeout && self.state.me_voice().is_some() {
                    warn!("POST /voice timed out, but SSE roster shows us in Voice; keeping call");
                    let early = self.call.as_mut().and_then(|c| {
                        if let CallStage::JoinSent {
                            offer_due,
                            early_offer,
                        } = &mut c.stage
                            && let Some(offer) = early_offer.take()
                        {
                            let vsid = offer.voice_session_id;
                            c.stage = CallStage::AwaitingOffer {
                                vsid,
                                offer_due: *offer_due,
                            };
                            return Some(offer);
                        }
                        None
                    });
                    if let Some(offer) = early {
                        self.on_offer(&offer, now);
                    }
                    return;
                }
                warn!(?code, error = %e, "voice join refused");
                if code == ErrorCode::VoiceJoinCooldown && retry_at.is_some() {
                    self.state.voice.join_after = retry_at;
                }
                self.end_call(Some(Ended::voice(copy::voice_join_error(code, &e.message))));
            }
            Command::RtcAnswer { call } if self.is_current(call) => {
                warn!(?code, error = %e, "voice answer refused");
                self.leave_with(Ended::voice(copy::server_error(code, &e.message)), now);
            }
            Command::VoiceStateSet { call, previous } if self.is_current(call) => {
                warn!(?code, error = %e, "voice state refused");
                self.apply_flags(previous);
                if retry_at.is_some() {
                    self.state.voice.unmute_after = retry_at;
                }
                self.raise(
                    IssueKind::VoiceRefused,
                    copy::voice_state_error(code, &e.message),
                );
            }
            Command::ShareStart { call, share } if self.is_current_share(call, share) => {
                warn!(?code, error = %e, "screen share refused");
                self.end_share(Some(copy::share_error(code, &e.message)));
            }
            Command::Watch { call, watch } => {
                if self.is_current(call)
                    && (self.watch_mut().is_some_and(|w| w.refused(watch))
                        || self.forget_ask(watch))
                {
                    warn!(?code, error = %e, "watch refused");
                    self.raise(IssueKind::ShareFailed, copy::watch_error(code, &e.message));
                    self.settle_watch();
                }
            }
            Command::RtcRestart => warn!(?code, error = %e, "voice restart refused"),
            Command::VoiceLeave | Command::ShareStop | Command::Unwatch => {}
            command => debug!(?command, ?code, "error for an ended voice session"),
        }
    }

    pub(super) fn on_offer(&mut self, offer: &RtcOffer, now: Instant) {
        let vsid = offer.voice_session_id;
        if let Some(call) = self.call.as_mut()
            && let CallStage::JoinSent { early_offer, .. } = &mut call.stage
        {
            debug!(
                vsid = vsid.get(),
                rev = offer.rev.get(),
                "buffering early rtc_offer"
            );
            *early_offer = Some(offer.clone());
            return;
        }
        let Some(call) = self.call.as_mut().filter(|c| c.vsid() == Some(vsid)) else {
            debug!(vsid = vsid.get(), "offer for another voice session");
            return;
        };
        call.stage = CallStage::Offered { vsid };
        debug!(rev = offer.rev.get(), "offer");
        let handed = self.io.voice().ok_or_else(not_running).and_then(|v| {
            v.offer(
                vsid,
                offer.rev.get(),
                offer.sdp.clone(),
                offer.tracks.clone(),
            )
        });
        if let Err(e) = handed {
            self.leave_with(Ended::media(&e), now);
        }
    }

    pub(super) fn on_voice_ended(&mut self, ended: &VoiceEnded) {
        if self
            .call
            .as_ref()
            .is_some_and(|c| c.vsid() == Some(ended.voice_session_id))
        {
            info!(reason = ?ended.reason, "voice ended by the server");
            self.end_call(Some(Ended::voice(copy::voice_ended(ended.reason))));
            self.queued.push(UiEffect::Sound(Sound::Leave));
        }
    }

    /// The sound for a Member joining or leaving the Voice session this client is in, read before
    /// the state takes the event in. A Member who is still joining is not in it yet.
    pub(super) fn roster_sound(&self, ev: &LiveEvent) -> Option<UiEffect> {
        if !self.voice_active() {
            return None;
        }
        let (user, now_in) = match ev {
            LiveEvent::MemberUpsert(member) => {
                (&member.id, member.voice.is_some_and(|v| !v.joining))
            }
            LiveEvent::MemberRemoved(removed) => (&removed.user_id, false),
            _ => return None,
        };
        if self.state.me.as_ref() == Some(user) {
            return None;
        }
        let was_in = self
            .state
            .members
            .get(user)
            .and_then(|m| m.voice)
            .is_some_and(|v| !v.joining);
        match (was_in, now_in) {
            (false, true) => Some(UiEffect::Sound(Sound::Join)),
            (true, false) => Some(UiEffect::Sound(Sound::Leave)),
            _ => None,
        }
    }
}
