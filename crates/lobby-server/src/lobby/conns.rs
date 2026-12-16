//! Active SSE connections per Member and multi-device presence aggregation.

use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
    time::Duration,
};

use lobby_protocol::{Presence, UnixMs, UserId};
use tokio::{
    sync::{Notify, mpsc},
    time::Instant,
};

use super::Kick;
use crate::{db::sessions::SessionId, tiers::ConnId};

/// Concurrent connections one Member may hold at once across devices.
pub(super) const MAX_CONNS_PER_USER: usize = 16;

/// Ephemeral hints (such as `typing_start`) drop oldest before they ever kick a connection.
pub const EPHEMERAL_QUEUE_FRAMES: usize = 128;
pub const EPHEMERAL_MAX_AGE: Duration = Duration::from_secs(2);

#[derive(Debug, Clone)]
pub struct SseFrame {
    pub event: &'static str,
    pub id: Option<String>,
    pub data: String,
    /// Present for `event: chat` frames so direct-stream delta replay can deduplicate overlap.
    pub chat_cursor: Option<u64>,
}

/// Bounded ephemeral SSE queue (drops oldest when full, never triggers `slow_consumer`).
#[derive(Clone)]
pub struct SseEphemeralQueue {
    inner: Arc<Mutex<VecDeque<(SseFrame, Instant)>>>,
    notify: Arc<Notify>,
    cap: usize,
    max_age: Duration,
}

impl SseEphemeralQueue {
    pub fn new(cap: usize, max_age: Duration) -> Self {
        Self {
            inner: Arc::new(Mutex::new(VecDeque::with_capacity(cap))),
            notify: Arc::new(Notify::new()),
            cap,
            max_age,
        }
    }

    pub fn push(&self, frame: SseFrame, now: Instant) {
        let mut q = self.inner.lock().expect("sse ephemeral queue poisoned");
        while q.len() >= self.cap {
            q.pop_front();
        }
        q.push_back((frame, now));
        drop(q);
        self.notify.notify_one();
    }

    pub async fn pop(&self) -> SseFrame {
        loop {
            let notified = self.notify.notified();
            {
                let mut q = self.inner.lock().expect("sse ephemeral queue poisoned");
                let now = Instant::now();
                while let Some((frame, at)) = q.pop_front() {
                    if now.saturating_duration_since(at) <= self.max_age {
                        return frame;
                    }
                }
            }
            notified.await;
        }
    }
}

struct HeartbeatState {
    last_beat: Instant,
    auth_deadline: UnixMs,
}

/// Shared liveness and auth deadline state for one SSE connection, updated by
/// `POST /api/v1/connections/{connId}/heartbeat`.
pub struct SseHeartbeat {
    state: Mutex<HeartbeatState>,
    notify: Notify,
}

impl SseHeartbeat {
    pub fn new(now: Instant, auth_deadline: UnixMs) -> Self {
        Self {
            state: Mutex::new(HeartbeatState {
                last_beat: now,
                auth_deadline,
            }),
            notify: Notify::new(),
        }
    }

    /// Records a heartbeat and advances the auth deadline monotonically (never moves backward).
    pub fn beat(&self, now: Instant, token_expires_at: UnixMs) {
        let mut s = self.state.lock().expect("sse heartbeat poisoned");
        s.last_beat = s.last_beat.max(now);
        s.auth_deadline = s.auth_deadline.max(token_expires_at);
        drop(s);
        self.notify.notify_one();
    }

    pub fn snapshot(&self) -> (Instant, UnixMs) {
        let s = self.state.lock().expect("sse heartbeat poisoned");
        (s.last_beat, s.auth_deadline)
    }

    pub async fn notified(&self) {
        self.notify.notified().await;
    }
}

pub struct SseConn {
    pub id: ConnId,
    pub session: SessionId,
    pub tx: mpsc::Sender<SseFrame>,
    pub ephemeral: SseEphemeralQueue,
    pub heartbeat: Arc<SseHeartbeat>,
    pub kick: Kick,
    /// [`super::Lobby::auth_epoch`] read before the session's auth lookup: a revocation after it
    /// refuses the registration, which the lookup could not see.
    pub auth_epoch: u64,
}

