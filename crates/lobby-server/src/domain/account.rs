//! A Member's own account: their name and their sessions.

use lobby_protocol::{UnixMs, User, UserId, Username};
use tracing::info;

use super::{Authenticated, Domain, WriteError};
use crate::db::{DbError, push, sessions, users};

impl Domain {
    pub async fn rename(&self, me: UserId, username: Username) -> Result<User, WriteError> {
        self.run(move |w| {
            let now = UnixMs::now();
            let tx = w.db.write()?;
            let Some(mut profile) = users::active_profile(&tx, &me)? else {
                return Err(WriteError::Removed);
            };
            if profile.username == username {
                return Ok(profile.user());
            }
            if users::username_taken(&tx, &username, &me)? {
                return Err(WriteError::UsernameTaken);
            }
            users::rename(&tx, &me, &username, now)?;
            tx.commit().map_err(DbError::from)?;
            w.lobby.renamed(&me, &username);
            info!(user = %me, "renamed");
            profile.username = username;
            Ok(profile.user())
        })
        .await
    }

    pub async fn sign_out(&self, me: Authenticated, everywhere: bool) -> Result<(), WriteError> {
        self.run(move |w| {
            let tx = w.db.write()?;
            if everywhere {
                let gone = sessions::delete_all(&tx, &me.user)?;
                let _ = push::delete_for_user(&tx, &me.user)?;
                tx.commit().map_err(DbError::from)?;
                w.lobby.kick_user(&me.user);
                info!(user = %me.user, sessions = gone, "signed out everywhere");
            } else {
                sessions::delete_one(&tx, me.session)?;
                tx.commit().map_err(DbError::from)?;
                w.lobby.kick_session(me.session);
                info!(user = %me.user, session = me.session.0, "signed out");
            }
            Ok(())
        })
        .await
    }
}
