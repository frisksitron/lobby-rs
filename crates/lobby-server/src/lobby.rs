//! The Lobby's live state: one `std::sync::Mutex`, synchronous methods that take it once, and
//! fan-out by `try_send` under it. Lock order is therefore the global broadcast order, and a state
//! change and the events describing it happen in one critical section, which keeps READY consistent
//! with what follows.

mod conns;
mod ink;
mod kick;

pub use self::{
    conns::{Conn, SseConn, SseEphemeralQueue, SseFrame, SseHeartbeat},
    ink::{EPHEMERAL_MAX_AGE, EPHEMERAL_QUEUE_FRAMES, InkQueue},
    kick::{CloseReason, Kick},
};

use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use axum::extract::ws::Utf8Bytes;
use lobby_protocol::{
    AccessRequest, AccessRequestId, AccessRequestOutcome, AccessRequestRemoved, BlobId, Emote,
    EmoteName, LobbyInfo, LobbyInstanceId, Member, MemberRemoved, Presence, Ready, ReadySync, Rid,
    SequencedEvent, ServerMsg, TypingStart, UnixMs, UserId, Username, VoiceEndReason,
    VoiceSpeaking,
};
use tokio::{
    sync::{Notify, mpsc},
    time::Instant,
};
use tracing::{debug, error, info, warn};

use self::conns::{ConnPool, ConnSink, LiveConn};
pub use crate::db::messages::SyncRead;
use crate::{
    config::VoiceConfig,
    db::{sessions::SessionId, users::Profile},
    limits::{SlidingWindow, TokenBucket},
    refusal,
    sfu::{SfuCmd, SfuEvent, SfuHandle, SfuOp},
    tiers::ConnId,
    voice::{VoiceCommand, VoiceEffect, VoiceInput, VoiceMachine, VoiceOutcome, VoiceRefusal},
};

/// Recent chat events held in memory so `register` can top up any events committed during the
/// brief window between reading the DB snapshot and registering the WebSocket connection.
const RECENT_EVENTS_MAX: usize = 512;

/// A Member's sends up to five back to back ("ok⏎ lol⏎") at once, then one per `ws.send_every`.
pub const SEND_BURST: u32 = 5;
/// How long a revocation is remembered for registrations whose auth lookup started before it:
/// far longer than an IDENTIFY's 5 s DB budget.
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
    /// `ws.send_every`.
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
    cursor: u64,
    /// Highest cursor evicted from `recent_events` (or the startup cursor); any `sync.cursor`
    /// below this cannot be topped up from RAM without a gap.
    recent_floor: u64,
    recent_events: VecDeque<SequencedEvent>,
    voice: VoiceMachine,
    sfu: SfuHandle,
    /// Shutting down: every connection is about to close, so nobody is told that the others go
    /// offline (each client keeps its last known roster and reconciles from READY after the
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

#[derive(Clone)]
struct Outbound {
    ws: Utf8Bytes,
    sse: Option<SseFrame>,
}

