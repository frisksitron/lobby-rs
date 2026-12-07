//! `magic_codes`, `join_tickets`, `access_requests`, and `join_waits`.

use std::collections::HashSet;

use lobby_protocol::{AccessRequest, AccessRequestId, Email, UnixMs, UserId, Username};
use redb::{ReadableTable as _, WriteTransaction};

use super::{
    Db, DbError,
    codec::{self, ReadTx, TypedTable},
    schema::{
        ACCESS_REQUESTS, AccessRequestRow, JOIN_TICKETS, JOIN_WAITS, JoinTicketRow, JoinWaitRow,
        MAGIC_CODES, MagicCodeRow, PENDING_REQ_BY_EMAIL, PENDING_REQ_BY_USERNAME, RequestStatus,
    },
};

pub const CLEANUP_BATCH: usize = 500;

pub fn insert_code(
    tx: &WriteTransaction,
    challenge_hash: &[u8; 32],
    email: &Email,
    code_hash: &[u8; 32],
    expires_at: UnixMs,
    now: UnixMs,
) -> Result<(), DbError> {
    let mut table = MAGIC_CODES.open_write(tx)?;
    MAGIC_CODES.insert_in(
        &mut table,
        challenge_hash,
        &MagicCodeRow {
            email: email.clone(),
            code_hash: *code_hash,
            attempts: 0,
            expires_at,
            used_at: None,
            created_at: now,
        },
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeRow {
    pub email: Email,
    pub code_hash: [u8; 32],
    pub expires_at: UnixMs,
}

/// The unused code of a challenge.
pub fn challenged_code(
    tx: &WriteTransaction,
    challenge_hash: &[u8; 32],
) -> Result<Option<CodeRow>, DbError> {
    let table = MAGIC_CODES.open_write(tx)?;
    let Some(row) = MAGIC_CODES.get_in(&table, challenge_hash)? else {
        return Ok(None);
    };
    if row.used_at.is_some() {
        return Ok(None);
    }
    Ok(Some(CodeRow {
        email: row.email,
        code_hash: row.code_hash,
        expires_at: row.expires_at,
    }))
}

/// Counts an attempt before the code is compared.
pub fn count_attempt(tx: &WriteTransaction, challenge_hash: &[u8; 32]) -> Result<bool, DbError> {
    let mut table = MAGIC_CODES.open_write(tx)?;
    let Some(mut row) = MAGIC_CODES.get_in(&table, challenge_hash)? else {
        return Ok(false);
    };
    if row.attempts >= lobby_protocol::limits::MAGIC_CODE_ATTEMPTS {
        return Ok(false);
    }
    row.attempts += 1;
    MAGIC_CODES.insert_in(&mut table, challenge_hash, &row)?;
    Ok(true)
}

pub fn use_code(
    tx: &WriteTransaction,
    challenge_hash: &[u8; 32],
    now: UnixMs,
) -> Result<(), DbError> {
    let mut table = MAGIC_CODES.open_write(tx)?;
    let Some(mut row) = MAGIC_CODES.get_in(&table, challenge_hash)? else {
        return Ok(());
    };
    if row.used_at.is_none() {
        row.used_at = Some(now);
        MAGIC_CODES.insert_in(&mut table, challenge_hash, &row)?;
    }
    Ok(())
}

pub fn insert_ticket(
    tx: &WriteTransaction,
    email: &Email,
    token_hash: &[u8; 32],
    expires_at: UnixMs,
    now: UnixMs,
) -> Result<(), DbError> {
    let mut table = JOIN_TICKETS.open_write(tx)?;
    JOIN_TICKETS.insert_in(
        &mut table,
        token_hash,
        &JoinTicketRow {
            email: email.clone(),
            expires_at,
            used_at: None,
            created_at: now,
        },
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TicketRefused {
    Invalid,
    Expired,
}

/// Spends a ticket inside the caller's transaction (aborting keeps it usable).
pub fn consume_ticket(
    tx: &WriteTransaction,
    token_hash: &[u8; 32],
    now: UnixMs,
) -> Result<Result<Email, TicketRefused>, DbError> {
    let mut table = JOIN_TICKETS.open_write(tx)?;
    let Some(mut row) = JOIN_TICKETS.get_in(&table, token_hash)? else {
        return Ok(Err(TicketRefused::Invalid));
    };
    if row.used_at.is_some() {
        return Ok(Err(TicketRefused::Invalid));
    }
    if row.expires_at <= now {
        return Ok(Err(TicketRefused::Expired));
    }
    row.used_at = Some(now);
    let email = row.email.clone();
    JOIN_TICKETS.insert_in(&mut table, token_hash, &row)?;
    Ok(Ok(email))
}

impl From<&AccessRequestRow> for AccessRequest {
    fn from(r: &AccessRequestRow) -> Self {
        AccessRequest {
            id: r.id.clone(),
            username: r.username.clone(),
            requester_label: r.email.as_str().to_owned(),
            created_at: r.created_at,
        }
    }
}

pub fn pending(db: &Db) -> Result<Vec<AccessRequest>, DbError> {
    let tx = db.read()?;
    let table = ACCESS_REQUESTS.open_read(&tx)?;
    let mut out = Vec::new();
    for entry in table.iter()? {
        let (_, val) = entry?;
        let row: AccessRequestRow = codec::decode(val.value())?;
        if row.status == RequestStatus::Pending {
            out.push(AccessRequest::from(&row));
        }
    }
    out.sort_by(|a, b| {
        AccessRequest::list_order(a.created_at, &a.id)
            .cmp(&AccessRequest::list_order(b.created_at, &b.id))
    });
    Ok(out)
}

pub fn pending_for_email(
    tx: &WriteTransaction,
    email: &Email,
) -> Result<Option<AccessRequestId>, DbError> {
    let idx = tx.open_table(PENDING_REQ_BY_EMAIL)?;
    let Some(id) = idx.get(email.as_str())? else {
        return Ok(None);
    };
    id.value()
        .parse()
        .map(Some)
        .map_err(|e: lobby_protocol::IdError| DbError::Corrupt(e.to_string()))
}

/// The most recent declined request for `email`. It lasts until the cleanup job drops it, so a
/// Decline holds for `jobs::DECLINED_RETENTION`.
pub fn declined_for_email(
    tx: &WriteTransaction,
    email: &Email,
) -> Result<Option<AccessRequestId>, DbError> {
    let table = ACCESS_REQUESTS.open_write(tx)?;
    let mut best: Option<(UnixMs, AccessRequestId)> = None;
    for entry in table.iter()? {
        let (_, val) = entry?;
        let row: AccessRequestRow = codec::decode(val.value())?;
        if row.status == RequestStatus::Declined
            && &row.email == email
            && best.as_ref().is_none_or(|(at, _)| row.created_at > *at)
        {
            best = Some((row.created_at, row.id));
        }
    }
    Ok(best.map(|(_, id)| id))
}

/// How many requests wait for a Vouch: in all, from one client site, and for one mailbox.
#[derive(Debug, Default)]
pub struct PendingCounts {
    pub total: i64,
    pub from_site: i64,
    pub for_mailbox: i64,
}

pub fn pending_counts(
    tx: &WriteTransaction,
    site: &str,
    email: &Email,
) -> Result<PendingCounts, DbError> {
    let mailbox = email.without_tag();
    let table = ACCESS_REQUESTS.open_write(tx)?;
    let mut counts = PendingCounts::default();
    for entry in table.iter()? {
        let (_, val) = entry?;
        let row: AccessRequestRow = codec::decode(val.value())?;
        if row.status == RequestStatus::Pending {
            counts.total += 1;
            if row.site == site {
                counts.from_site += 1;
            }
            if row.mailbox == mailbox.as_str() {
                counts.for_mailbox += 1;
            }
        }
    }
    Ok(counts)
}

pub fn insert_wait(
    tx: &WriteTransaction,
    request: &AccessRequestId,
    token_hash: &[u8; 32],
    expires_at: UnixMs,
    now: UnixMs,
) -> Result<(), DbError> {
    let mut table = JOIN_WAITS.open_write(tx)?;
    JOIN_WAITS.insert_in(
        &mut table,
        token_hash,
        &JoinWaitRow {
            request_id: request.clone(),
            expires_at,
            used_at: None,
            created_at: now,
        },
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WaitState {
    Pending,
    VouchedIn { user: UserId },
    Declined,
}

fn eval_wait(
    wait: &JoinWaitRow,
    req: &AccessRequestRow,
    now: UnixMs,
) -> Result<Option<WaitState>, DbError> {
    if wait.used_at.is_some() || wait.expires_at <= now {
        return Ok(None);
    }
    match (req.status, &req.approved_user_id) {
        (RequestStatus::Pending, _) => Ok(Some(WaitState::Pending)),
        (RequestStatus::VouchedIn, Some(user)) => {
            Ok(Some(WaitState::VouchedIn { user: user.clone() }))
        }
        (RequestStatus::Declined, _) => Ok(Some(WaitState::Declined)),
        (RequestStatus::VouchedIn, None) => Err(DbError::Corrupt(
            "vouched request missing approved_user_id".into(),
        )),
    }
}

pub fn wait_state(
    tx: &impl ReadTx,
    token_hash: &[u8; 32],
    now: UnixMs,
) -> Result<Option<WaitState>, DbError> {
    let Some(wait) = JOIN_WAITS.get(tx, token_hash)? else {
        return Ok(None);
    };
    let Some(req) = ACCESS_REQUESTS.get(tx, wait.request_id.as_str())? else {
        return Ok(None);
    };
    eval_wait(&wait, &req, now)
}

pub fn use_wait(tx: &WriteTransaction, token_hash: &[u8; 32], now: UnixMs) -> Result<(), DbError> {
    let mut table = JOIN_WAITS.open_write(tx)?;
    let Some(mut row) = JOIN_WAITS.get_in(&table, token_hash)? else {
        return Ok(());
    };
    if row.used_at.is_none() {
        row.used_at = Some(now);
        JOIN_WAITS.insert_in(&mut table, token_hash, &row)?;
    }
    Ok(())
}

pub fn delete_waits_for(tx: &WriteTransaction, user: &UserId) -> Result<u64, DbError> {
    let req_ids: HashSet<AccessRequestId> = {
        let reqs = ACCESS_REQUESTS.open_write(tx)?;
        let mut set = HashSet::new();
        for entry in reqs.iter()? {
            let (_, val) = entry?;
            let row: AccessRequestRow = codec::decode(val.value())?;
            if row.approved_user_id.as_ref() == Some(user) {
                set.insert(row.id);
            }
        }
        set
    };
    if req_ids.is_empty() {
        return Ok(0);
    }
    delete_waits_for_requests(tx, &req_ids)
}

fn delete_waits_for_requests(
    tx: &WriteTransaction,
    req_ids: &HashSet<AccessRequestId>,
) -> Result<u64, DbError> {
    let mut table = JOIN_WAITS.open_write(tx)?;
    let mut keys = Vec::new();
    for entry in table.iter()? {
        let (k, v) = entry?;
        let row: JoinWaitRow = codec::decode(v.value())?;
        if req_ids.contains(&row.request_id) {
            keys.push(*k.value());
        }
    }
    let count = keys.len() as u64;
    for k in keys {
        table.remove(&k)?;
    }
    Ok(count)
}

pub fn insert_request(
    tx: &WriteTransaction,
    username: &Username,
    email: &Email,
    site: &str,
    now: UnixMs,
) -> Result<AccessRequest, DbError> {
    let id = AccessRequestId::random();
    let name_lower = username.as_str().to_lowercase();
    {
        let mut by_email = tx.open_table(PENDING_REQ_BY_EMAIL)?;
        if by_email.get(email.as_str())?.is_some() {
            return Err(DbError::Conflict("access_requests.email".into()));
        }
        by_email.insert(email.as_str(), id.as_str())?;
    }
    {
        let mut by_name = tx.open_table(PENDING_REQ_BY_USERNAME)?;
        if by_name.get(name_lower.as_str())?.is_some() {
            return Err(DbError::Conflict("access_requests.username".into()));
        }
        by_name.insert(name_lower.as_str(), id.as_str())?;
    }
    let row = AccessRequestRow {
        id: id.clone(),
        username: username.clone(),
        email: email.clone(),
        status: RequestStatus::Pending,
        handled_at: None,
        handled_by_user_id: None,
        approved_user_id: None,
        created_at: now,
        updated_at: now,
        site: site.to_owned(),
        mailbox: email.without_tag().as_str().to_owned(),
    };
    let mut table = ACCESS_REQUESTS.open_write(tx)?;
    ACCESS_REQUESTS.insert_in(&mut table, id.as_str(), &row)?;
    Ok(AccessRequest::from(&row))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingRequest {
    pub username: Username,
    pub email: Email,
}

pub fn pending_request(
    tx: &WriteTransaction,
    id: &AccessRequestId,
) -> Result<Option<PendingRequest>, DbError> {
    let table = ACCESS_REQUESTS.open_write(tx)?;
    let Some(row) = ACCESS_REQUESTS.get_in(&table, id.as_str())? else {
        return Ok(None);
    };
    if row.status != RequestStatus::Pending {
        return Ok(None);
    }
    Ok(Some(PendingRequest {
        username: row.username,
        email: row.email,
    }))
}

fn drop_pending_indexes(tx: &WriteTransaction, row: &AccessRequestRow) -> Result<(), DbError> {
    {
        let mut by_email = tx.open_table(PENDING_REQ_BY_EMAIL)?;
        by_email.remove(row.email.as_str())?;
    }
    {
        let mut by_name = tx.open_table(PENDING_REQ_BY_USERNAME)?;
        by_name.remove(row.username.as_str().to_lowercase().as_str())?;
    }
    Ok(())
}

pub fn mark_vouched(
    tx: &WriteTransaction,
    id: &AccessRequestId,
    by: &UserId,
    user: &UserId,
    now: UnixMs,
) -> Result<(), DbError> {
    let row = {
        let mut table = ACCESS_REQUESTS.open_write(tx)?;
        let Some(mut row) = ACCESS_REQUESTS.get_in(&table, id.as_str())? else {
            return Ok(());
        };
        if row.status != RequestStatus::Pending {
            return Ok(());
        }
        row.status = RequestStatus::VouchedIn;
        row.handled_at = Some(now);
        row.handled_by_user_id = Some(by.clone());
        row.approved_user_id = Some(user.clone());
        row.updated_at = now;
        ACCESS_REQUESTS.insert_in(&mut table, id.as_str(), &row)?;
        row
    };
    drop_pending_indexes(tx, &row)
}

pub fn mark_declined(
    tx: &WriteTransaction,
    id: &AccessRequestId,
    by: &UserId,
    now: UnixMs,
) -> Result<bool, DbError> {
    let row = {
        let mut table = ACCESS_REQUESTS.open_write(tx)?;
        let Some(mut row) = ACCESS_REQUESTS.get_in(&table, id.as_str())? else {
            return Ok(false);
        };
        if row.status != RequestStatus::Pending {
            return Ok(false);
        }
        row.status = RequestStatus::Declined;
        row.handled_at = Some(now);
        row.handled_by_user_id = Some(by.clone());
        row.updated_at = now;
        ACCESS_REQUESTS.insert_in(&mut table, id.as_str(), &row)?;
        row
    };
    drop_pending_indexes(tx, &row)?;
    Ok(true)
}

// Cleanup: each call is one short batch; the caller loops until it returns 0.

fn delete_expired_hashed<V: serde::de::DeserializeOwned>(
    tx: &WriteTransaction,
    def: TypedTable<&'static [u8; 32], V>,
    now: UnixMs,
    expires_at: impl Fn(&V) -> UnixMs,
) -> Result<u64, DbError> {
    let mut table = def.open_write(tx)?;
    let mut keys = Vec::new();
    for entry in table.iter()? {
        let (k, v) = entry?;
        let row: V = codec::decode(v.value())?;
        if expires_at(&row) < now {
            keys.push(*k.value());
            if keys.len() >= CLEANUP_BATCH {
                break;
            }
        }
    }
    let count = keys.len() as u64;
    for k in keys {
        table.remove(&k)?;
    }
    Ok(count)
}

pub fn delete_expired_codes(tx: &WriteTransaction, now: UnixMs) -> Result<u64, DbError> {
    delete_expired_hashed(tx, MAGIC_CODES, now, |r| r.expires_at)
}

pub fn delete_expired_tickets(tx: &WriteTransaction, now: UnixMs) -> Result<u64, DbError> {
    delete_expired_hashed(tx, JOIN_TICKETS, now, |r| r.expires_at)
}

pub fn delete_expired_waits(tx: &WriteTransaction, now: UnixMs) -> Result<u64, DbError> {
    delete_expired_hashed(tx, JOIN_WAITS, now, |r| r.expires_at)
}

#[cfg(feature = "test-support")]
pub fn expire_all_tickets_for_test(tx: &WriteTransaction) -> Result<(), DbError> {
    let mut table = JOIN_TICKETS.open_write(tx)?;
    let rows: Vec<([u8; 32], JoinTicketRow)> = table
        .iter()?
        .map(|e| {
            let (k, v) = e?;
            let row: JoinTicketRow = codec::decode(v.value())?;
            Ok::<_, DbError>((*k.value(), row))
        })
        .collect::<Result<_, _>>()?;
    for (k, mut row) in rows {
        if row.used_at.is_none() {
            row.expires_at = UnixMs(1);
            JOIN_TICKETS.insert_in(&mut table, &k, &row)?;
        }
    }
    Ok(())
}

/// Deletes up to one batch of requests that have waited since before `before`, and answers their
/// ids. Their wait tokens and pending indexes go with them.
pub fn delete_stale_pending(
    tx: &WriteTransaction,
    before: UnixMs,
) -> Result<Vec<AccessRequestId>, DbError> {
    let stale: Vec<AccessRequestRow> = {
        let table = ACCESS_REQUESTS.open_write(tx)?;
        let mut rows = Vec::new();
        for entry in table.iter()? {
            let (_, v) = entry?;
            let row: AccessRequestRow = codec::decode(v.value())?;
            if row.status == RequestStatus::Pending && row.created_at < before {
                rows.push(row);
                if rows.len() >= CLEANUP_BATCH {
                    break;
                }
            }
        }
        rows
    };
    if stale.is_empty() {
        return Ok(Vec::new());
    }
    let id_set: HashSet<AccessRequestId> = stale.iter().map(|r| r.id.clone()).collect();
    delete_waits_for_requests(tx, &id_set)?;
    let mut ids = Vec::with_capacity(stale.len());
    for row in &stale {
        drop_pending_indexes(tx, row)?;
        ids.push(row.id.clone());
    }
    let mut table = ACCESS_REQUESTS.open_write(tx)?;
    for id in &ids {
        table.remove(id.as_str())?;
    }
    Ok(ids)
}

pub fn delete_old_declined(tx: &WriteTransaction, before: UnixMs) -> Result<u64, DbError> {
    let old_ids: Vec<AccessRequestId> = {
        let table = ACCESS_REQUESTS.open_write(tx)?;
        let mut ids = Vec::new();
        for entry in table.iter()? {
            let (_, v) = entry?;
            let row: AccessRequestRow = codec::decode(v.value())?;
            if row.status == RequestStatus::Declined && row.handled_at.is_some_and(|at| at < before)
            {
                ids.push(row.id);
                if ids.len() >= CLEANUP_BATCH {
                    break;
                }
            }
        }
        ids
    };
    if old_ids.is_empty() {
        return Ok(0);
    }
    let id_set: HashSet<AccessRequestId> = old_ids.iter().cloned().collect();
    delete_waits_for_requests(tx, &id_set)?;
    let mut table = ACCESS_REQUESTS.open_write(tx)?;
    for id in &old_ids {
        table.remove(id.as_str())?;
    }
    Ok(old_ids.len() as u64)
}
