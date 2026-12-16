//! The Lobby's live state: one `std::sync::Mutex`, synchronous methods that take it once, and
//! fan-out by `try_send` under it. Lock order is therefore the global broadcast order, and a state
//! change and the events describing it happen in one critical section, which keeps `ready`
//! consistent with what follows.

mod conns;
mod kick;
mod sync;

pub use self::{
    conns::{
        EPHEMERAL_MAX_AGE, EPHEMERAL_QUEUE_FRAMES, SseConn, SseEphemeralQueue, SseFrame,
        SseHeartbeat,
    },
    kick::{CloseReason, Kick},
};

use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use lobby_protocol::{
    AccessRequest, AccessRequestId, AccessRequestOutcome, AccessRequestRemoved,
    AccessRequestUpsert, BlobId, Capability, ChatCursor, Emote, EmoteName, EmoteRemoved,
    EmoteUpsert, LobbyInfo, LobbyInstanceId, LobbyUpdate, Member, MemberRemoved, MemberUpsert,
    Pong, Presence, Ready, ReadySync, SequencedEvent, SseEvent, TypingStart, UnixMs, UserId,
    Username, VoiceEndReason, VoiceSpeaking,
};
use tokio::{
    sync::{Notify, mpsc},
    time::Instant,
};
use tracing::{debug, error, info, warn};

use self::{
    conns::{ConnPool, LiveConn},
    sync::RecentEvents,
};
#[cfg(test)]
pub use crate::db::messages::SyncMode;
pub use crate::db::messages::SyncRead;
use crate::{
    config::VoiceConfig,
    db::{sessions::SessionId, users::Profile},
    limits::{SlidingWindow, TokenBucket},
    sfu::{SfuCmd, SfuEvent, SfuHandle, SfuOp},
    tiers::ConnId,
    voice::{
        VoiceCommand, VoiceEffect, VoiceInput, VoiceMachine, VoiceNotice, VoiceOutcome,
        VoiceRefusal,
    },
};

/// A Member's sends up to five back to back ("ok⏎ lol⏎") at once, then one per `events.send_every`.
pub const SEND_BURST: u32 = 5;
/// How long a revocation is remembered for registrations whose auth lookup started before it:
/// far longer than an auth lookup's DB budget.
pub const REVOCATION_MEMORY: Duration = Duration::from_secs(60);

#[derive(Clone)]
pub struct Lobby {
    inner: Arc<Mutex<LobbyState>>,
    /// A command moved the earliest voice deadline closer: the jobs task re-reads it.
    voice_wakeup: Arc<Notify>,
}

pub struct Seed {
    pub info: LobbyInfo,
    pub profiles: Vec<Profile>,
    pub access_requests: Vec<AccessRequest>,
    pub emotes: Vec<Emote>,
    pub cursor: u64,
    /// `events.send_every`.
    pub send_every: Duration,
}

/// A session (sign-out, refresh reuse) or every session of a User (sign out everywhere, removal)
/// deleted at `epoch`.
struct Revocation {
    epoch: u64,
    at: Instant,
    what: Revoked,
}

enum Revoked {
    Session(SessionId),
    User(UserId),
}

impl Revoked {
    fn covers(&self, user: &UserId, session: SessionId) -> bool {
        match self {
            Revoked::Session(s) => *s == session,
            Revoked::User(u) => u == user,
        }
    }
}

/// Typing indicator budget per Member: at most one broadcast every 2 s, reset when the Member
/// sends a Message.
const TYPING_BUDGET_WINDOW: Duration = Duration::from_secs(2);

struct MemberRow {
    profile: Profile,
    presence: Presence,
    send_throttle: TokenBucket,
    typing_budget: SlidingWindow,
}

impl MemberRow {
    fn new(profile: Profile, send_every: Duration) -> MemberRow {
        MemberRow {
            profile,
            presence: Presence::Offline,
            send_throttle: TokenBucket::new(send_every, SEND_BURST),
            typing_budget: SlidingWindow::new(1, TYPING_BUDGET_WINDOW),
        }
    }
}