pub(super) struct LiveConn {
    pub(super) id: ConnId,
    pub(super) session: SessionId,
    pub(super) kick: Kick,
    pub(super) presence: Presence,
    pub(super) tx: mpsc::Sender<SseFrame>,
    pub(super) ephemeral: SseEphemeralQueue,
    pub(super) heartbeat: Arc<SseHeartbeat>,
}

impl LiveConn {
    pub(super) fn from_sse(conn: SseConn, presence: Presence) -> Self {
        Self {
            id: conn.id,
            session: conn.session,
            kick: conn.kick,
            presence,
            tx: conn.tx,
            ephemeral: conn.ephemeral,
            heartbeat: conn.heartbeat,
        }
    }
}

fn presence_rank(p: Presence) -> u8 {
    match p {
        Presence::Offline => 0,
        Presence::Idle => 1,
        Presence::Online => 2,
        Presence::Dnd => 3,
    }
}

pub(super) fn aggregate_presence<'a>(
    presences: impl IntoIterator<Item = &'a Presence>,
) -> Presence {
    presences
        .into_iter()
        .copied()
        .max_by_key(|p| presence_rank(*p))
        .unwrap_or(Presence::Offline)
}

#[derive(Default)]
pub(super) struct ConnPool {
    by_user: HashMap<UserId, Vec<LiveConn>>,
}

impl ConnPool {
    pub(super) fn get(&self, user: &UserId, conn: ConnId) -> Option<&LiveConn> {
        self.by_user.get(user)?.iter().find(|c| c.id == conn)
    }

    pub(super) fn get_mut(&mut self, user: &UserId, conn: ConnId) -> Option<&mut LiveConn> {
        self.by_user
            .get_mut(user)?
            .iter_mut()
            .find(|c| c.id == conn)
    }

    /// Returns the connection only if it belongs to `(user, session)` and has not been kicked.
    pub(super) fn live_for_session(
        &self,
        user: &UserId,
        session: SessionId,
        conn: ConnId,
    ) -> Option<&LiveConn> {
        self.get(user, conn)
            .filter(|live| live.session == session && !live.kick.is_cancelled())
    }

    /// Mutable counterpart to [`Self::live_for_session`].
    pub(super) fn live_for_session_mut(
        &mut self,
        user: &UserId,
        session: SessionId,
        conn: ConnId,
    ) -> Option<&mut LiveConn> {
        self.get_mut(user, conn)
            .filter(|live| live.session == session && !live.kick.is_cancelled())
    }

    pub(super) fn insert(&mut self, user: UserId, live: LiveConn) {
        self.by_user.entry(user).or_default().push(live);
    }

    pub(super) fn remove(&mut self, user: &UserId, conn: ConnId) -> Option<LiveConn> {
        let list = self.by_user.get_mut(user)?;
        let pos = list.iter().position(|c| c.id == conn)?;
        let removed = list.remove(pos);
        if list.is_empty() {
            self.by_user.remove(user);
        }
        Some(removed)
    }

    pub(super) fn remove_user(&mut self, user: &UserId) -> Vec<LiveConn> {
        self.by_user.remove(user).unwrap_or_default()
    }

    /// The connection to evict before registering a new one for `(user, session)`: either an
    /// existing connection for the same session, or the oldest connection once at
    /// [`MAX_CONNS_PER_USER`].
    pub(super) fn eviction_target(
        &self,
        user: &UserId,
        session: SessionId,
    ) -> Option<(ConnId, bool)> {
        let list = self.by_user.get(user)?;
        if let Some(same) = list.iter().find(|c| c.session == session) {
            return Some((same.id, true));
        }
        if list.len() >= MAX_CONNS_PER_USER {
            return list.first().map(|c| (c.id, false));
        }
        None
    }

    pub(super) fn effective_presence(&self, user: &UserId) -> Presence {
        aggregate_presence(
            self.by_user
                .get(user)
                .into_iter()
                .flatten()
                .map(|c| &c.presence),
        )
    }

    pub(super) fn effective_presence_with(&self, user: &UserId, extra: Presence) -> Presence {
        aggregate_presence(
            self.by_user
                .get(user)
                .into_iter()
                .flatten()
                .map(|c| &c.presence)
                .chain(std::iter::once(&extra)),
        )
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = (&UserId, &LiveConn)> {
        self.by_user
            .iter()
            .flat_map(|(user, list)| list.iter().map(move |live| (user, live)))
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn len(&self) -> usize {
        self.by_user.values().map(Vec::len).sum()
    }
}
