//! How the Lobby (or the connection itself) ends an SSE stream: a [`CloseReason`] and the
//! [`Kick`] that carries it to the stream task.

use std::sync::{Arc, OnceLock};

use lobby_protocol::generated::ClosedReason;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseReason {
    Shutdown,
    HeartbeatTimeout,
    AuthExpired,
    SessionRevoked,
    Removed,
    SlowConsumer,
    Replaced,
}

impl CloseReason {
    pub fn sse_reason(self) -> ClosedReason {
        match self {
            Self::Shutdown => ClosedReason::GoingAway,
            Self::SessionRevoked => ClosedReason::SessionRevoked,
            Self::Removed => ClosedReason::Removed,
            Self::Replaced => ClosedReason::Replaced,
            Self::SlowConsumer => ClosedReason::SlowConsumer,
            Self::AuthExpired => ClosedReason::AuthExpired,
            Self::HeartbeatTimeout => ClosedReason::HeartbeatTimeout,
        }
    }
}

/// The per-connection stop signal: a child of the conns-tier token (shutdown kicks every
/// connection with `going_away`) plus the first reason given.
#[derive(Clone)]
pub struct Kick {
    token: CancellationToken,
    reason: Arc<OnceLock<CloseReason>>,
}

impl Kick {
    pub fn child_of(parent: &CancellationToken) -> Self {
        Self {
            token: parent.child_token(),
            reason: Arc::default(),
        }
    }

    pub fn kick(&self, reason: CloseReason) {
        let _ = self.reason.set(reason);
        self.token.cancel();
    }

    /// A cancelled kick without a reason came from the parent: the server is shutting down.
    pub fn reason(&self) -> CloseReason {
        self.reason.get().copied().unwrap_or(CloseReason::Shutdown)
    }

    pub async fn kicked(&self) {
        self.token.cancelled().await;
    }

    pub fn is_cancelled(&self) -> bool {
        self.token.is_cancelled()
    }
}