struct LobbyState {
    info: LobbyInfo,
    members: BTreeMap<UserId, MemberRow>,
    conns: ConnPool,
    access_requests: BTreeMap<AccessRequestId, AccessRequest>,
    emotes: BTreeMap<String, Emote>,
    revocations: VecDeque<Revocation>,
    epoch: u64,
    recent: RecentEvents,
    voice: VoiceMachine,
    sfu: SfuHandle,
    /// Shutting down: every connection is about to close, so nobody is told that the others go
    /// offline (each client keeps its last known roster and reconciles from `ready` after the
    /// restart, instead of moving everyone into Offline as the connections close one by one).
    draining: bool,
    send_every: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RegisterError {
    #[error("not an active Member")]
    NotAMember,
    #[error("session revoked")]
    Revoked,
    #[error("chat sync snapshot fell behind recent_events; retry")]
    SyncStale,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum HeartbeatError {
    #[error("connection is not active for this session")]
    ConnectionClosed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VoiceRestError {
    ConnectionClosed,
    Refusal(VoiceRefusal),
}

/// Returned atomically by [`Lobby::register_sse`]: `ready` is written first, then `replay`
/// directly to the HTTP stream before reading the bounded live queue.
pub struct SseRegistered {
    pub ready: SseFrame,
    pub replay: Vec<SseFrame>,
    /// Drop any live `event: chat` with `cursor <= replay_through` to avoid duplicates.
    pub replay_through: u64,
}

fn sse_frame(event: &SseEvent) -> SseFrame {
    let (name, data) = event.encode();
    SseFrame {
        event: name,
        id: None,
        data,
        chat_cursor: None,
    }
}

fn sse_chat_frame(instance_id: &LobbyInstanceId, ev: SequencedEvent) -> SseFrame {
    let cursor = ev.cursor.get();
    let (name, data) = SseEvent::Chat(ev).encode();
    SseFrame {
        event: name,
        id: Some(format!("{instance_id}:{cursor}")),
        data,
        chat_cursor: Some(cursor),
    }
}

fn sse_voice_notice(notice: VoiceNotice) -> SseFrame {
    match notice {
        VoiceNotice::RtcOffer(offer) => sse_frame(&SseEvent::RtcOffer(offer)),
        VoiceNotice::VoiceEnded(ended) => sse_frame(&SseEvent::VoiceEnded(ended)),
        VoiceNotice::WatchDropped(dropped) => sse_frame(&SseEvent::WatchDropped(dropped)),
    }
}

#[cfg(any(test, feature = "test-support"))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Counts {
    pub members: usize,
    pub connections: usize,
    pub online: usize,
    pub in_voice: usize,
}

impl Lobby {
    pub fn new(seed: Seed, sfu: SfuHandle, caps: VoiceConfig) -> Lobby {
        let members = seed
            .profiles
            .into_iter()
            .map(|profile| (profile.id.clone(), MemberRow::new(profile, seed.send_every)))
            .collect();
        let access_requests = seed
            .access_requests
            .into_iter()
            .map(|r| (r.id.clone(), r))
            .collect();
        let emotes = seed
            .emotes
            .into_iter()
            .map(|e| (e.name.as_str().to_lowercase(), e))
            .collect();
        Lobby {
            inner: Arc::new(Mutex::new(LobbyState {
                info: seed.info,
                members,
                conns: ConnPool::default(),
                access_requests,
                emotes,
                revocations: VecDeque::new(),
                epoch: 0,
                recent: RecentEvents::new(seed.cursor),
                voice: VoiceMachine::new(caps),
                sfu,
                draining: false,
                send_every: seed.send_every,
            })),
            voice_wakeup: Arc::new(Notify::new()),
        }
    }

    /// A panic under the lock is a bug: the poison takes the process down.
    fn lock(&self) -> MutexGuard<'_, LobbyState> {
        self.inner.lock().expect("lobby state poisoned")
    }

    pub fn info(&self) -> LobbyInfo {
        self.lock().info.clone()
    }

    pub fn has_capability(&self, cap: Capability) -> bool {
        self.lock()
            .info
            .capabilities
            .iter()
            .any(|c| c == cap.as_str())
    }

    /// Snapshot of the Lobby instance id and every active Member's id, username and live presence
    /// for push dispatch, read in one lock acquisition.
    pub fn push_context(&self) -> (LobbyInstanceId, Vec<(UserId, Username, Presence)>) {
        let state = self.lock();
        let recipients = state
            .members
            .values()
            .map(|m| (m.profile.id.clone(), m.profile.username.clone(), m.presence))
            .collect();
        (state.info.instance_id.clone(), recipients)
    }

    pub fn upsert_emote(&self, emote: Emote) {
        let frame = sse_frame(&SseEvent::EmoteUpsert(EmoteUpsert {
            emote: emote.clone(),
        }));
        let mut state = self.lock();
        state
            .emotes
            .insert(emote.name.as_str().to_lowercase(), emote);
        state.fan_out_frame(frame, None);
    }

    pub fn remove_emote(&self, name: &EmoteName) {
        let frame = sse_frame(&SseEvent::EmoteRemoved(EmoteRemoved { name: name.clone() }));
        let mut state = self.lock();
        state.emotes.remove(&name.as_str().to_lowercase());
        state.fan_out_frame(frame, None);
    }

    /// Registers an SSE connection atomically with its `ready` snapshot and optional delta replay.
    /// Replayed `event: chat` frames are returned to the stream handler directly (never queued in
    /// the bounded live channel) so large catch-ups never trigger `slow_consumer`.
    pub fn register_sse(
        &self,
        user: &UserId,
        conn: SseConn,
        presence: Presence,
        sync: SyncRead,
        heartbeat_ms: u32,
    ) -> Result<SseRegistered, RegisterError> {
        let mut state = self.lock();
        if !state.members.contains_key(user) {
            return Err(RegisterError::NotAMember);
        }
        if state.revoked_since(conn.auth_epoch, conn.session, user) {
            return Err(RegisterError::Revoked);
        }
        if state.recent.is_stale(sync.cursor) {
            return Err(RegisterError::SyncStale);
        }
        if let Some((old_id, same_session)) = state.conns.eviction_target(user, conn.session) {
            if same_session {
                info!(
                    %user,
                    old = old_id.0,
                    new = conn.id.0,
                    session = conn.session.0,
                    "connection replaced"
                );
            } else {
                info!(
                    %user,
                    old = old_id.0,
                    new = conn.id.0,
                    "oldest connection evicted at per-member cap"
                );
            }
            state.conn_gone(user, old_id, VoiceEndReason::Replaced, Instant::now());
            if let Some(old) = state.conns.remove(user, old_id) {
                old.kick.kick(CloseReason::Replaced);
            }
        }
        // Broadcasting a presence change can evict a slow consumer of another connection belonging
        // to this same user, shifting their effective presence; iterate until it converges.
        loop {
            let next_presence = state.conns.effective_presence_with(user, presence);
            if !state.set_presence(user, next_presence) {
                break;
            }
        }
        let instance_id = state.info.instance_id.clone();
        let (ready_cursor, ready_sync, replay_events, replay_through) =
            state.recent.resolve_sync(sync);
        let ready = state.sse_ready_frame(user, conn.id, heartbeat_ms, ready_cursor, ready_sync);
        let replay: Vec<SseFrame> = replay_events
            .into_iter()
            .map(|ev| sse_chat_frame(&instance_id, ev))
            .collect();
        state
            .conns
            .insert(user.clone(), LiveConn::from_sse(conn, presence));
        Ok(SseRegistered {
            ready,
            replay,
            replay_through,
        })
    }

    /// Unified SSE heartbeat + live re-auth: verifies `(user, session, conn)` is live, advances
    /// `auth_deadline = max(current, token_expires_at)`, notifies the stream, and enqueues `pong`.
    pub fn heartbeat(
        &self,
        user: &UserId,
        session: SessionId,
        conn: ConnId,
        token_expires_at: UnixMs,
        now: Instant,
    ) -> Result<(), HeartbeatError> {
        let mut state = self.lock();
        let Some(live) = state.conns.live_for_session(user, session, conn) else {
            return Err(HeartbeatError::ConnectionClosed);
        };
        live.heartbeat.beat(now, token_expires_at);
        let pong = sse_frame(&SseEvent::Pong(Pong {}));
        if live.tx.try_send(pong).is_err() {
            live.kick.kick(CloseReason::SlowConsumer);
            state.drop_conn(user, conn, VoiceEndReason::ConnectionLost);
            return Err(HeartbeatError::ConnectionClosed);
        }
        Ok(())
    }

    /// A no-op unless `conn` is still registered for `user`: a replaced connection's cleanup
    /// never takes another device offline.
    pub fn unregister(&self, user: &UserId, conn: ConnId) {
        let mut state = self.lock();
        if state.conns.get(user, conn).is_some() {
            state.drop_conn(user, conn, VoiceEndReason::ConnectionLost);
        }
    }

    /// REST presence update bound to `(user, session, conn)`.
    pub fn set_presence_for_session(
        &self,
        user: &UserId,
        session: SessionId,
        conn: ConnId,
        presence: Presence,
    ) -> Result<bool, HeartbeatError> {
        let mut state = self.lock();
        let Some(live) = state.conns.live_for_session_mut(user, session, conn) else {
            return Err(HeartbeatError::ConnectionClosed);
        };
        if !presence.is_settable() {
            return Ok(false);
        }
        live.presence = presence;
        Ok(state.recompute_presence(user))
    }

    /// Resets `user`'s typing throttle after they send a Message, so typing immediately after
    /// sending is not suppressed by the prior typing window.
    pub fn reset_typing(&self, user: &UserId) {
        if let Some(row) = self.lock().members.get_mut(user) {
            row.typing_budget = SlidingWindow::new(1, TYPING_BUDGET_WINDOW);
        }
    }

    /// REST typing indicator bound to `(user, session, conn)` with per-Member rate limiting.
    pub fn typing_for_session(
        &self,
        user: &UserId,
        session: SessionId,
        conn: ConnId,
        now: Instant,
        limits_enabled: bool,
    ) -> Result<(), HeartbeatError> {
        let sse_frame = sse_frame(&SseEvent::TypingStart(TypingStart {
            user_id: user.clone(),
        }));
        let mut state = self.lock();
        if state.conns.live_for_session(user, session, conn).is_none() {
            return Err(HeartbeatError::ConnectionClosed);
        }
        if limits_enabled
            && let Some(row) = state.members.get_mut(user)
            && row.typing_budget.try_acquire(now).is_err()
        {
            return Ok(());
        }
        for (_, c) in state.conns.iter().filter(|(u, _)| *u != user) {
            c.ephemeral.push(sse_frame.clone(), now);
        }
        Ok(())
    }

    /// Read this before an auth lookup and hand it to [`Lobby::register_sse`].
    pub fn auth_epoch(&self) -> u64 {
        self.lock().epoch
    }

    /// Every session of `user` was deleted: closes their connections and refuses registrations
    /// whose session lookup came before now.
    pub fn kick_user(&self, user: &UserId) {
        self.lock().kick(Revoked::User(user.clone()));
    }

    /// The bootstrap Member set the Lobby up and owns it; nobody else is connected to be told.
    pub fn bootstrapped(&self, profile: Profile) {
        let mut state = self.lock();
        state.info.set_up = true;
        state.info.owner = Some(profile.id.clone());
        state.member_joined(profile);
    }

    /// The owner removed `user` from the Lobby, in one critical section after the commit:
    /// 1. the epoch is revoked, so a registration whose auth lookup ran before is refused;
    /// 2. their Voice ends while the row still exists, so everyone (watchers of their Screen Share
    ///    too) gets the share-ended, left-Voice `member_upsert`, and they get
    ///    `voice_ended{kicked}`;
    /// 3. the row and the connection leave the roster, so the connection's later `unregister` is a
    ///    no-op and no Offline upsert can bring the Member back;
    /// 4. `member_removed` to everyone else;
    /// 5. their SSE stream closes with `event: closed { reason: "removed" }`.
    ///
    /// `true` if a live connection was closed. Running it again changes nothing.
    pub fn member_removed(&self, user: &UserId) -> bool {
        let mut state = self.lock();
        state.revoke_and_end_voice(Revoked::User(user.clone()));
        let conns = state.conns.remove_user(user);
        if state.members.remove(user).is_some() {
            info!(%user, "member removed");
            let frame = sse_frame(&SseEvent::MemberRemoved(MemberRemoved {
                user_id: user.clone(),
            }));
            state.fan_out_frame(frame, None);
        }
        let had_conns = !conns.is_empty();
        for c in conns {
            c.kick.kick(CloseReason::Removed);
        }
        had_conns
    }

    /// `lobby_update` to everyone. Called while the committing writer is held, so commit order is
    /// broadcast order.
    pub fn owner_changed(&self, owner: &UserId) {
        let mut state = self.lock();
        state.info.owner = Some(owner.clone());
        let frame = sse_frame(&SseEvent::LobbyUpdate(LobbyUpdate {
            lobby: state.info.clone(),
        }));
        state.fan_out_frame(frame, None);
    }

    /// `lobby_update` with the new icon (none after a removal), while the committing writer is
    /// held. Answers the Lobby as everyone now sees it.
    pub fn icon_changed(&self, icon: Option<BlobId>) -> LobbyInfo {
        let mut state = self.lock();
        state.info.icon = icon;
        let lobby = state.info.clone();
        let frame = sse_frame(&SseEvent::LobbyUpdate(LobbyUpdate {
            lobby: lobby.clone(),
        }));
        state.fan_out_frame(frame, None);
        lobby
    }

    /// `member_upsert` with the new name, while the committing writer is held.
    pub fn renamed(&self, user: &UserId, username: &Username) {
        let mut state = self.lock();
        let Some(row) = state.members.get_mut(user) else {
            return;
        };
        row.profile.username = username.clone();
        state.member_changed(user);
    }

    /// `member_upsert` with the new avatar (none after a removal), while the committing writer is
    /// held.
    pub fn avatar_changed(&self, user: &UserId, avatar: Option<BlobId>) {
        let mut state = self.lock();
        let Some(row) = state.members.get_mut(user) else {
            return;
        };
        row.profile.avatar = avatar;
        state.member_changed(user);
    }

    pub fn access_request_upserted(&self, request: AccessRequest) {
        let frame = sse_frame(&SseEvent::AccessRequestUpsert(AccessRequestUpsert {
            request: request.clone(),
        }));
        let mut state = self.lock();
        state.access_requests.insert(request.id.clone(), request);
        state.fan_out_frame(frame, None);
    }

    pub fn access_request_declined(&self, id: &AccessRequestId, by: &UserId, at: UnixMs) {
        self.lock()
            .access_request_removed(id, AccessRequestOutcome::Declined, by, at);
    }

    /// Requests dropped for waiting too long go out as declined by the owner.
    pub fn access_requests_expired(&self, ids: &[AccessRequestId], at: UnixMs) {
        let mut state = self.lock();
        let Some(owner) = state.info.owner.clone() else {
            return;
        };
        for id in ids {
            state.access_request_removed(id, AccessRequestOutcome::Declined, &owner, at);
        }
    }

    /// A Vouch: `access_request_removed{vouched_in}`, then the new Member's `member_upsert`, in
    /// one critical section.
    pub fn vouched_in(&self, id: &AccessRequestId, by: &UserId, at: UnixMs, profile: Profile) {
        let mut state = self.lock();
        state.access_request_removed(id, AccessRequestOutcome::VouchedIn, by, at);
        state.member_joined(profile);
    }

    pub fn kick_session(&self, session: SessionId) {
        self.lock().kick(Revoked::Session(session));
    }

    /// REST voice / screen-share command bound to `(user, session, conn)`. Runs the state
    /// transition and SFU/SSE effects atomically and returns the typed [`VoiceOutcome`].
    pub(crate) fn voice_rest(
        &self,
        user: &UserId,
        session: SessionId,
        conn: ConnId,
        cmd: VoiceCommand,
        now: Instant,
    ) -> Result<VoiceOutcome, VoiceRestError> {
        let (result, moved_closer) = {
            let mut state = self.lock();
            if state.conns.live_for_session(user, session, conn).is_none() {
                return Err(VoiceRestError::ConnectionClosed);
            }
            let before = state.voice.next_deadline();
            let mut fx = Vec::new();
            let res = state
                .voice
                .exec_command(user.clone(), conn, cmd, now, &mut fx);
            if res.is_ok() {
                state.apply_voice_effects(fx, now);
            }
            let after = state.voice.next_deadline();
            let moved = after.is_some_and(|at| before.is_none_or(|was| at < was));
            (res.map_err(VoiceRestError::Refusal), moved)
        };
        if moved_closer {
            self.voice_wakeup.notify_one();
        }
        result
    }

    /// Called synchronously by the SFU thread, so no event is ever lost.
    pub fn on_sfu_event(&self, ev: SfuEvent, now: Instant) {
        self.lock().voice_step(VoiceInput::Sfu(ev), now);
    }

    /// The Voice watchdogs: ends sessions still Joining, or with a Pending Screen Share, past
    /// their deadline and returns the next deadline.
    pub fn tick_voice(&self, now: Instant) -> Option<Instant> {
        let mut state = self.lock();
        state.voice_step(VoiceInput::Tick, now);
        state.voice.next_deadline()
    }

    pub fn voice_wakeup(&self) -> Arc<Notify> {
        self.voice_wakeup.clone()
    }

    /// Shutdown: every Voice session ends with `voice_ended{shutdown}` before the connections
    /// are closed, so the frame is queued ahead of each close. From here on the Lobby drains:
    /// a connection that closes no longer announces its Member as offline to the others.
    pub fn end_all_voice(&self) {
        let mut state = self.lock();
        state.draining = true;
        let now = Instant::now();
        for (user, conn) in state.voice.sessions() {
            state.conn_gone(&user, conn, VoiceEndReason::Shutdown, now);
        }
    }

    /// The send throttle; `Err` carries the instant the next send is accepted.
    pub fn try_send_slot(&self, user: &UserId, now: Instant) -> Result<(), Instant> {
        match self.lock().members.get_mut(user) {
            Some(row) => row.send_throttle.try_acquire(now),
            None => Ok(()),
        }
    }

    /// Called while the DB writer is held, so commit order is broadcast order.
    pub fn broadcast_chat_event(&self, ev: SequencedEvent) {
        let cursor = ev.cursor.get();
        let (name, sse_data) = SseEvent::Chat(ev.clone()).encode();
        let mut state = self.lock();
        let sse = SseFrame {
            event: name,
            id: Some(format!("{}:{cursor}", state.info.instance_id)),
            data: sse_data,
            chat_cursor: Some(cursor),
        };
        state.recent.push(ev);
        state.fan_out_frame(sse, None);
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn counts(&self) -> Counts {
        let state = self.lock();
        Counts {
            members: state.members.len(),
            connections: state.conns.len(),
            online: state
                .members
                .values()
                .filter(|m| m.presence != Presence::Offline)
                .count(),
            in_voice: state.voice.participants(),
        }
    }
}

impl LobbyState {
    fn sse_ready_frame(
        &self,
        user: &UserId,
        conn: ConnId,
        heartbeat_ms: u32,
        cursor: u64,
        sync: ReadySync,
    ) -> SseFrame {
        let mut members: Vec<Member> = self
            .members
            .values()
            .map(|row| {
                row.profile
                    .member(row.presence, self.voice.view(&row.profile.id))
            })
            .collect();
        members.sort_by_cached_key(|m| m.username.as_str().to_lowercase());
        let mut access_requests: Vec<AccessRequest> =
            self.access_requests.values().cloned().collect();
        access_requests.sort_by(|a, b| {
            AccessRequest::list_order(a.created_at, &a.id)
                .cmp(&AccessRequest::list_order(b.created_at, &b.id))
        });
        let emotes = if self
            .info
            .capabilities
            .iter()
            .any(|c| c == Capability::Emotes7tv.as_str())
        {
            self.emotes.values().cloned().collect()
        } else {
            Vec::new()
        };
        let ready = Ready {
            conn_id: conn
                .0
                .to_string()
                .parse()
                .expect("numeric ConnId is always a valid wire ConnId"),
            protocol_version: self.info.protocol_version,
            server_version: self.info.server_version.clone(),
            heartbeat_ms,
            me: user.clone(),
            email: self.members[user].profile.email.clone(),
            lobby: self.info.clone(),
            members,
            access_requests,
            emotes,
            cursor: ChatCursor::new(cursor),
            sync,
        };
        sse_frame(&SseEvent::Ready(Box::new(ready)))
    }

    fn revoke(&mut self, what: Revoked, now: Instant) {
        while self
            .revocations
            .front()
            .is_some_and(|r| now.saturating_duration_since(r.at) >= REVOCATION_MEMORY)
        {
            self.revocations.pop_front();
        }
        self.epoch += 1;
        self.revocations.push_back(Revocation {
            epoch: self.epoch,
            at: now,
            what,
        });
    }

    fn revoked_since(&self, epoch: u64, session: SessionId, user: &UserId) -> bool {
        self.revocations
            .iter()
            .rev()
            .take_while(|r| r.epoch > epoch)
            .any(|r| r.what.covers(user, session))
    }

    /// Revokes `what` and ends the Voice of every connection it covers, which are about to close:
    /// `voice_ended{kicked}` is queued before the close, which flushes it.
    fn revoke_and_end_voice(&mut self, what: Revoked) -> Vec<(UserId, ConnId)> {
        let covered: Vec<(UserId, ConnId)> = self
            .conns
            .iter()
            .filter(|(user, c)| what.covers(user, c.session))
            .map(|(user, c)| (user.clone(), c.id))
            .collect();
        self.revoke(what, Instant::now());
        for (user, conn) in &covered {
            self.conn_gone(user, *conn, VoiceEndReason::Kicked, Instant::now());
        }
        covered
    }

    fn kick(&mut self, what: Revoked) {
        let why = CloseReason::SessionRevoked;
        let kind = match what {
            Revoked::Session(_) => "session",
            Revoked::User(_) => "user",
        };
        for (user, conn) in self.revoke_and_end_voice(what) {
            info!(%user, conn = conn.0, ?why, "{kind} kicked");
            if let Some(c) = self.conns.remove(&user, conn) {
                c.kick.kick(why);
                self.recompute_presence(&user);
            }
        }
    }

    fn recompute_presence(&mut self, user: &UserId) -> bool {
        let next = self.conns.effective_presence(user);
        self.set_presence(user, next)
    }

    fn member_joined(&mut self, profile: Profile) {
        let id = profile.id.clone();
        info!(user = %id, username = %profile.username, "member joined");
        let row = MemberRow::new(profile, self.send_every);
        self.members.insert(id.clone(), row);
        self.member_changed(&id);
    }

    fn access_request_removed(
        &mut self,
        id: &AccessRequestId,
        outcome: AccessRequestOutcome,
        by: &UserId,
        at: UnixMs,
    ) {
        self.access_requests.remove(id);
        let frame = sse_frame(&SseEvent::AccessRequestRemoved(AccessRequestRemoved {
            id: id.clone(),
            outcome,
            handled_by: by.clone(),
            handled_at: at,
        }));
        self.fan_out_frame(frame, None);
    }

    /// Broadcasts `member_upsert` only on a change.
    fn set_presence(&mut self, user: &UserId, presence: Presence) -> bool {
        let Some(row) = self.members.get_mut(user) else {
            return false;
        };
        if row.presence == presence {
            return false;
        }
        row.presence = presence;
        debug!(%user, ?presence, "presence changed");
        self.member_changed(user);
        true
    }

    fn member_changed(&mut self, user: &UserId) {
        let Some(row) = self.members.get(user) else {
            return;
        };
        let member = row.profile.member(row.presence, self.voice.view(user));
        let frame = sse_frame(&SseEvent::MemberUpsert(MemberUpsert { member }));
        self.fan_out_frame(frame, None);
    }

    fn conn_gone(&mut self, user: &UserId, conn: ConnId, reason: VoiceEndReason, now: Instant) {
        let gone = VoiceInput::ConnGone {
            user: user.clone(),
            conn,
            reason,
        };
        self.voice_step(gone, now);
    }

    fn drop_conn(&mut self, user: &UserId, conn: ConnId, reason: VoiceEndReason) {
        let Some(live) = self.conns.remove(user, conn) else {
            return;
        };
        self.conn_gone(user, live.id, reason, Instant::now());
        if self.draining {
            let next = self.conns.effective_presence(user);
            if let Some(row) = self.members.get_mut(user) {
                row.presence = next;
            }
        } else {
            let _ = self.recompute_presence(user);
        }
    }

    fn voice_step(&mut self, input: VoiceInput, now: Instant) {
        let fx = self.voice.step(input, now);
        self.apply_voice_effects(fx, now);
    }

    fn apply_voice_effects(&mut self, initial: Vec<VoiceEffect>, now: Instant) {
        let mut queue: VecDeque<VoiceEffect> = initial.into();
        while let Some(effect) = queue.pop_front() {
            match effect {
                VoiceEffect::Sfu(cmd) => {
                    if let Err(SfuCmd { user, vsid, op }) = self.sfu.try_send(cmd) {
                        error!(%user, vsid = vsid.get(), "sfu command queue full or stopped");
                        // A refused Leave needs nothing more: the session is already over.
                        if op != SfuOp::Leave {
                            let input = VoiceInput::SfuRefused { user, vsid };
                            queue.extend(self.voice.step(input, now));
                        }
                    }
                }
                VoiceEffect::MemberChanged(user) => self.member_changed(&user),
                VoiceEffect::Speaking { user, speaking } => {
                    let frame = sse_frame(&SseEvent::VoiceSpeaking(VoiceSpeaking {
                        user_id: user,
                        speaking,
                    }));
                    self.fan_out_frame(frame, None);
                }
                VoiceEffect::ToConn { user, conn, notice } => {
                    let frame = sse_voice_notice(notice);
                    self.send_to(&user, conn, frame);
                }
            }
        }
    }

    /// Non-recursive fan-out: evicts every slow or closed connection from `conns` first so an
    /// eviction wave cannot recurse back into doomed connections.
    fn fan_out_frame(&mut self, frame: SseFrame, except: Option<&UserId>) {
        let mut pending: VecDeque<(SseFrame, Option<UserId>)> = VecDeque::new();
        pending.push_back((frame, except.cloned()));
        while let Some((frame, except)) = pending.pop_front() {
            let mut gone = Vec::new();
            for (user, conn) in self
                .conns
                .iter()
                .filter(|(u, _)| except.as_ref() != Some(*u))
            {
                match conn.tx.try_send(frame.clone()) {
                    Ok(()) => {}
                    Err(mpsc::error::TrySendError::Full(_)) => {
                        warn!(%user, conn = conn.id.0, "slow consumer");
                        conn.kick.kick(CloseReason::SlowConsumer);
                        gone.push((user.clone(), conn.id));
                    }
                    Err(mpsc::error::TrySendError::Closed(_)) => {
                        gone.push((user.clone(), conn.id));
                    }
                }
            }
            if gone.is_empty() {
                continue;
            }
            let now = Instant::now();
            for (user, conn_id) in gone {
                let Some(live) = self.conns.remove(&user, conn_id) else {
                    continue;
                };
                self.conn_gone(&user, live.id, VoiceEndReason::ConnectionLost, now);
                let next = self.conns.effective_presence(&user);
                if let Some(row) = self.members.get_mut(&user)
                    && row.presence != next
                {
                    row.presence = next;
                    if !self.draining {
                        let member = row.profile.member(row.presence, self.voice.view(&user));
                        pending.push_back((
                            sse_frame(&SseEvent::MemberUpsert(MemberUpsert { member })),
                            None,
                        ));
                    }
                }
            }
        }
    }

    fn send_to(&mut self, user: &UserId, conn: ConnId, frame: SseFrame) {
        let Some(c) = self.conns.get(user, conn) else {
            return;
        };
        if c.tx.try_send(frame).is_err() {
            c.kick.kick(CloseReason::SlowConsumer);
            self.drop_conn(user, conn, VoiceEndReason::ConnectionLost);
        }
    }
}

/// A Lobby of `profiles` (the first is the owner) that talks to the returned SFU inbox.
#[cfg(test)]
pub(crate) fn test_lobby(profiles: &[Profile]) -> (Lobby, crate::sfu::SfuInbox) {
    use lobby_protocol::{LobbyInstanceId, PROTOCOL_VERSION};

    let (sfu, inbox) = crate::sfu::channel();
    let caps = VoiceConfig {
        max_participants: 25,
        max_sharers: 4,
    };
    let seed = Seed {
        info: LobbyInfo {
            instance_id: LobbyInstanceId::random(),
            name: "Test".into(),
            icon: None,
            upload_max_bytes: 1,
            magic_code_sends: 3,
            join_requests_enabled: true,
            set_up: !profiles.is_empty(),
            owner: profiles.first().map(|p| p.id.clone()),
            protocol_version: PROTOCOL_VERSION,
            server_version: "0".into(),
            capabilities: Vec::new(),
        },
        profiles: profiles.to_vec(),
        access_requests: Vec::new(),
        emotes: Vec::new(),
        cursor: 7,
        send_every: Duration::from_millis(200),
    };
    (Lobby::new(seed, sfu, caps), inbox)
}

#[cfg(test)]
mod tests;