fn sse_for_server_msg(instance_id: &LobbyInstanceId, msg: &ServerMsg) -> Option<SseFrame> {
    match msg {
        ServerMsg::ChatEvent(ev) => Some(SseFrame {
            event: "chat",
            id: Some(format!("{instance_id}:{}", ev.cursor)),
            data: serde_json::to_string(ev).expect("SequencedEvent serializes"),
            chat_cursor: Some(ev.cursor),
        }),
        ServerMsg::MemberUpsert { member } => {
            #[derive(serde::Serialize)]
            struct Payload<'a> {
                member: &'a Member,
            }
            Some(SseFrame {
                event: "member_upsert",
                id: None,
                data: serde_json::to_string(&Payload { member }).expect("MemberUpsert serializes"),
                chat_cursor: None,
            })
        }
        ServerMsg::MemberRemoved(removed) => Some(SseFrame {
            event: "member_removed",
            id: None,
            data: serde_json::to_string(removed).expect("MemberRemoved serializes"),
            chat_cursor: None,
        }),
        ServerMsg::AccessRequestUpsert { request } => {
            #[derive(serde::Serialize)]
            struct Payload<'a> {
                request: &'a AccessRequest,
            }
            Some(SseFrame {
                event: "access_request_upsert",
                id: None,
                data: serde_json::to_string(&Payload { request })
                    .expect("AccessRequestUpsert serializes"),
                chat_cursor: None,
            })
        }
        ServerMsg::AccessRequestRemoved(removed) => Some(SseFrame {
            event: "access_request_removed",
            id: None,
            data: serde_json::to_string(removed).expect("AccessRequestRemoved serializes"),
            chat_cursor: None,
        }),
        ServerMsg::LobbyUpdate { lobby } => {
            #[derive(serde::Serialize)]
            struct Payload<'a> {
                lobby: &'a LobbyInfo,
            }
            Some(SseFrame {
                event: "lobby_update",
                id: None,
                data: serde_json::to_string(&Payload { lobby }).expect("LobbyUpdate serializes"),
                chat_cursor: None,
            })
        }
        ServerMsg::EmoteUpsert { emote } => {
            #[derive(serde::Serialize)]
            struct Payload<'a> {
                emote: &'a Emote,
            }
            Some(SseFrame {
                event: "emote_upsert",
                id: None,
                data: serde_json::to_string(&Payload { emote }).expect("EmoteUpsert serializes"),
                chat_cursor: None,
            })
        }
        ServerMsg::EmoteRemoved { name } => {
            #[derive(serde::Serialize)]
            struct Payload<'a> {
                name: &'a EmoteName,
            }
            Some(SseFrame {
                event: "emote_removed",
                id: None,
                data: serde_json::to_string(&Payload { name }).expect("EmoteRemoved serializes"),
                chat_cursor: None,
            })
        }
        ServerMsg::VoiceSpeaking(speaking) => Some(SseFrame {
            event: "voice_speaking",
            id: None,
            data: serde_json::to_string(speaking).expect("VoiceSpeaking serializes"),
            chat_cursor: None,
        }),
        ServerMsg::RtcOffer(offer) => Some(SseFrame {
            event: "rtc_offer",
            id: None,
            data: serde_json::to_string(offer).expect("RtcOffer serializes"),
            chat_cursor: None,
        }),
        ServerMsg::VoiceEnded(ended) => Some(SseFrame {
            event: "voice_ended",
            id: None,
            data: serde_json::to_string(ended).expect("VoiceEnded serializes"),
            chat_cursor: None,
        }),
        ServerMsg::WatchDropped(dropped) => Some(SseFrame {
            event: "watch_dropped",
            id: None,
            data: serde_json::to_string(dropped).expect("WatchDropped serializes"),
            chat_cursor: None,
        }),
        _ => None,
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
                cursor: seed.cursor,
                recent_floor: seed.cursor,
                recent_events: VecDeque::new(),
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
        let mut state = self.lock();
        state
            .emotes
            .insert(emote.name.as_str().to_lowercase(), emote.clone());
        state.fan_out(&ServerMsg::EmoteUpsert { emote });
    }

    pub fn remove_emote(&self, name: &EmoteName) {
        let mut state = self.lock();
        state.emotes.remove(&name.as_str().to_lowercase());
        state.fan_out(&ServerMsg::EmoteRemoved { name: name.clone() });
    }

    /// Registers `conn` as one of `user`'s active connections and enqueues its READY, in one
    /// critical section. A newer connection for the same session replaces the older one; distinct
    /// sessions stay connected together across devices. Any chat events committed between `sync`
    /// and this lock are attached atomically (appended to `Delta` or queued immediately after
    /// `READY` for `Snapshot`), so no event can fall between READY and the live stream.
    pub fn register(
        &self,
        user: &UserId,
        conn: Conn,
        presence: Presence,
        mut sync: SyncRead,
    ) -> Result<(), RegisterError> {
        let mut state = self.lock();
        if !state.members.contains_key(user) {
            return Err(RegisterError::NotAMember);
        }
        if state.revoked_since(conn.auth_epoch, conn.session, user) {
            return Err(RegisterError::Revoked);
        }
        if state.cursor > sync.cursor && sync.cursor < state.recent_floor {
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
            // The old connection's Voice ends first, so its VOICE_ENDED goes out before 4009.
            state.conn_gone(user, old_id, VoiceEndReason::Replaced, Instant::now());
            if let Some(old) = state.conns.remove(user, old_id) {
                old.kick.kick(CloseReason::Replaced);
            }
        }
        // Re-check after fan-out in case a slow/closed sibling conn of `user` was evicted during
        // broadcast and recomputed `row.presence` without the incoming connection.
        loop {
            let next_presence = state.conns.effective_presence_with(user, presence);
            if !state.set_presence(user, next_presence) {
                break;
            }
        }
        let mut trailing = Vec::new();
        if state.cursor > sync.cursor {
            for ev in &state.recent_events {
                if ev.cursor > sync.cursor {
                    trailing.push(ev.clone());
                }
            }
        }
        let ready_trailing = match &mut sync.sync {
            ReadySync::Delta { events }
                if !trailing.is_empty()
                    && events.len() + trailing.len() <= lobby_protocol::limits::SYNC_DELTA_MAX =>
            {
                events.extend(trailing);
                sync.cursor = state.cursor;
                Vec::new()
            }
            _ => trailing,
        };
        let ready = ServerMsg::Ready(Box::new(state.ready(user, conn.id, sync)));
        let mut delivered = conn.tx.try_send(Utf8Bytes::from(ready.encode())).is_ok();
        if delivered {
            for ev in ready_trailing {
                if conn
                    .tx
                    .try_send(Utf8Bytes::from(ServerMsg::ChatEvent(ev).encode()))
                    .is_err()
                {
                    delivered = false;
                    break;
                }
            }
        }
        if !delivered {
            conn.kick.kick(CloseReason::SlowConsumer);
            let _ = state.recompute_presence(user);
            return Ok(());
        }
        state
            .conns
            .insert(user.clone(), LiveConn::from_ws(conn, presence));
        Ok(())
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
        if state.cursor > sync.cursor && sync.cursor < state.recent_floor {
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
        loop {
            let next_presence = state.conns.effective_presence_with(user, presence);
            if !state.set_presence(user, next_presence) {
                break;
            }
        }
        let mut trailing = Vec::new();
        if state.cursor > sync.cursor {
            for ev in &state.recent_events {
                if ev.cursor > sync.cursor {
                    trailing.push(ev.clone());
                }
            }
        }
        let instance_id = state.info.instance_id.clone();
        let (ready_sync, replay_events, replay_through) = match sync.sync {
            ReadySync::Delta { mut events }
                if events.len() + trailing.len() <= lobby_protocol::limits::SYNC_DELTA_MAX =>
            {
                events.extend(trailing);
                let through = state.cursor.max(sync.cursor);
                (
                    lobby_protocol::generated::ReadySync::Delta {
                        through: lobby_protocol::ChatCursor::new(through),
                    },
                    events,
                    through,
                )
            }
            _ => (lobby_protocol::generated::ReadySync::Reset, Vec::new(), 0),
        };
        let ready_cursor = state.cursor.max(sync.cursor);
        let ready_data =
            state.sse_ready_json(user, conn.id, heartbeat_ms, ready_cursor, ready_sync);
        let ready = SseFrame {
            event: "ready",
            id: Some(format!("{instance_id}:{ready_cursor}")),
            data: ready_data,
            chat_cursor: None,
        };
        let replay: Vec<SseFrame> = replay_events
            .into_iter()
            .map(|ev| SseFrame {
                event: "chat",
                id: Some(format!("{instance_id}:{}", ev.cursor)),
                data: serde_json::to_string(&ev).expect("SequencedEvent serializes"),
                chat_cursor: Some(ev.cursor),
            })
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
        let Some(live) = state.conns.get(user, conn) else {
            return Err(HeartbeatError::ConnectionClosed);
        };
        if live.session != session {
            return Err(HeartbeatError::ConnectionClosed);
        }
        let ConnSink::Sse { tx, heartbeat, .. } = &live.sink else {
            return Err(HeartbeatError::ConnectionClosed);
        };
        heartbeat.beat(now, token_expires_at);
        let pong = SseFrame {
            event: "pong",
            id: None,
            data: "{}".to_owned(),
            chat_cursor: None,
        };
        if tx.try_send(pong).is_err() {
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

    /// `true` if the Member's effective presence changed, which is the only case that broadcasts.
    pub fn set_presence(&self, user: &UserId, conn: ConnId, presence: Presence) -> bool {
        let mut state = self.lock();
        if !presence.is_settable() {
            return false;
        }
        let Some(live) = state.conns.get_mut(user, conn) else {
            return false;
        };
        live.presence = presence;
        state.recompute_presence(user)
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
        let Some(live) = state.conns.get_mut(user, conn) else {
            return Err(HeartbeatError::ConnectionClosed);
        };
        if live.session != session {
            return Err(HeartbeatError::ConnectionClosed);
        }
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
        let payload = TypingStart {
            user_id: user.clone(),
        };
        let ws_frame = Utf8Bytes::from(ServerMsg::TypingStart(payload.clone()).encode());
        let sse_frame = SseFrame {
            event: "typing_start",
            id: None,
            data: serde_json::to_string(&payload).expect("TypingStart serializes"),
            chat_cursor: None,
        };
        let mut state = self.lock();
        let Some(live) = state.conns.get(user, conn) else {
            return Err(HeartbeatError::ConnectionClosed);
        };
        if live.session != session {
            return Err(HeartbeatError::ConnectionClosed);
        }
        if limits_enabled
            && let Some(row) = state.members.get_mut(user)
            && row.typing_budget.try_acquire(now).is_err()
        {
            return Ok(());
        }
        for (_, c) in state.conns.iter().filter(|(u, _)| *u != user) {
            match &c.sink {
                ConnSink::Ws { ephemeral, .. } => ephemeral.push(ws_frame.clone(), now),
                ConnSink::Sse { ephemeral, .. } => ephemeral.push(sse_frame.clone(), now),
            }
        }
        Ok(())
    }

    /// Read this before an auth lookup and hand it to [`Lobby::register`] or
    /// [`Lobby::set_session`].
    pub fn auth_epoch(&self) -> u64 {
        self.lock().epoch
    }

    /// After a re-IDENTIFY. `false` if the session was revoked after `auth_epoch` (the caller
    /// closes with 4005).
    pub fn set_session(
        &self,
        user: &UserId,
        conn: ConnId,
        session: SessionId,
        auth_epoch: u64,
    ) -> bool {
        let mut state = self.lock();
        if state.revoked_since(auth_epoch, session, user) {
            return false;
        }
        if let Some(c) = state.conns.get_mut(user, conn) {
            c.session = session;
        }
        true
    }

    /// Every session of `user` was deleted: closes their connection and refuses registrations whose
    /// session lookup came before now.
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
    ///    too) gets the share-ended, left-Voice `MEMBER_UPSERT`, and they get
    ///    `VOICE_ENDED{kicked}`;
    /// 3. the row and the connection leave the roster, so the connection's later `unregister` is a
    ///    no-op and no Offline upsert can bring the Member back;
    /// 4. `MEMBER_REMOVED` to everyone else;
    /// 5. their connection closes with 4006 once the queued frames are flushed.
    ///
    /// `true` if a live connection was closed. Running it again changes nothing.
    pub fn member_removed(&self, user: &UserId) -> bool {
        let mut state = self.lock();
        state.revoke_and_end_voice(Revoked::User(user.clone()));
        let conns = state.conns.remove_user(user);
        if state.members.remove(user).is_some() {
            info!(%user, "member removed");
            state.fan_out(&ServerMsg::MemberRemoved(MemberRemoved {
                user_id: user.clone(),
            }));
        }
        let had_conns = !conns.is_empty();
        for c in conns {
            c.kick.kick(CloseReason::Removed);
        }
        had_conns
    }

    /// `LOBBY_UPDATE` to everyone. Called while the committing writer is held, so commit order is
    /// broadcast order.
    pub fn owner_changed(&self, owner: &UserId) {
        let mut state = self.lock();
        state.info.owner = Some(owner.clone());
        let lobby = state.info.clone();
        state.fan_out(&ServerMsg::LobbyUpdate { lobby });
    }

    /// `LOBBY_UPDATE` with the new icon (none after a removal), while the committing writer is
    /// held. Answers the Lobby as everyone now sees it.
    pub fn icon_changed(&self, icon: Option<BlobId>) -> LobbyInfo {
        let mut state = self.lock();
        state.info.icon = icon;
        let lobby = state.info.clone();
        state.fan_out(&ServerMsg::LobbyUpdate {
            lobby: lobby.clone(),
        });
        lobby
    }

    /// `MEMBER_UPSERT` with the new name, while the committing writer is held.
    pub fn renamed(&self, user: &UserId, username: &Username) {
        let mut state = self.lock();
        let Some(row) = state.members.get_mut(user) else {
            return;
        };
        row.profile.username = username.clone();
        state.member_changed(user);
    }

    /// `MEMBER_UPSERT` with the new avatar (none after a removal), while the committing writer is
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
        let mut state = self.lock();
        state
            .access_requests
            .insert(request.id.clone(), request.clone());
        state.fan_out(&ServerMsg::AccessRequestUpsert { request });
    }

    pub fn access_request_declined(&self, id: &AccessRequestId, by: &UserId, at: UnixMs) {
        self.lock()
            .access_request_removed(id, AccessRequestOutcome::Declined, by, at);
    }

    /// Requests dropped for waiting too long. The wire has no outcome for that and 0.1.0 clients
    /// exist, so each goes out as declined by the owner; clients only drop the request.
    pub fn access_requests_expired(&self, ids: &[AccessRequestId], at: UnixMs) {
        let mut state = self.lock();
        let Some(owner) = state.info.owner.clone() else {
            return;
        };
        for id in ids {
            state.access_request_removed(id, AccessRequestOutcome::Declined, &owner, at);
        }
    }

    /// A Vouch: `ACCESS_REQUEST_REMOVED{vouched_in}`, then the new Member's `MEMBER_UPSERT`, in one
    /// critical section.
    pub fn vouched_in(&self, id: &AccessRequestId, by: &UserId, at: UnixMs, profile: Profile) {
        let mut state = self.lock();
        state.access_request_removed(id, AccessRequestOutcome::VouchedIn, by, at);
        state.member_joined(profile);
    }

    pub fn kick_session(&self, session: SessionId) {
        self.lock().kick(Revoked::Session(session));
    }

    /// Ignored unless `conn` is still the Member's connection: a replaced one is closing and its
    /// Voice already ended.
    pub fn voice(
        &self,
        user: &UserId,
        conn: ConnId,
        rid: Option<Rid>,
        cmd: VoiceCommand,
        now: Instant,
    ) {
        let moved_closer = {
            let mut state = self.lock();
            if state.conns.get(user, conn).is_none() {
                debug!(%user, conn = conn.0, "voice command from a connection that is gone");
                return;
            }
            let before = state.voice.next_deadline();
            state.voice_step(
                VoiceInput::Cmd {
                    user: user.clone(),
                    conn,
                    rid,
                    cmd,
                },
                now,
            );
            let after = state.voice.next_deadline();
            after.is_some_and(|at| before.is_none_or(|was| at < was))
        };
        if moved_closer {
            self.voice_wakeup.notify_one();
        }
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
            let Some(live) = state.conns.get(user, conn) else {
                return Err(VoiceRestError::ConnectionClosed);
            };
            if live.session != session {
                return Err(VoiceRestError::ConnectionClosed);
            }
            let before = state.voice.next_deadline();
            let mut fx = Vec::new();
            let res = state
                .voice
                .exec_command(user.clone(), conn, None, cmd, now, &mut fx);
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

    /// Shutdown: every Voice session ends with `VOICE_ENDED{shutdown}` before the connections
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
        let ws = Utf8Bytes::from(ServerMsg::ChatEvent(ev.clone()).encode());
        let sse_data = serde_json::to_string(&ev).expect("SequencedEvent serializes");
        let cursor = ev.cursor;
        let mut state = self.lock();
        let sse = SseFrame {
            event: "chat",
            id: Some(format!("{}:{cursor}", state.info.instance_id)),
            data: sse_data,
            chat_cursor: Some(cursor),
        };
        state.cursor = state.cursor.max(cursor);
        scrub_recent_events(&mut state.recent_events, &ev.event);
        if state.recent_events.len() == RECENT_EVENTS_MAX
            && let Some(evicted) = state.recent_events.pop_front()
        {
            state.recent_floor = state.recent_floor.max(evicted.cursor);
        }
        state.recent_events.push_back(ev);
        state.fan_out_frame(Outbound { ws, sse: Some(sse) }, None);
    }

    pub fn typing(&self, user: &UserId, conn: ConnId) {
        let payload = TypingStart {
            user_id: user.clone(),
        };
        let ws_frame = Utf8Bytes::from(ServerMsg::TypingStart(payload.clone()).encode());
        let sse_frame = SseFrame {
            event: "typing_start",
            id: None,
            data: serde_json::to_string(&payload).expect("TypingStart serializes"),
            chat_cursor: None,
        };
        let state = self.lock();
        if state.conns.get(user, conn).is_none() {
            return;
        }
        let now = Instant::now();
        for (_, c) in state.conns.iter().filter(|(u, _)| *u != user) {
            match &c.sink {
                ConnSink::Ws { ephemeral, .. } => ephemeral.push(ws_frame.clone(), now),
                ConnSink::Sse { ephemeral, .. } => ephemeral.push(sse_frame.clone(), now),
            }
        }
    }

    /// The idempotent answer to an already stored nonce goes to the sender only.
    pub fn reply_to(&self, user: &UserId, conn: ConnId, msg: &ServerMsg) {
        let mut state = self.lock();
        let outbound = state.outbound_for(msg);
        state.send_to(user, conn, outbound);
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
    fn ready(&self, user: &UserId, conn: ConnId, sync: SyncRead) -> Ready {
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
        Ready {
            conn_id: conn.0.to_string(),
            me: user.clone(),
            email: self.members[user].profile.email.clone(),
            lobby: self.info.clone(),
            members,
            access_requests,
            emotes: self.emotes.values().cloned().collect(),
            cursor: sync.cursor,
            sync: sync.sync,
        }
    }

    fn sse_ready_json(
        &self,
        user: &UserId,
        conn: ConnId,
        heartbeat_ms: u32,
        cursor: u64,
        sync: lobby_protocol::generated::ReadySync,
    ) -> String {
        #[derive(serde::Serialize)]
        #[serde(rename_all = "camelCase")]
        struct SseReady<'a> {
            conn_id: String,
            protocol_version: u32,
            server_version: &'a str,
            heartbeat_ms: u32,
            me: &'a UserId,
            email: &'a lobby_protocol::Email,
            lobby: &'a LobbyInfo,
            members: Vec<Member>,
            access_requests: Vec<AccessRequest>,
            #[serde(skip_serializing_if = "Vec::is_empty")]
            emotes: Vec<Emote>,
            cursor: u64,
            sync: lobby_protocol::generated::ReadySync,
        }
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
        let emotes = if self.info.capabilities.iter().any(|c| c == "emotes_7tv") {
            self.emotes.values().cloned().collect()
        } else {
            Vec::new()
        };
        let payload = SseReady {
            conn_id: conn.0.to_string(),
            protocol_version: self.info.protocol_version,
            server_version: &self.info.server_version,
            heartbeat_ms,
            me: user,
            email: &self.members[user].profile.email,
            lobby: &self.info,
            members,
            access_requests,
            emotes,
            cursor,
            sync,
        };
        serde_json::to_string(&payload).expect("SseReady serializes")
    }

    fn outbound_for(&self, msg: &ServerMsg) -> Outbound {
        Outbound {
            ws: Utf8Bytes::from(msg.encode()),
            sse: sse_for_server_msg(&self.info.instance_id, msg),
        }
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
    /// `VOICE_ENDED{kicked}` is queued before the close, which flushes it.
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
            if let Some(c) = self.conns.get(&user, conn) {
                c.kick.kick(why);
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
        self.fan_out(&ServerMsg::AccessRequestRemoved(AccessRequestRemoved {
            id: id.clone(),
            outcome,
            handled_by: by.clone(),
            handled_at: at,
        }));
    }

    /// Broadcasts `MEMBER_UPSERT` only on a change.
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
        self.fan_out(&ServerMsg::MemberUpsert { member });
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
                    self.fan_out(&ServerMsg::VoiceSpeaking(VoiceSpeaking {
                        user_id: user,
                        speaking,
                    }));
                }
                VoiceEffect::ToConn { user, conn, msg } => {
                    let outbound = self.outbound_for(&msg);
                    self.send_to(&user, conn, outbound);
                }
                VoiceEffect::Refused {
                    user,
                    conn,
                    rid,
                    refusal,
                } => {
                    let error = refusal::voice(&refusal, rid, now);
                    let msg = ServerMsg::Error(error);
                    let outbound = self.outbound_for(&msg);
                    self.send_to(&user, conn, outbound);
                }
            }
        }
    }

    /// Serialized once, then `try_send` to every connection. A full queue means a consumer
    /// that stopped reading: it is kicked with `SlowConsumer` and leaves like any other conn.
    fn fan_out(&mut self, msg: &ServerMsg) {
        let outbound = self.outbound_for(msg);
        self.fan_out_frame(outbound, None);
    }

    /// Non-recursive fan-out: evicts every slow or closed connection from `conns` first so an
    /// eviction wave cannot recurse back into doomed connections.
    fn fan_out_frame(&mut self, frame: Outbound, except: Option<&UserId>) {
        let mut pending: VecDeque<(Outbound, Option<UserId>)> = VecDeque::new();
        pending.push_back((frame, except.cloned()));
        while let Some((frame, except)) = pending.pop_front() {
            let mut gone = Vec::new();
            for (user, conn) in self
                .conns
                .iter()
                .filter(|(u, _)| except.as_ref() != Some(*u))
            {
                let send_res = match &conn.sink {
                    ConnSink::Ws { tx, .. } => tx.try_send(frame.ws.clone()).map_err(|e| match e {
                        mpsc::error::TrySendError::Full(_) => true,
                        mpsc::error::TrySendError::Closed(_) => false,
                    }),
                    ConnSink::Sse { tx, .. } => match &frame.sse {
                        Some(sse) => tx.try_send(sse.clone()).map_err(|e| match e {
                            mpsc::error::TrySendError::Full(_) => true,
                            mpsc::error::TrySendError::Closed(_) => false,
                        }),
                        None => Ok(()),
                    },
                };
                match send_res {
                    Ok(()) => {}
                    Err(true) => {
                        warn!(%user, conn = conn.id.0, "slow consumer");
                        conn.kick.kick(CloseReason::SlowConsumer);
                        gone.push((user.clone(), conn.id));
                    }
                    Err(false) => {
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
                        let msg = ServerMsg::MemberUpsert { member };
                        let f = self.outbound_for(&msg);
                        pending.push_back((f, None));
                    }
                }
            }
        }
    }

    fn send_to(&mut self, user: &UserId, conn: ConnId, frame: Outbound) {
        let Some(c) = self.conns.get(user, conn) else {
            return;
        };
        let failed = match &c.sink {
            ConnSink::Ws { tx, .. } => tx.try_send(frame.ws).is_err(),
            ConnSink::Sse { tx, .. } => frame.sse.is_some_and(|sse| tx.try_send(sse).is_err()),
        };
        if failed {
            c.kick.kick(CloseReason::SlowConsumer);
            self.drop_conn(user, conn, VoiceEndReason::ConnectionLost);
        }
    }
}

