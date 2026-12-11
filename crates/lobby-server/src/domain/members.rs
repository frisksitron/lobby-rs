//! Who is a Member. Any Member Vouches for or Declines an Ask to Join; only the owner removes a
//! Member or hands ownership on; every Member but the owner may leave. Each acting Member is
//! checked again inside the transaction: a removal may have committed while they waited.

use lobby_protocol::{AccessRequestId, UnixMs, UserId};
use redb::WriteTransaction;
use tracing::info;

use super::{Domain, WriteError};
use crate::{
    db::{DbError, admission, push, sessions, settings, users},
    lobby::Lobby,
};

impl Domain {
    pub async fn vouch(&self, me: UserId, id: AccessRequestId) -> Result<(), WriteError> {
        self.run(move |w| {
            let now = UnixMs::now();
            let tx = w.db.write()?;
            if users::active_profile(&tx, &me)?.is_none() {
                return Err(WriteError::Removed);
            }
            let Some(request) = admission::pending_request(&tx, &id)? else {
                return Err(WriteError::RequestNotFound);
            };
            if let Some(taken) = users::taken(&tx, &request.username, &request.email, Some(&id))? {
                return Err(taken.into());
            }
            let returning = users::removed_by_email(&tx, &request.email)?;
            let profile = match &returning {
                Some(user) => users::reactivate(&tx, user, &request.username, now)?,
                None => users::insert(&tx, &request.username, &request.email, now)?,
            };
            admission::mark_vouched(&tx, &id, &me, &profile.id, now)?;
            tx.commit().map_err(DbError::from)?;
            info!(request = id.as_str(), by = %me, user = %profile.id,
                returning = returning.is_some(), "vouched in");
            w.lobby.vouched_in(&id, &me, now, profile);
            Ok(())
        })
        .await
    }

    pub async fn decline(&self, me: UserId, id: AccessRequestId) -> Result<(), WriteError> {
        self.run(move |w| {
            let now = UnixMs::now();
            let tx = w.db.write()?;
            if users::active_profile(&tx, &me)?.is_none() {
                return Err(WriteError::Removed);
            }
            if !admission::mark_declined(&tx, &id, &me, now)? {
                return Err(WriteError::RequestNotFound);
            }
            tx.commit().map_err(DbError::from)?;
            info!(request = id.as_str(), by = %me, "declined");
            w.lobby.access_request_declined(&id, &me, now);
            Ok(())
        })
        .await
    }

    pub async fn remove_member(&self, me: UserId, user: UserId) -> Result<(), WriteError> {
        self.run(move |w| {
            let tx = w.db.write()?;
            if settings::owner(&tx)?.as_ref() != Some(&me) {
                return Err(WriteError::NotOwner);
            }
            if user == me {
                return Err(WriteError::CannotRemoveOwner);
            }
            let (ended, disconnected) = end_membership(&w.lobby, tx, &user)?;
            info!(%user, by = %me, sessions = ended, disconnected, "member removed");
            Ok(())
        })
        .await
    }

    pub async fn leave(&self, me: UserId) -> Result<(), WriteError> {
        self.run(move |w| {
            let tx = w.db.write()?;
            if settings::owner(&tx)?.as_ref() == Some(&me) {
                return Err(WriteError::OwnerCannotLeave);
            }
            let (ended, disconnected) = end_membership(&w.lobby, tx, &me)?;
            info!(user = %me, sessions = ended, disconnected, "member left");
            Ok(())
        })
        .await
    }

    pub async fn transfer_owner(&self, me: UserId, to: UserId) -> Result<(), WriteError> {
        self.run(move |w| {
            let now = UnixMs::now();
            let tx = w.db.write()?;
            if settings::owner(&tx)?.as_ref() != Some(&me) {
                return Err(WriteError::NotOwner);
            }
            if to == me {
                return Ok(());
            }
            if users::active_profile(&tx, &to)?.is_none() {
                return Err(WriteError::NotAMember);
            }
            settings::transfer_owner(&tx, &to, now)?;
            tx.commit().map_err(DbError::from)?;
            w.lobby.owner_changed(&to);
            info!(from = %me, to = %to, "ownership transferred");
            Ok(())
        })
        .await
    }
}

fn end_membership(
    lobby: &Lobby,
    tx: WriteTransaction,
    user: &UserId,
) -> Result<(u64, bool), WriteError> {
    let now = UnixMs::now();
    if !users::deactivate(&tx, user, now)? {
        return Err(WriteError::NotAMember);
    }
    let ended = sessions::delete_all(&tx, user)?;
    let _ = push::delete_for_user(&tx, user)?;
    admission::delete_waits_for(&tx, user)?;
    tx.commit().map_err(DbError::from)?;
    Ok((ended, lobby.member_removed(user)))
}
