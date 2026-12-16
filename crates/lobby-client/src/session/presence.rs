//! This client's presence: Do Not Disturb and idle, re-sent whenever the desired presence
//! differs from what this connection last reported.

use std::time::{Duration, Instant};

use lobby_protocol::Presence;
use tracing::{info, warn};

use super::{Command, Session};
use crate::{
    ApiError, Phase,
    connection::{CmdId, ConnCommand},
};

/// A refused `PRESENCE_SET` is retried after the server's `retryAfterMs`, but never later than
/// this.
pub(super) const PRESENCE_RETRY_MAX: Duration = Duration::from_secs(10);

impl Session {
    pub fn desired_presence(&self) -> Presence {
        if self.dnd {
            Presence::Dnd
        } else if self.idle {
            Presence::Idle
        } else {
            Presence::Online
        }
    }

    pub(super) fn set_dnd(&mut self, on: bool, now: Instant) {
        if self.dnd != on {
            info!(dnd = on, "presence choice");
        }
        self.dnd = on;
        self.sync_presence(now);
    }

    pub fn dnd(&self) -> bool {
        self.dnd
    }

    pub fn idle(&self) -> bool {
        self.idle
    }

    pub(super) fn set_idle(&mut self, idle: bool, now: Instant) {
        if self.idle != idle {
            info!(idle, "idle changed");
        }
        self.idle = idle;
        self.sync_presence(now);
    }

    pub(super) fn init_presence_reported(&mut self, now: Instant) {
        self.presence_reported = self
            .conn
            .identified_presence()
            .or_else(|| self.state.me_presence());
        self.sync_presence(now);
    }

    pub(super) fn sync_presence(&mut self, now: Instant) {
        let desired = self.desired_presence();
        // The next IDENTIFY says it in any case.
        self.conn.set_wanted_presence(desired);
        if self.state.phase != Phase::Connected || self.presence_retry_at.is_some() {
            return;
        }
        let Some(reported) = self.presence_reported else {
            return;
        };
        let on_its_way = self.presence_sent.as_ref().map(|(_, p)| *p);
        if reported == desired || on_its_way == Some(desired) {
            return;
        }
        match self.command(ConnCommand::PresenceSet(desired), Command::PresenceSet, now) {
            Ok(id) => {
                info!(presence = ?desired, "presence set");
                self.presence_sent = Some((id, desired));
            }
            Err(e) => warn!(error = %e, "could not send PUT /presence"),
        }
    }

    pub(super) fn forget_presence_sent(&mut self, id: CmdId) {
        if self.presence_sent.as_ref().is_some_and(|(r, _)| *r == id) {
            self.presence_sent = None;
        }
    }

    /// Records the accepted presence for this connection; if the wish changed meanwhile, sends it
    /// now.
    pub(super) fn presence_acked(&mut self, id: CmdId, now: Instant) {
        if let Some((_, sent)) = self.presence_sent.as_ref().filter(|(r, _)| *r == id) {
            self.presence_reported = Some(*sent);
        }
        self.forget_presence_sent(id);
        self.sync_presence(now);
    }

    pub(super) fn presence_refused(&mut self, id: CmdId, e: &ApiError, now: Instant) {
        warn!(error = %e, "presence refused");
        self.forget_presence_sent(id);
        self.presence_retry_at = e.retry_after.map(|d| now + d.min(PRESENCE_RETRY_MAX));
    }
}
