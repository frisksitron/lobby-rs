//! The Voice state machine: pure, inside the `Lobby` mutex. `step` takes an input and `now` and
//! returns effects, which `Lobby` executes in the same critical section, so a state change and the
//! events describing it are never apart.
//!
//! Sessions go NotInVoice → Joining → Active → NotInVoice, with generations (`VoiceSessionId`), a
//! 12 s join watchdog, a participant cap and mute. An Active session may share its screen (Pending
//! until its video reaches the SFU, then Streaming and public; a share Pending for 30 s ends the
//! session) and watch one share. The join and unmute cooldowns are per Member and outlive a
//! session and a reconnect.

pub(crate) mod http;

use std::{collections::HashMap, time::Duration};

use lobby_protocol::{
    DrawingEpoch, Quality, RtcOffer, ScreenShare, Sdp, ShareId, ShareStart, SourceSize, UserId,
    VoiceEndReason, VoiceEnded, VoiceSessionId, VoiceState, WatchDropped,
};
use tokio::time::Instant;

use crate::{
    config::VoiceConfig,
    limits::Cooldown,
    sfu::{SfuCmd, SfuEvent, SfuEventKind, SfuOp},
    tiers::ConnId,
};

/// A session still Joining this long after joining Voice is ended.
pub const JOIN_WATCHDOG: Duration = Duration::from_secs(12);
/// A Screen Share still Pending this long after starting, with no video at the SFU, ends the
/// session the way a Joining one does. It holds one of the few sharer slots unseen.
pub const SHARE_WATCHDOG: Duration = Duration::from_secs(30);
/// The 5th real unmute or undeafen within 5 s is refused and starts a 10 s cooldown. Muting is
/// never limited.
pub const UNMUTE_LIMIT: usize = 5;
pub const UNMUTE_WINDOW: Duration = Duration::from_secs(5);
pub const UNMUTE_COOLDOWN: Duration = Duration::from_secs(10);
/// The 6th Voice join within 15 s is refused and starts a 15 s cooldown. Every attempt counts,
/// a refused one included.
pub const JOIN_LIMIT: usize = 6;
pub const JOIN_WINDOW: Duration = Duration::from_secs(15);
pub const JOIN_COOLDOWN: Duration = Duration::from_secs(15);

const CONNECTION_FAILED: &str = "The connection failed. Try joining again.";

/// A refused command, or a session ending in an error. `Display` is the copy the client shows;
/// `refusal` maps it to the REST error envelope once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum VoiceRefusal {
    #[error("Joined too often. Try again shortly.")]
    JoinCooldown(Instant),
    #[error("Can't join right now. Try again in a moment.")]
    AlreadyInVoice,
    #[error("No room left. Try again when someone leaves.")]
    VoiceFull,
    #[error("Not connected yet. Try again in a moment.")]
    NotConnected,
    #[error("Too many unmutes. Try again shortly.")]
    UnmuteCooldown(Instant),
    #[error("{}", CONNECTION_FAILED)]
    StaleAnswer,
    #[error("ICE restart requires the active voice session")]
    RestartInvalid,
    #[error("Join Voice to share or watch a screen.")]
    NotInVoice,
    #[error("Too many at once. Try again when one ends.")]
    ShareLimit,
    #[error("No longer available. It may have ended.")]
    ShareNotAvailable,
    #[error("You can't watch your own.")]
    WatchSelf,
}

