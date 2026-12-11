//! `sessions`: opaque token pairs stored as sha256 digests.

use lobby_protocol::{UnixMs, UserId};
use redb::{ReadableTable as _, WriteTransaction};

use super::{
    Db, DbError, codec,
    schema::{
        META_NEXT_SESSION_ID, SESSIONS, SESSIONS_BY_ACCESS, SESSIONS_BY_PREV_REFRESH,
        SESSIONS_BY_REFRESH, SESSIONS_BY_USER, SessionRow, USERS, bump_meta_u64,
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SessionId(pub u64);

/// The digests and expiries of a freshly minted pair; the tokens themselves never reach the DB.
#[derive(Debug, Clone, Copy)]
pub struct NewPair<'a> {
    pub access_hash: &'a [u8; 32],
    pub access_expires_at: UnixMs,
    pub refresh_hash: &'a [u8; 32],
    pub refresh_expires_at: UnixMs,
}

pub fn create(
    tx: &WriteTransaction,
    user: &UserId,
    pair: &NewPair<'_>,
    now: UnixMs,
) -> Result<SessionId, DbError> {
    let id = bump_meta_u64(tx, META_NEXT_SESSION_ID)?;
    let row = SessionRow {
        id,
        user_id: user.clone(),
        access_hash: *pair.access_hash,
        access_expires_at: pair.access_expires_at,
        refresh_hash: *pair.refresh_hash,
        refresh_expires_at: pair.refresh_expires_at,
        prev_refresh_hash: None,
        rotated_at: None,
        current_used_at: None,
        created_at: now,
        last_seen_at: now,
    };
    {
        let mut sessions = SESSIONS.open_write(tx)?;
        SESSIONS.insert_in(&mut sessions, id, &row)?;
    }
    {
        let mut by_access = tx.open_table(SESSIONS_BY_ACCESS)?;
        by_access.insert(&row.access_hash, id)?;
    }
    {
        let mut by_refresh = tx.open_table(SESSIONS_BY_REFRESH)?;
        by_refresh.insert(&row.refresh_hash, id)?;
    }
    {
        let mut by_user = tx.open_table(SESSIONS_BY_USER)?;
        by_user.insert((user.as_str(), id), ())?;
    }
    Ok(SessionId(id))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthRow {
    pub session: SessionId,
    pub user: UserId,
    pub access_expires_at: UnixMs,
    pub used: bool,
}

/// Looks a session up on a reader: every REST request and IDENTIFY.
pub fn by_access_hash(db: &Db, hash: &[u8; 32]) -> Result<Option<AuthRow>, DbError> {
    let tx = db.read()?;
    let by_access = tx.open_table(SESSIONS_BY_ACCESS)?;
    let Some(id) = by_access.get(hash)?.map(|v| v.value()) else {
        return Ok(None);
    };
    let Some(row) = SESSIONS.get_read(&tx, id)? else {
        return Ok(None);
    };
    let Some(user) = USERS.get_read(&tx, row.user_id.as_str())? else {
        return Ok(None);
    };
    if user.deactivated_at.is_some() {
        return Ok(None);
    }
    Ok(Some(AuthRow {
        session: SessionId(row.id),
        user: row.user_id,
        access_expires_at: row.access_expires_at,
        used: row.current_used_at.is_some(),
    }))
}

/// The first use of the current pair (at most once per rotation). From then on, presenting the
/// previous refresh token counts as reuse. The pair is named by its access token: a request that
/// was looked up before a rotation must not mark the pair that replaced its own.
pub fn mark_used(
    tx: &WriteTransaction,
    access_hash: &[u8; 32],
    now: UnixMs,
) -> Result<(), DbError> {
    let id = {
        let by_access = tx.open_table(SESSIONS_BY_ACCESS)?;
        by_access.get(access_hash)?.map(|v| v.value())
    };
    let Some(id) = id else {
        return Ok(());
    };
    let mut sessions = SESSIONS.open_write(tx)?;
    let Some(mut row) = SESSIONS.get_in(&sessions, id)? else {
        return Ok(());
    };
    if row.current_used_at.is_none() {
        row.current_used_at = Some(now);
        row.last_seen_at = now;
        SESSIONS.insert_in(&mut sessions, id, &row)?;
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refreshed {
    /// The current refresh token: the pair rotated.
    Rotated {
        session: SessionId,
        user: UserId,
    },
    /// The previous token while the current pair was never used: a lost response, reissued.
    Reissued {
        session: SessionId,
        user: UserId,
    },
    /// The previous token after the current pair was used: the session is deleted.
    ReuseDetected {
        session: SessionId,
        user: UserId,
    },
    /// The session's refresh expiry passed: the row is deleted.
    Expired,
    Unknown,
}

/// Rotates or reissues a session inside one write transaction.
pub fn refresh(
    tx: &WriteTransaction,
    presented: &[u8; 32],
    pair: &NewPair<'_>,
    now: UnixMs,
) -> Result<Refreshed, DbError> {
    let current_id = {
        let by_refresh = tx.open_table(SESSIONS_BY_REFRESH)?;
        by_refresh.get(presented)?.map(|v| v.value())
    };
    if let Some(id) = current_id {
        let Some(mut row) = ({
            let sessions = SESSIONS.open_write(tx)?;
            SESSIONS.get_in(&sessions, id)?
        }) else {
            return Ok(Refreshed::Unknown);
        };
        if row.refresh_expires_at <= now {
            delete_one(tx, SessionId(id))?;
            return Ok(Refreshed::Expired);
        }
        {
            let mut by_prev = tx.open_table(SESSIONS_BY_PREV_REFRESH)?;
            if let Some(old_prev) = &row.prev_refresh_hash {
                by_prev.remove(old_prev)?;
            }
            by_prev.insert(presented, id)?;
        }
        row.prev_refresh_hash = Some(*presented);
        row.rotated_at = Some(now);
        let user = row.user_id.clone();
        replace_session_pair(tx, id, &mut row, pair, now)?;
        return Ok(Refreshed::Rotated {
            session: SessionId(id),
            user,
        });
    }

    let prev_id = {
        let by_prev = tx.open_table(SESSIONS_BY_PREV_REFRESH)?;
        by_prev.get(presented)?.map(|v| v.value())
    };
    let Some(id) = prev_id else {
        return Ok(Refreshed::Unknown);
    };
    let Some(mut row) = ({
        let sessions = SESSIONS.open_write(tx)?;
        SESSIONS.get_in(&sessions, id)?
    }) else {
        return Ok(Refreshed::Unknown);
    };
    let session = SessionId(id);
    let user = row.user_id.clone();
    if row.refresh_expires_at <= now {
        delete_one(tx, session)?;
        return Ok(Refreshed::Expired);
    }
    if row.current_used_at.is_some() {
        delete_one(tx, session)?;
        return Ok(Refreshed::ReuseDetected { session, user });
    }
    // No time bound: nobody holds a used successor, so this is no weaker than not having rotated.
    // `prev_refresh_hash` and `rotated_at` stay as they are.
    replace_session_pair(tx, id, &mut row, pair, now)?;
    Ok(Refreshed::Reissued { session, user })
}

fn replace_session_pair(
    tx: &WriteTransaction,
    id: u64,
    row: &mut SessionRow,
    pair: &NewPair<'_>,
    now: UnixMs,
) -> Result<(), DbError> {
    {
        let mut by_access = tx.open_table(SESSIONS_BY_ACCESS)?;
        by_access.remove(&row.access_hash)?;
        by_access.insert(pair.access_hash, id)?;
    }
    {
        let mut by_refresh = tx.open_table(SESSIONS_BY_REFRESH)?;
        by_refresh.remove(&row.refresh_hash)?;
        by_refresh.insert(pair.refresh_hash, id)?;
    }
    row.access_hash = *pair.access_hash;
    row.access_expires_at = pair.access_expires_at;
    row.refresh_hash = *pair.refresh_hash;
    row.refresh_expires_at = pair.refresh_expires_at;
    row.current_used_at = None;
    row.last_seen_at = now;
    let mut sessions = SESSIONS.open_write(tx)?;
    SESSIONS.insert_in(&mut sessions, id, row)
}

pub fn delete_one(tx: &WriteTransaction, session: SessionId) -> Result<(), DbError> {
    let row = {
        let mut sessions = SESSIONS.open_write(tx)?;
        SESSIONS.remove_in(&mut sessions, session.0)?
    };
    let Some(row) = row else {
        return Ok(());
    };
    {
        let mut by_access = tx.open_table(SESSIONS_BY_ACCESS)?;
        by_access.remove(&row.access_hash)?;
    }
    {
        let mut by_refresh = tx.open_table(SESSIONS_BY_REFRESH)?;
        by_refresh.remove(&row.refresh_hash)?;
    }
    if let Some(prev) = &row.prev_refresh_hash {
        let mut by_prev = tx.open_table(SESSIONS_BY_PREV_REFRESH)?;
        by_prev.remove(prev)?;
    }
    {
        let mut by_user = tx.open_table(SESSIONS_BY_USER)?;
        by_user.remove((row.user_id.as_str(), session.0))?;
    }
    let _ = super::push::delete_for_session(tx, session)?;
    Ok(())
}

pub fn delete_all(tx: &WriteTransaction, user: &UserId) -> Result<u64, DbError> {
    let ids: Vec<u64> = {
        let by_user = tx.open_table(SESSIONS_BY_USER)?;
        let mut ids = Vec::new();
        for entry in by_user.range((user.as_str(), 0)..=(user.as_str(), u64::MAX))? {
            let (k, _) = entry?;
            ids.push(k.value().1);
        }
        ids
    };
    let count = ids.len() as u64;
    for id in ids {
        delete_one(tx, SessionId(id))?;
    }
    Ok(count)
}

pub fn delete_expired(tx: &WriteTransaction, now: UnixMs) -> Result<u64, DbError> {
    let limit = super::admission::CLEANUP_BATCH;
    let expired: Vec<u64> = {
        let sessions = SESSIONS.open_write(tx)?;
        let mut ids = Vec::new();
        for entry in sessions.iter()? {
            let (k, v) = entry?;
            let row: SessionRow = codec::decode(v.value())?;
            if row.refresh_expires_at < now {
                ids.push(k.value());
                if ids.len() >= limit {
                    break;
                }
            }
        }
        ids
    };
    let count = expired.len() as u64;
    for id in expired {
        delete_one(tx, SessionId(id))?;
    }
    Ok(count)
}
