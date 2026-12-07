//! Lobby-wide 7TV emotes: any active Member can add or remove them, and every connected Member
//! hears the change immediately.

use lobby_protocol::{Emote, EmoteAdd, EmoteName, UnixMs, UserId};
use tracing::info;

use super::{Domain, WriteError};
use crate::db::{
    DbError,
    emotes::{self, EmoteRefused},
};

impl From<EmoteRefused> for WriteError {
    fn from(no: EmoteRefused) -> Self {
        match no {
            EmoteRefused::AuthorRemoved => Self::Removed,
            EmoteRefused::NameTaken => Self::EmoteNameTaken,
            EmoteRefused::TooManyEmotes => Self::TooManyEmotes,
            EmoteRefused::NotFound => Self::EmoteNotFound,
        }
    }
}

impl Domain {
    pub async fn add_emote(&self, actor: UserId, add: EmoteAdd) -> Result<Emote, WriteError> {
        self.run(move |w| {
            let tx = w.db.write()?;
            let emote = emotes::add(&tx, &actor, add, UnixMs::now())??;
            tx.commit().map_err(DbError::from)?;
            w.lobby.upsert_emote(emote.clone());
            info!(user = %actor, emote = %emote.name, seven_tv = %emote.seven_tv_id, "emote added");
            Ok(emote)
        })
        .await
    }

    pub async fn remove_emote(&self, actor: UserId, name: EmoteName) -> Result<(), WriteError> {
        self.run(move |w| {
            let tx = w.db.write()?;
            let removed = emotes::remove(&tx, &actor, &name)??;
            tx.commit().map_err(DbError::from)?;
            w.lobby.remove_emote(&removed);
            info!(user = %actor, emote = %removed, "emote removed");
            Ok(())
        })
        .await
    }
}
