//! Per-Member, per-device push subscriptions stored in `push_subscriptions`.

use lobby_protocol::{UnixMs, UserId, limits};
use redb::{ReadableTable as _, WriteTransaction};

use super::{
    DbError, codec,
    schema::{PUSH_SUBSCRIPTIONS, PushSubscriptionRow},
    sessions::SessionId,
};

/// Inserts or replaces `(row.user_id, row.device_id)`. If a Member already has
/// `PUSH_SUBSCRIPTIONS_PER_USER_MAX` other devices registered, the oldest one is evicted.
pub fn upsert(tx: &WriteTransaction, row: &PushSubscriptionRow) -> Result<(), DbError> {
    let user = &row.user_id;
    let device_id = row.device_id.as_str();
    let mut table = PUSH_SUBSCRIPTIONS.open_write(tx)?;
    let existing = PUSH_SUBSCRIPTIONS.get_in(&table, (user.as_str(), device_id))?;
    if existing.is_none() {
        let mut owned: Vec<(String, UnixMs)> = Vec::new();
        for entry in table.range((user.as_str(), "")..)? {
            let (k, v) = entry?;
            let (uid, dev) = k.value();
            if uid != user.as_str() {
                break;
            }
            let existing_row: PushSubscriptionRow = codec::decode(v.value())?;
            owned.push((dev.to_owned(), existing_row.updated_at));
        }
        if owned.len() >= limits::PUSH_SUBSCRIPTIONS_PER_USER_MAX {
            owned.sort_by_key(|(_, updated)| *updated);
            let drop_n = owned.len() + 1 - limits::PUSH_SUBSCRIPTIONS_PER_USER_MAX;
            for (old_dev, _) in owned.into_iter().take(drop_n) {
                table.remove((user.as_str(), old_dev.as_str()))?;
            }
        }
    }
    PUSH_SUBSCRIPTIONS.insert_in(&mut table, (user.as_str(), device_id), row)?;
    Ok(())
}

pub fn delete_device(
    tx: &WriteTransaction,
    user: &UserId,
    device_id: &str,
) -> Result<bool, DbError> {
    let mut table = PUSH_SUBSCRIPTIONS.open_write(tx)?;
    Ok(table.remove((user.as_str(), device_id))?.is_some())
}

/// Removes `(user, device_id)` only if its stored token still equals `expected_token`, so an
/// in-flight 410 Gone cannot wipe a freshly rotated token.
pub fn delete_device_if_token(
    tx: &WriteTransaction,
    user: &UserId,
    device_id: &str,
    expected_token: &str,
) -> Result<bool, DbError> {
    let mut table = PUSH_SUBSCRIPTIONS.open_write(tx)?;
    let Some(row) = PUSH_SUBSCRIPTIONS.get_in(&table, (user.as_str(), device_id))? else {
        return Ok(false);
    };
    if row.token != expected_token {
        return Ok(false);
    }
    Ok(table.remove((user.as_str(), device_id))?.is_some())
}

pub fn delete_for_user(tx: &WriteTransaction, user: &UserId) -> Result<u64, DbError> {
    let mut table = PUSH_SUBSCRIPTIONS.open_write(tx)?;
    let mut devices = Vec::new();
    for entry in table.range((user.as_str(), "")..)? {
        let (k, _) = entry?;
        let (uid, dev) = k.value();
        if uid != user.as_str() {
            break;
        }
        devices.push(dev.to_owned());
    }
    let mut removed = 0;
    for dev in devices {
        if table.remove((user.as_str(), dev.as_str()))?.is_some() {
            removed += 1;
        }
    }
    Ok(removed)
}

pub fn delete_for_session(tx: &WriteTransaction, session: SessionId) -> Result<u64, DbError> {
    let mut table = PUSH_SUBSCRIPTIONS.open_write(tx)?;
    let mut keys = Vec::new();
    for entry in table.iter()? {
        let (k, v) = entry?;
        let row: PushSubscriptionRow = codec::decode(v.value())?;
        if row.session_id == Some(session.0) {
            let (uid, dev) = k.value();
            keys.push((uid.to_owned(), dev.to_owned()));
        }
    }
    let mut removed = 0;
    for (uid, dev) in keys {
        if table.remove((uid.as_str(), dev.as_str()))?.is_some() {
            removed += 1;
        }
    }
    Ok(removed)
}

pub fn list_all_in_tx(tx: &WriteTransaction) -> Result<Vec<PushSubscriptionRow>, DbError> {
    let table = PUSH_SUBSCRIPTIONS.open_write(tx)?;
    let mut rows = Vec::new();
    for entry in table.iter()? {
        let (_, v) = entry?;
        rows.push(codec::decode(v.value())?);
    }
    Ok(rows)
}

#[cfg(feature = "test-support")]
pub fn count(db: &super::Db) -> Result<usize, DbError> {
    let tx = db.read()?;
    let table = PUSH_SUBSCRIPTIONS.open_read(&tx)?;
    let mut n = 0usize;
    for entry in table.iter()? {
        let _ = entry?;
        n += 1;
    }
    Ok(n)
}
