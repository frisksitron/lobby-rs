//! Active WebSocket connections per Member and multi-device presence aggregation.

use std::collections::HashMap;

use lobby_protocol::{Presence, UserId};
use tokio::sync::mpsc;

use super::{InkQueue, Kick};
use crate::{db::sessions::SessionId, tiers::ConnId};
use axum::extract::ws::Utf8Bytes;

/// Concurrent WebSocket connections one Member may hold at once across devices.
pub(super) const MAX_CONNS_PER_USER: usize = 16;

pub struct Conn {
    pub id: ConnId,
    pub session: SessionId,
    pub tx: mpsc::Sender<Utf8Bytes>,
    /// Ephemeral hints (`TYPING_START`): drops oldest when full, never kicks the connection.
    pub ephemeral: InkQueue,
    /// Ink only: it drops when full, so it never kicks the connection.
    pub ink: InkQueue,
    pub kick: Kick,
    /// [`super::Lobby::auth_epoch`] read before the session's auth lookup: a revocation after it
    /// refuses the registration, which the lookup could not see.
    pub auth_epoch: u64,
}

pub(super) struct LiveConn {
    pub(super) conn: Conn,
    pub(super) presence: Presence,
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
    pub(super) fn get(&self, user: &UserId, conn: ConnId) -> Option<&Conn> {
        self.by_user
            .get(user)?
            .iter()
            .find(|c| c.conn.id == conn)
            .map(|c| &c.conn)
    }

    pub(super) fn get_mut(&mut self, user: &UserId, conn: ConnId) -> Option<&mut LiveConn> {
        self.by_user
            .get_mut(user)?
            .iter_mut()
            .find(|c| c.conn.id == conn)
    }

    pub(super) fn insert(&mut self, user: UserId, conn: Conn, presence: Presence) {
        self.by_user
            .entry(user)
            .or_default()
            .push(LiveConn { conn, presence });
    }

    pub(super) fn remove(&mut self, user: &UserId, conn: ConnId) -> Option<LiveConn> {
        let list = self.by_user.get_mut(user)?;
        let pos = list.iter().position(|c| c.conn.id == conn)?;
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
    /// existing socket for the same session, or the oldest socket once at [`MAX_CONNS_PER_USER`].
    pub(super) fn eviction_target(
        &self,
        user: &UserId,
        session: SessionId,
    ) -> Option<(ConnId, bool)> {
        let list = self.by_user.get(user)?;
        if let Some(same) = list.iter().find(|c| c.conn.session == session) {
            return Some((same.conn.id, true));
        }
        if list.len() >= MAX_CONNS_PER_USER {
            return list.first().map(|c| (c.conn.id, false));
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

    pub(super) fn iter(&self) -> impl Iterator<Item = (&UserId, &Conn)> {
        self.by_user
            .iter()
            .flat_map(|(user, list)| list.iter().map(move |live| (user, &live.conn)))
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn len(&self) -> usize {
        self.by_user.values().map(Vec::len).sum()
    }
}
