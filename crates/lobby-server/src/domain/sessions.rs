//! Sessions: refresh rotation and the first use of a token pair.

use lobby_protocol::{SessionTokens, UnixMs, UserId};
use tracing::warn;

use super::{Domain, WriteError};
pub(crate) use crate::db::sessions::Refreshed;
use crate::{
    db::{
        DbError,
        sessions::{self, SessionId},
    },
    tokens::{Digest, Minted},
};

/// The session an access token belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Authenticated {
    pub session: SessionId,
    pub user: UserId,
    pub access_expires_at: UnixMs,
}

impl Domain {
    pub async fn refresh(
        &self,
        presented: Digest,
        minted: Minted,
    ) -> Result<(Refreshed, SessionTokens), WriteError> {
        self.run_at_front_door(move |w| {
            let now = UnixMs::now();
            let tx = w.db.write()?;
            let outcome = sessions::refresh(&tx, &presented, &minted.pair(), now)?;
            if !matches!(outcome, Refreshed::Unknown) {
                tx.commit().map_err(DbError::from)?;
            }
            if let Refreshed::ReuseDetected { session, user } = &outcome {
                warn!(%user, session = session.0, "refresh token reuse: session revoked");
                w.lobby.kick_session(*session);
            }
            Ok((outcome, minted.into_tokens()))
        })
        .await
    }

    pub async fn mark_used(&self, access: Digest) -> Result<(), WriteError> {
        self.run(move |w| {
            let tx = w.db.write()?;
            sessions::mark_used(&tx, &access, UnixMs::now())?;
            tx.commit().map_err(DbError::from)?;
            Ok(())
        })
        .await
    }
}
