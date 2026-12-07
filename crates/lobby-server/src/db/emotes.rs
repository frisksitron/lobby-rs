//! Lobby-wide 7TV emotes: stored by lowercase name so `:catJAM:` and `:catjam:` cannot collide
//! while preserving each emote's display casing.

use lobby_protocol::{Emote, EmoteAdd, EmoteName, UnixMs, UserId, limits};
use redb::{ReadableTable as _, ReadableTableMetadata as _, WriteTransaction};

use super::{
    Db, DbError, codec,
    schema::{EmoteRow, LOBBY_EMOTES},
    users,
};

impl From<EmoteRow> for Emote {
    fn from(r: EmoteRow) -> Self {
        Emote {
            name: r.name,
            seven_tv_id: r.seven_tv_id,
            width: r.width,
            height: r.height,
            animated: r.animated,
            added_by: r.added_by,
            created_at: r.created_at,
        }
    }
}

pub enum EmoteRefused {
    AuthorRemoved,
    NameTaken,
    TooManyEmotes,
    NotFound,
}

pub fn list(db: &Db) -> Result<Vec<Emote>, DbError> {
    let tx = db.read()?;
    let table = LOBBY_EMOTES.open_read(&tx)?;
    let mut out = Vec::new();
    for entry in table.iter()? {
        let (_, val) = entry?;
        let row: EmoteRow = codec::decode(val.value())?;
        out.push(Emote::from(row));
    }
    Ok(out)
}

pub fn add(
    tx: &WriteTransaction,
    actor: &UserId,
    add: EmoteAdd,
    now: UnixMs,
) -> Result<Result<Emote, EmoteRefused>, DbError> {
    if users::active_profile(tx, actor)?.is_none() {
        return Ok(Err(EmoteRefused::AuthorRemoved));
    }
    let name_lower = add.name.as_str().to_lowercase();
    let mut table = LOBBY_EMOTES.open_write(tx)?;
    if table.get(name_lower.as_str())?.is_some() {
        return Ok(Err(EmoteRefused::NameTaken));
    }
    if usize::try_from(table.len()?).unwrap_or(usize::MAX) >= limits::EMOTES_MAX {
        return Ok(Err(EmoteRefused::TooManyEmotes));
    }
    let row = EmoteRow {
        name: add.name,
        seven_tv_id: add.seven_tv_id,
        width: add.width,
        height: add.height,
        animated: add.animated,
        added_by: actor.clone(),
        created_at: now,
    };
    LOBBY_EMOTES.insert_in(&mut table, name_lower.as_str(), &row)?;
    Ok(Ok(Emote::from(row)))
}

pub fn remove(
    tx: &WriteTransaction,
    actor: &UserId,
    name: &EmoteName,
) -> Result<Result<EmoteName, EmoteRefused>, DbError> {
    if users::active_profile(tx, actor)?.is_none() {
        return Ok(Err(EmoteRefused::AuthorRemoved));
    }
    let name_lower = name.as_str().to_lowercase();
    let mut table = LOBBY_EMOTES.open_write(tx)?;
    let Some(removed) = LOBBY_EMOTES.remove_in(&mut table, name_lower.as_str())? else {
        return Ok(Err(EmoteRefused::NotFound));
    };
    Ok(Ok(removed.name))
}
