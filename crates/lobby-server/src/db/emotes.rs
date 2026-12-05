//! Lobby-wide 7TV emotes: stored by lowercase name so `:catJAM:` and `:catjam:` cannot collide
//! while preserving each emote's display casing.

use lobby_protocol::{Emote, EmoteAdd, EmoteName, SevenTvId, UnixMs, UserId, limits};
use sqlx::{FromRow, SqliteConnection};

use super::{Db, DbError, begin_immediate};

#[derive(FromRow)]
struct EmoteRow {
    name: String,
    seven_tv_id: String,
    width: i64,
    height: i64,
    animated: i64,
    added_by: String,
    created_at: i64,
}

impl EmoteRow {
    fn into_emote(self) -> Result<Emote, DbError> {
        let name: EmoteName = self
            .name
            .parse()
            .map_err(|e: lobby_protocol::ValueError| DbError::Corrupt(e.to_string()))?;
        let seven_tv_id: SevenTvId = self
            .seven_tv_id
            .parse()
            .map_err(|e: lobby_protocol::ValueError| DbError::Corrupt(e.to_string()))?;
        let width = u16::try_from(self.width)
            .map_err(|_| DbError::Corrupt(format!("bad emote width {}", self.width)))?;
        let height = u16::try_from(self.height)
            .map_err(|_| DbError::Corrupt(format!("bad emote height {}", self.height)))?;
        let added_by: UserId = self
            .added_by
            .parse()
            .map_err(|e: lobby_protocol::IdError| DbError::Corrupt(e.to_string()))?;
        Ok(Emote {
            name,
            seven_tv_id,
            width,
            height,
            animated: self.animated != 0,
            added_by,
            created_at: UnixMs(self.created_at),
        })
    }
}

pub enum EmoteRefused {
    AuthorRemoved,
    NameTaken,
    TooManyEmotes,
    NotFound,
}

pub async fn list(db: &Db) -> Result<Vec<Emote>, DbError> {
    let rows: Vec<EmoteRow> = sqlx::query_as(
        "SELECT name, seven_tv_id, width, height, animated, added_by, created_at
           FROM lobby_emotes
          ORDER BY name_lower ASC",
    )
    .fetch_all(db.readers())
    .await?;
    rows.into_iter().map(EmoteRow::into_emote).collect()
}

pub async fn add(
    writer: &mut SqliteConnection,
    actor: &UserId,
    add: EmoteAdd,
    now: UnixMs,
) -> Result<Result<Emote, EmoteRefused>, DbError> {
    let mut tx = begin_immediate(writer).await?;
    let active: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM users WHERE id = ? AND deactivated_at IS NULL")
            .bind(actor.as_str())
            .fetch_optional(&mut *tx)
            .await?;
    if active.is_none() {
        return Ok(Err(EmoteRefused::AuthorRemoved));
    }
    let name_lower = add.name.as_str().to_lowercase();
    let existing: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM lobby_emotes WHERE name_lower = ?")
            .bind(&name_lower)
            .fetch_optional(&mut *tx)
            .await?;
    if existing.is_some() {
        return Ok(Err(EmoteRefused::NameTaken));
    }
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM lobby_emotes")
        .fetch_one(&mut *tx)
        .await?;
    if usize::try_from(count).unwrap_or(usize::MAX) >= limits::EMOTES_MAX {
        return Ok(Err(EmoteRefused::TooManyEmotes));
    }
    sqlx::query(
        "INSERT INTO lobby_emotes
            (name_lower, name, seven_tv_id, width, height, animated, added_by, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&name_lower)
    .bind(add.name.as_str())
    .bind(add.seven_tv_id.as_str())
    .bind(i64::from(add.width))
    .bind(i64::from(add.height))
    .bind(i64::from(add.animated))
    .bind(actor.as_str())
    .bind(now.0)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Ok(Emote {
        name: add.name,
        seven_tv_id: add.seven_tv_id,
        width: add.width,
        height: add.height,
        animated: add.animated,
        added_by: actor.clone(),
        created_at: now,
    }))
}

pub async fn remove(
    writer: &mut SqliteConnection,
    actor: &UserId,
    name: &EmoteName,
) -> Result<Result<EmoteName, EmoteRefused>, DbError> {
    let mut tx = begin_immediate(writer).await?;
    let active: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM users WHERE id = ? AND deactivated_at IS NULL")
            .bind(actor.as_str())
            .fetch_optional(&mut *tx)
            .await?;
    if active.is_none() {
        return Ok(Err(EmoteRefused::AuthorRemoved));
    }
    let name_lower = name.as_str().to_lowercase();
    let stored: Option<String> =
        sqlx::query_scalar("SELECT name FROM lobby_emotes WHERE name_lower = ?")
            .bind(&name_lower)
            .fetch_optional(&mut *tx)
            .await?;
    let Some(stored) = stored else {
        return Ok(Err(EmoteRefused::NotFound));
    };
    sqlx::query("DELETE FROM lobby_emotes WHERE name_lower = ?")
        .bind(&name_lower)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    let stored_name: EmoteName = stored
        .parse()
        .map_err(|e: lobby_protocol::ValueError| DbError::Corrupt(e.to_string()))?;
    Ok(Ok(stored_name))
}