/// Mirrors `db::messages` scrubbing inside `LobbyState::recent_events` so edited/deleted text
/// cannot cross the wire via the `register` top-up window after being scrubbed on disk.
fn scrub_recent_events(
    recent: &mut VecDeque<SequencedEvent>,
    incoming: &lobby_protocol::ChatEvent,
) {
    use lobby_protocol::ChatEvent;
    match incoming {
        ChatEvent::Edited {
            message_id,
            content,
            edited_at,
        } => {
            recent.retain(|ev| {
                !matches!(&ev.event, ChatEvent::Edited { message_id: mid, .. } if mid == message_id)
            });
            for ev in recent.iter_mut() {
                if let ChatEvent::Created { message } = &mut ev.event
                    && message.id == *message_id
                {
                    message.content.clone_from(content);
                    message.edited_at = Some(*edited_at);
                }
            }
        }
        ChatEvent::Deleted { message_id } => {
            recent.retain(|ev| match &ev.event {
                ChatEvent::Created { message } => message.id != *message_id,
                ChatEvent::Edited {
                    message_id: mid, ..
                }
                | ChatEvent::ReactionSet {
                    message_id: mid, ..
                } => mid != message_id,
                ChatEvent::Deleted { .. } | ChatEvent::Unknown => true,
            });
            for ev in recent.iter_mut() {
                if let ChatEvent::Created { message } = &mut ev.event
                    && let Some(reply) = message.reply_to.as_mut()
                    && reply.id == *message_id
                {
                    reply.author = None;
                    reply.content = None;
                    reply.deleted = true;
                }
            }
        }
        ChatEvent::Created { .. } | ChatEvent::ReactionSet { .. } | ChatEvent::Unknown => {}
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