impl VoiceRefusal {
    /// When a cooldown ends and the refused command may be tried again.
    pub(crate) fn retry_at(self) -> Option<Instant> {
        match self {
            Self::JoinCooldown(at) | Self::UnmuteCooldown(at) => Some(at),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShareStage {
    /// No video has reached the SFU yet. The session is ended at `deadline`.
    Pending {
        deadline: Instant,
    },
    Streaming,
}

/// A session's Screen Share. Pending until the SFU reports its first video frame, then
/// Streaming: only a Streaming share shows in snapshots and can be watched. Every start gets a
/// fresh `id`, a restart after a stop included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Share {
    id: ShareId,
    audio: bool,
    source: Option<SourceSize>,
    stage: ShareStage,
    /// "Let viewers draw". `epoch` moves with every change of it and of `source`, so ink drawn
    /// against an older state is stale; it is kept while drawing is off.
    drawing: bool,
    epoch: DrawingEpoch,
    quality: Quality,
}

impl Share {
    fn streaming(&self) -> bool {
        self.stage == ShareStage::Streaming
    }

    fn advance_epoch(&mut self) {
        self.epoch = DrawingEpoch(self.epoch.0.wrapping_add(1));
    }

    fn drawing_active(&self) -> Option<(ShareId, DrawingEpoch)> {
        (self.streaming() && self.drawing).then_some((self.id, self.epoch))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Joining { deadline: Instant },
    Active,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Session {
    id: VoiceSessionId,
    conn: ConnId,
    phase: Phase,
    muted: bool,
    deafened: bool,
    speaking: bool,
    offer_rev: u32,
    share: Option<Share>,
    watching: Option<UserId>,
}

impl Session {
    /// When the watchdog ends this session, if it is Joining or its share is Pending.
    fn watchdog(&self) -> Option<Instant> {
        match (self.phase, self.share.map(|share| share.stage)) {
            (Phase::Joining { deadline }, _) => Some(deadline),
            (Phase::Active, Some(ShareStage::Pending { deadline })) => Some(deadline),
            (Phase::Active, _) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum VoiceCommand {
    Join {
        muted: bool,
        deafened: bool,
    },
    Leave,
    SetState {
        muted: bool,
        deafened: bool,
    },
    Answer {
        vsid: VoiceSessionId,
        rev: u32,
        sdp: Sdp,
    },
    /// ICE restart: the client lost its media path while its SSE stream lives.
    Restart {
        vsid: VoiceSessionId,
    },
    ShareStart(ShareStart),
    /// `PATCH /connections/{connId}/screen-share`: updates any subset of audio, source size,
    /// and viewer drawing in one atomic state transition.
    ShareUpdate {
        audio: Option<bool>,
        source: Option<SourceSize>,
        drawing: Option<bool>,
    },
    ShareStop,
    Watch {
        sharer: UserId,
    },
    Unwatch,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum VoiceInput {
    /// The connection is gone, replaced, kicked or the server is stopping. Ends the session only if
    /// it belongs to `conn`.
    ConnGone {
        user: UserId,
        conn: ConnId,
        reason: VoiceEndReason,
    },
    Sfu(SfuEvent),
    SfuRefused {
        user: UserId,
        vsid: VoiceSessionId,
    },
    Tick,
}

/// Typed synchronous outcome of a [`VoiceCommand`] returned by REST handlers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VoiceOutcome {
    Empty,
    Joined {
        voice_session_id: VoiceSessionId,
        muted: bool,
        deafened: bool,
    },
    Flags {
        muted: bool,
        deafened: bool,
    },
}

/// Server-to-connection SSE event emitted by [`VoiceMachine`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum VoiceNotice {
    RtcOffer(RtcOffer),
    VoiceEnded(VoiceEnded),
    WatchDropped(WatchDropped),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum VoiceEffect {
    Sfu(SfuCmd),
    MemberChanged(UserId),
    Speaking {
        user: UserId,
        speaking: bool,
    },
    ToConn {
        user: UserId,
        conn: ConnId,
        notice: VoiceNotice,
    },
}

#[derive(Debug)]
pub(crate) struct VoiceMachine {
    sessions: HashMap<UserId, Session>,
    next_id: u64,
    next_share_id: u64,
    caps: VoiceConfig,
    /// Per Member, kept across sessions and reconnects, so leaving cannot reset it.
    unmute_cooldowns: HashMap<UserId, Cooldown>,
    join_cooldowns: HashMap<UserId, Cooldown>,
}

/// `deafened ⇒ muted`; a request to unmute while Deafened also undeafens.
pub(crate) fn normalize(currently_deafened: bool, muted: bool, deafened: bool) -> (bool, bool) {
    if !muted && currently_deafened {
        return (false, false);
    }
    if deafened {
        (true, true)
    } else {
        (muted, false)
    }
}

impl VoiceMachine {
    pub fn new(caps: VoiceConfig) -> Self {
        Self {
            sessions: HashMap::new(),
            next_id: 0,
            next_share_id: 0,
            caps,
            unmute_cooldowns: HashMap::new(),
            join_cooldowns: HashMap::new(),
        }
    }

    pub fn view(&self, user: &UserId) -> Option<VoiceState> {
        self.sessions.get(user).map(|s| VoiceState {
            joining: matches!(s.phase, Phase::Joining { .. }),
            muted: s.muted,
            deafened: s.deafened,
            speaking: s.speaking,
            screen_share: s.share.filter(Share::streaming).map(|sh| ScreenShare {
                share_id: sh.id,
                audio: sh.audio,
                source: sh.source,
                drawing: sh.drawing.then_some(sh.epoch),
                quality: sh.quality,
            }),
        })
    }

    #[cfg(test)]
    pub fn watching(&self, user: &UserId) -> Option<&UserId> {
        self.sessions.get(user)?.watching.as_ref()
    }

    fn sharers(&self) -> usize {
        self.sessions.values().filter(|s| s.share.is_some()).count()
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        self.sessions.values().filter_map(Session::watchdog).min()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn participants(&self) -> usize {
        self.sessions.len()
    }

    pub fn sessions(&self) -> Vec<(UserId, ConnId)> {
        self.sessions
            .iter()
            .map(|(user, s)| (user.clone(), s.conn))
            .collect()
    }

    pub fn step(&mut self, input: VoiceInput, now: Instant) -> Vec<VoiceEffect> {
        let mut fx = Vec::new();
        match input {
            VoiceInput::ConnGone { user, conn, reason } => {
                if self.sessions.get(&user).is_some_and(|s| s.conn == conn) {
                    self.end(&user, Some(reason), &mut fx);
                }
            }
            VoiceInput::Sfu(ev) => self.sfu_event(ev, &mut fx),
            VoiceInput::SfuRefused { user, vsid } => {
                if self.sessions.get(&user).is_some_and(|s| s.id == vsid) {
                    self.end(&user, Some(VoiceEndReason::Failed), &mut fx);
                }
            }
            VoiceInput::Tick => {
                let expired: Vec<UserId> = self
                    .sessions
                    .iter()
                    .filter(|(_, s)| s.watchdog().is_some_and(|d| d <= now))
                    .map(|(user, _)| user.clone())
                    .collect();
                for user in expired {
                    self.end(&user, Some(VoiceEndReason::Timeout), &mut fx);
                }
            }
        }
        fx
    }

    fn owned(&mut self, user: &UserId, conn: ConnId) -> Option<&mut Session> {
        self.sessions.get_mut(user).filter(|s| s.conn == conn)
    }

    /// The session `conn` owns, once it is Active.
    fn active(&mut self, user: &UserId, conn: ConnId) -> Option<&mut Session> {
        self.owned(user, conn).filter(|s| s.phase == Phase::Active)
    }

    pub(crate) fn exec_command(
        &mut self,
        user: UserId,
        conn: ConnId,
        cmd: VoiceCommand,
        now: Instant,
        fx: &mut Vec<VoiceEffect>,
    ) -> Result<VoiceOutcome, VoiceRefusal> {
        match cmd {
            VoiceCommand::Join { muted, deafened } => {
                self.join_cooldowns
                    .entry(user.clone())
                    .or_insert_with(|| Cooldown::new(JOIN_LIMIT, JOIN_WINDOW, JOIN_COOLDOWN))
                    .try_acquire(now)
                    .map_err(VoiceRefusal::JoinCooldown)?;
                if let Some(existing) = self.sessions.get(&user) {
                    if existing.conn == conn {
                        return Err(VoiceRefusal::AlreadyInVoice);
                    }
                    // Moving Voice to another device of the same Member: end the old device's
                    // session first (stopping its SFU peer, Screen Share and Watch) and keep the
                    // Member's slot even if Voice is at capacity.
                    self.end(&user, Some(VoiceEndReason::Replaced), fx);
                } else if self.sessions.len() >= self.caps.max_participants as usize {
                    return Err(VoiceRefusal::VoiceFull);
                }
                self.next_id += 1;
                let id = VoiceSessionId::new(self.next_id).expect("ids start at 1");
                let (muted, deafened) = normalize(false, muted, deafened);
                self.sessions.insert(
                    user.clone(),
                    Session {
                        id,
                        conn,
                        phase: Phase::Joining {
                            deadline: now + JOIN_WATCHDOG,
                        },
                        muted,
                        deafened,
                        speaking: false,
                        offer_rev: 0,
                        share: None,
                        watching: None,
                    },
                );
                fx.push(VoiceEffect::MemberChanged(user.clone()));
                sfu(fx, &user, id, SfuOp::Join { muted });
                return Ok(VoiceOutcome::Joined {
                    voice_session_id: id,
                    muted,
                    deafened,
                });
            }
            VoiceCommand::Leave => {
                if self.owned(&user, conn).is_some() {
                    self.end(&user, None, fx);
                }
            }
            VoiceCommand::SetState { muted, deafened } => {
                let (was_muted, was_deafened) = self
                    .active(&user, conn)
                    .map(|s| (s.muted, s.deafened))
                    .ok_or(VoiceRefusal::NotConnected)?;
                let (muted, deafened) = normalize(was_deafened, muted, deafened);
                // Only real unmute and undeafen transitions count.
                if (was_muted && !muted) || (was_deafened && !deafened) {
                    self.unmute_cooldowns
                        .entry(user.clone())
                        .or_insert_with(|| {
                            Cooldown::new(UNMUTE_LIMIT, UNMUTE_WINDOW, UNMUTE_COOLDOWN)
                        })
                        .try_acquire(now)
                        .map_err(VoiceRefusal::UnmuteCooldown)?;
                }
                let s = self
                    .owned(&user, conn)
                    .expect("active session is still owned");
                let mute_changed = s.muted != muted;
                let changed = mute_changed || s.deafened != deafened;
                s.muted = muted;
                s.deafened = deafened;
                if muted {
                    s.speaking = false;
                }
                let vsid = s.id;
                if mute_changed {
                    sfu(fx, &user, vsid, SfuOp::SetMuted { muted });
                }
                if changed {
                    fx.push(VoiceEffect::MemberChanged(user.clone()));
                }
                return Ok(VoiceOutcome::Flags { muted, deafened });
            }
            VoiceCommand::Answer { vsid, rev, sdp } => {
                let valid = self
                    .owned(&user, conn)
                    .is_some_and(|s| s.id == vsid && s.offer_rev != 0 && s.offer_rev == rev);
                if !valid {
                    return Err(VoiceRefusal::StaleAnswer);
                }
                sfu(fx, &user, vsid, SfuOp::Answer { rev, sdp });
            }
            VoiceCommand::Restart { vsid } => {
                if self.active(&user, conn).is_none_or(|s| s.id != vsid) {
                    return Err(VoiceRefusal::RestartInvalid);
                }
                sfu(fx, &user, vsid, SfuOp::Restart);
            }
            VoiceCommand::ShareStart(start) => self.share_start(user, conn, start, now, fx)?,
            VoiceCommand::ShareUpdate {
                audio,
                source,
                drawing,
            } => {
                let s = self.active(&user, conn).ok_or(VoiceRefusal::NotInVoice)?;
                let vsid = s.id;
                let share = s.share.as_mut().ok_or(VoiceRefusal::ShareNotAvailable)?;
                let mut member_changed = false;
                let mut epoch_advanced = false;
                if let Some(audio) = audio
                    && share.audio != audio
                {
                    share.audio = audio;
                    if share.streaming() {
                        member_changed = true;
                    }
                    sfu(fx, &user, vsid, SfuOp::SetShareAudio { audio });
                }
                if let Some(size) = source
                    && share.source != Some(size)
                {
                    share.source = Some(size);
                    share.advance_epoch();
                    epoch_advanced = true;
                    if share.streaming() {
                        member_changed = true;
                    }
                    sfu(fx, &user, vsid, SfuOp::ShareSource { size });
                }
                if let Some(enabled) = drawing
                    && share.drawing != enabled
                {
                    share.drawing = enabled;
                    if !epoch_advanced {
                        share.advance_epoch();
                        epoch_advanced = true;
                    }
                    if share.streaming() {
                        member_changed = true;
                    }
                }
                if epoch_advanced && share.streaming() {
                    let active = share.drawing_active();
                    sfu(fx, &user, vsid, SfuOp::SetDrawing { active });
                }
                if member_changed {
                    fx.push(VoiceEffect::MemberChanged(user.clone()));
                }
            }
            VoiceCommand::ShareStop => {
                if let Some(s) = self.owned(&user, conn)
                    && let Some(share) = s.share.take()
                {
                    let vsid = s.id;
                    self.stop_watchers(&user);
                    if share.streaming() {
                        fx.push(VoiceEffect::MemberChanged(user.clone()));
                    }
                    sfu(fx, &user, vsid, SfuOp::StopShare);
                }
            }
            VoiceCommand::Watch { sharer } => self.watch(user, conn, sharer, fx)?,
            VoiceCommand::Unwatch => {
                if let Some(s) = self.owned(&user, conn)
                    && s.watching.take().is_some()
                {
                    let vsid = s.id;
                    sfu(fx, &user, vsid, SfuOp::Unwatch);
                }
            }
        }
        Ok(VoiceOutcome::Empty)
    }

    /// Pending until the SFU sees video; starting again only updates `audio`.
    fn share_start(
        &mut self,
        user: UserId,
        conn: ConnId,
        ShareStart { audio, quality }: ShareStart,
        now: Instant,
        fx: &mut Vec<VoiceEffect>,
    ) -> Result<(), VoiceRefusal> {
        let sharers = self.sharers();
        let cap = self.caps.max_sharers as usize;
        let fresh = ShareId::new(self.next_share_id + 1).expect("ids start at 1");
        let s = self.active(&user, conn).ok_or(VoiceRefusal::NotInVoice)?;
        if let Some(share) = s.share.as_mut() {
            let changed = share.audio != audio;
            let vsid = s.id;
            share.audio = audio;
            if changed {
                if share.streaming() {
                    fx.push(VoiceEffect::MemberChanged(user.clone()));
                }
                sfu(fx, &user, vsid, SfuOp::SetShareAudio { audio });
            }
            return Ok(());
        }
        if sharers >= cap {
            return Err(VoiceRefusal::ShareLimit);
        }
        s.share = Some(Share {
            id: fresh,
            audio,
            source: None,
            stage: ShareStage::Pending {
                deadline: now + SHARE_WATCHDOG,
            },
            drawing: false,
            epoch: DrawingEpoch(0),
            quality,
        });
        let vsid = s.id;
        self.next_share_id = fresh.get();
        sfu(fx, &user, vsid, SfuOp::StartShare { quality, audio });
        Ok(())
    }

    /// Only a Streaming share of someone else; replaces the one watched so far.
    fn watch(
        &mut self,
        user: UserId,
        conn: ConnId,
        sharer: UserId,
        fx: &mut Vec<VoiceEffect>,
    ) -> Result<(), VoiceRefusal> {
        let streaming = self
            .sessions
            .get(&sharer)
            .is_some_and(|s| s.share.is_some_and(|sh| sh.streaming()));
        let s = self.active(&user, conn).ok_or(VoiceRefusal::NotInVoice)?;
        if sharer == user {
            return Err(VoiceRefusal::WatchSelf);
        }
        if !streaming {
            return Err(VoiceRefusal::ShareNotAvailable);
        }
        s.watching = Some(sharer.clone());
        let vsid = s.id;
        sfu(fx, &user, vsid, SfuOp::Watch { sharer });
        Ok(())
    }

    /// The share of `sharer` is gone: nobody watches it any more. The SFU re-points the
    /// Viewers' downlinks itself (`StopShare`, `Leave`).
    fn stop_watchers(&mut self, sharer: &UserId) {
        for s in self.sessions.values_mut() {
            if s.watching.as_ref() == Some(sharer) {
                s.watching = None;
            }
        }
    }

    fn sfu_event(&mut self, ev: SfuEvent, fx: &mut Vec<VoiceEffect>) {
        let SfuEvent { user, vsid, kind } = ev;
        let Some(s) = self.sessions.get_mut(&user).filter(|s| s.id == vsid) else {
            if let SfuEventKind::Offer { .. } = kind {
                sfu(fx, &user, vsid, SfuOp::Leave);
            }
            return;
        };
        let conn = s.conn;
        match kind {
            SfuEventKind::Offer { rev, sdp, tracks } => {
                s.offer_rev = rev;
                let offer = RtcOffer {
                    voice_session_id: vsid,
                    rev: lobby_protocol::OfferRev::new(rev),
                    sdp,
                    tracks,
                };
                to_conn(fx, &user, conn, VoiceNotice::RtcOffer(offer));
            }
            SfuEventKind::AnswerApplied => {}
            SfuEventKind::NegotiationFailed { fatal } => {
                if fatal {
                    self.end(&user, Some(VoiceEndReason::Failed), fx);
                }
            }
            SfuEventKind::Connected => {
                if matches!(s.phase, Phase::Joining { .. }) {
                    s.phase = Phase::Active;
                    fx.push(VoiceEffect::MemberChanged(user));
                }
            }
            SfuEventKind::WatchDropped {
                frames,
                downlink_bps,
            } => {
                let dropped = WatchDropped {
                    frames,
                    downlink_bps,
                };
                to_conn(fx, &user, conn, VoiceNotice::WatchDropped(dropped));
            }
            SfuEventKind::Speaking(speaking) => {
                if s.phase == Phase::Active && !s.muted && s.speaking != speaking {
                    s.speaking = speaking;
                    fx.push(VoiceEffect::Speaking { user, speaking });
                }
            }
            SfuEventKind::Lost => self.end(&user, Some(VoiceEndReason::ConnectionLost), fx),
            SfuEventKind::ShareVideoStarted => {
                if let Some(share) = s.share.as_mut()
                    && !share.streaming()
                {
                    share.stage = ShareStage::Streaming;
                    let active = share.drawing_active();
                    fx.push(VoiceEffect::MemberChanged(user.clone()));
                    if active.is_some() {
                        sfu(fx, &user, vsid, SfuOp::SetDrawing { active });
                    }
                }
            }
        }
    }

    /// Ends `user`'s session: the SFU frees the peer, everyone sees the Member leave Voice, and
    /// unless `reason == None` its connection gets `event: voice_ended`.
    fn end(&mut self, user: &UserId, reason: Option<VoiceEndReason>, fx: &mut Vec<VoiceEffect>) {
        let Some(s) = self.sessions.remove(user) else {
            return;
        };
        // The SFU drops the share and the watch with the peer.
        self.stop_watchers(user);
        sfu(fx, user, s.id, SfuOp::Leave);
        fx.push(VoiceEffect::MemberChanged(user.clone()));
        if let Some(reason) = reason {
            let ended = VoiceEnded {
                voice_session_id: s.id,
                reason,
            };
            to_conn(fx, user, s.conn, VoiceNotice::VoiceEnded(ended));
        }
    }
}

fn to_conn(fx: &mut Vec<VoiceEffect>, user: &UserId, conn: ConnId, notice: VoiceNotice) {
    fx.push(VoiceEffect::ToConn {
        user: user.clone(),
        conn,
        notice,
    });
}

fn sfu(fx: &mut Vec<VoiceEffect>, user: &UserId, vsid: VoiceSessionId, op: SfuOp) {
    fx.push(VoiceEffect::Sfu(SfuCmd {
        user: user.clone(),
        vsid,
        op,
    }));
}

#[cfg(test)]
mod tests;
