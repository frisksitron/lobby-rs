//! The cleanup job's writes: one short batch each, so the Lobby's own writes interleave.

use lobby_protocol::UnixMs;

use super::{Domain, WriteError};
use crate::{
    blobs::BlobFiles,
    db::{DbError, admission, blobs, messages, sessions},
};

#[derive(Debug, Clone, Copy)]
pub enum Batch {
    MagicCodes,
    JoinTickets,
    JoinWaits,
    Sessions,
    /// Declined requests decided before this.
    Declined(UnixMs),
    /// Requests still waiting for a Vouch that were made before this.
    StalePending(UnixMs),
    /// Chat sync events older than `SYNC_DELTA_MAX`.
    ChatEvents,
}

impl Domain {
    /// Deletes up to one batch of what expired by `now`; how many rows went.
    pub async fn clean(&self, batch: Batch, now: UnixMs) -> Result<u64, WriteError> {
        self.run(move |w| {
            let tx = w.db.write()?;
            let n = match batch {
                Batch::MagicCodes => admission::delete_expired_codes(&tx, now)?,
                Batch::JoinTickets => admission::delete_expired_tickets(&tx, now)?,
                Batch::JoinWaits => admission::delete_expired_waits(&tx, now)?,
                Batch::Sessions => sessions::delete_expired(&tx, now)?,
                Batch::Declined(before) => admission::delete_old_declined(&tx, before)?,
                Batch::StalePending(before) => {
                    let gone = admission::delete_stale_pending(&tx, before)?;
                    tx.commit().map_err(DbError::from)?;
                    w.lobby.access_requests_expired(&gone, now);
                    return Ok(gone.len() as u64);
                }
                Batch::ChatEvents => messages::prune_events(&tx)?,
            };
            tx.commit().map_err(DbError::from)?;
            Ok(n)
        })
        .await
    }

    /// Deletes up to one batch of expired unclaimed uploads' rows and answers their files, for the
    /// caller to delete.
    pub async fn take_expired_uploads(&self, now: UnixMs) -> Result<Vec<BlobFiles>, WriteError> {
        self.run(move |w| {
            let tx = w.db.write()?;
            let files = blobs::take_expired(&tx, now)?;
            tx.commit().map_err(DbError::from)?;
            Ok(files)
        })
        .await
    }
}
