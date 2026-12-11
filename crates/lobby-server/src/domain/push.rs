//! Push subscriptions: register, update or remove a Member's device push endpoint.

use lobby_protocol::{NotificationLevel, UnixMs, UserId};
use tracing::debug;

use super::{Domain, WriteError};
use crate::db::{DbError, push, schema::PushSubscriptionRow, sessions::SessionId, users};

impl Domain {
    pub async fn upsert_push_subscription(
        &self,
        user: UserId,
        session: SessionId,
        device_id: String,
        endpoint: String,
        token: String,
        level: NotificationLevel,
    ) -> Result<(), WriteError> {
        self.run(move |w| {
            let tx = w.db.write()?;
            if users::active_profile(&tx, &user)?.is_none() {
                return Err(WriteError::Removed);
            }
            let row = PushSubscriptionRow {
                user_id: user.clone(),
                device_id: device_id.clone(),
                session_id: Some(session.0),
                endpoint,
                token,
                level,
                updated_at: UnixMs::now(),
            };
            push::upsert(&tx, &row)?;
            tx.commit().map_err(DbError::from)?;
            debug!(%user, device = %device_id, ?level, "push subscription saved");
            Ok(())
        })
        .await
    }

    pub async fn delete_push_subscription(
        &self,
        user: UserId,
        device_id: String,
    ) -> Result<(), WriteError> {
        self.run(move |w| {
            let tx = w.db.write()?;
            let removed = push::delete_device(&tx, &user, &device_id)?;
            if removed {
                tx.commit().map_err(DbError::from)?;
                debug!(%user, device = %device_id, "push subscription removed");
            }
            Ok(())
        })
        .await
    }

    pub async fn delete_stale_push_subscription(
        &self,
        user: UserId,
        device_id: String,
        token: String,
    ) -> Result<(), WriteError> {
        self.run(move |w| {
            let tx = w.db.write()?;
            let removed = push::delete_device_if_token(&tx, &user, &device_id, &token)?;
            if removed {
                tx.commit().map_err(DbError::from)?;
                debug!(%user, device = %device_id, "stale push subscription removed");
            }
            Ok(())
        })
        .await
    }
}
