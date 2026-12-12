//! The single-row `lobby_settings` table: the Lobby's owner and its icon.

use lobby_protocol::{BlobId, UnixMs, UserId};
use redb::WriteTransaction;

use super::{
    DbError,
    codec::ReadTx,
    schema::{LOBBY_SETTINGS, LobbySettingsRow, SETTINGS_KEY},
};

fn read_row(tx: &impl ReadTx) -> Result<LobbySettingsRow, DbError> {
    LOBBY_SETTINGS
        .get(tx, SETTINGS_KEY)?
        .ok_or_else(|| DbError::Corrupt("missing lobby_settings row".into()))
}

pub fn owner(tx: &impl ReadTx) -> Result<Option<UserId>, DbError> {
    Ok(read_row(tx)?.owner_id)
}

/// The first Member owns the Lobby they set up; a no-op once it has an owner.
pub fn set_first_owner(tx: &WriteTransaction, user: &UserId, now: UnixMs) -> Result<(), DbError> {
    let mut table = LOBBY_SETTINGS.open_write(tx)?;
    let mut row = LOBBY_SETTINGS
        .get_in(&table, SETTINGS_KEY)?
        .ok_or_else(|| DbError::Corrupt("missing lobby_settings row".into()))?;
    if row.owner_id.is_none() {
        row.owner_id = Some(user.clone());
        row.updated_at = now;
        LOBBY_SETTINGS.insert_in(&mut table, SETTINGS_KEY, &row)?;
    }
    Ok(())
}

pub fn transfer_owner(tx: &WriteTransaction, to: &UserId, now: UnixMs) -> Result<(), DbError> {
    let mut table = LOBBY_SETTINGS.open_write(tx)?;
    let mut row = LOBBY_SETTINGS
        .get_in(&table, SETTINGS_KEY)?
        .ok_or_else(|| DbError::Corrupt("missing lobby_settings row".into()))?;
    row.owner_id = Some(to.clone());
    row.updated_at = now;
    LOBBY_SETTINGS.insert_in(&mut table, SETTINGS_KEY, &row)?;
    Ok(())
}

pub fn icon(tx: &impl ReadTx) -> Result<Option<BlobId>, DbError> {
    Ok(read_row(tx)?.icon_blob_id)
}

pub fn set_icon(tx: &WriteTransaction, icon: Option<&BlobId>, now: UnixMs) -> Result<(), DbError> {
    let mut table = LOBBY_SETTINGS.open_write(tx)?;
    let mut row = LOBBY_SETTINGS
        .get_in(&table, SETTINGS_KEY)?
        .ok_or_else(|| DbError::Corrupt("missing lobby_settings row".into()))?;
    row.icon_blob_id = icon.cloned();
    row.updated_at = now;
    LOBBY_SETTINGS.insert_in(&mut table, SETTINGS_KEY, &row)?;
    Ok(())
}

pub fn default_avatar(tx: &impl ReadTx) -> Result<Option<BlobId>, DbError> {
    Ok(read_row(tx)?.default_avatar_blob_id)
}

pub fn set_default_avatar(
    tx: &WriteTransaction,
    blob: &BlobId,
    now: UnixMs,
) -> Result<(), DbError> {
    let mut table = LOBBY_SETTINGS.open_write(tx)?;
    let mut row = LOBBY_SETTINGS
        .get_in(&table, SETTINGS_KEY)?
        .ok_or_else(|| DbError::Corrupt("missing lobby_settings row".into()))?;
    row.default_avatar_blob_id = Some(blob.clone());
    row.updated_at = now;
    LOBBY_SETTINGS.insert_in(&mut table, SETTINGS_KEY, &row)?;
    Ok(())
}
