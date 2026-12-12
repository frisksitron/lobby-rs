use lobby_protocol::{
    AccessRequestId, BlobId, Email, Member, Presence, UnixMs, User, UserId, Username, VoiceState,
};
use redb::{ReadableTable as _, WriteTransaction};

use super::{
    Db, DbError, codec,
    schema::{
        PENDING_REQ_BY_EMAIL, PENDING_REQ_BY_USERNAME, USERS, USERS_BY_EMAIL, USERS_BY_USERNAME,
        UserRow,
    },
    settings,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub id: UserId,
    pub username: Username,
    /// Where their Magic Codes go. Only their own READY carries it.
    pub email: Email,
    pub avatar: Option<BlobId>,
    pub created_at: UnixMs,
}

impl Profile {
    pub fn user(&self) -> User {
        User {
            id: self.id.clone(),
            username: self.username.clone(),
            avatar: self.avatar.clone(),
            created_at: self.created_at,
        }
    }

    pub fn member(&self, presence: Presence, voice: Option<VoiceState>) -> Member {
        Member {
            id: self.id.clone(),
            username: self.username.clone(),
            avatar: self.avatar.clone(),
            created_at: self.created_at,
            presence,
            voice,
        }
    }
}

impl From<UserRow> for Profile {
    fn from(r: UserRow) -> Self {
        Profile {
            id: r.id,
            username: r.username,
            email: r.email,
            avatar: r.avatar_blob_id,
            created_at: r.created_at,
        }
    }
}

pub fn active_profiles(db: &Db) -> Result<Vec<Profile>, DbError> {
    let tx = db.read()?;
    let table = USERS.open_read(&tx)?;
    let mut profiles = Vec::new();
    for entry in table.iter()? {
        let (_, val) = entry?;
        let row: UserRow = codec::decode(val.value())?;
        if row.deactivated_at.is_none() {
            profiles.push(Profile::from(row));
        }
    }
    profiles.sort_by_cached_key(|p| p.username.as_str().to_lowercase());
    Ok(profiles)
}

pub fn active_profile(tx: &WriteTransaction, id: &UserId) -> Result<Option<Profile>, DbError> {
    let table = USERS.open_write(tx)?;
    let Some(row) = USERS.get_in(&table, id.as_str())? else {
        return Ok(None);
    };
    Ok(row.deactivated_at.is_none().then(|| Profile::from(row)))
}

pub fn active_by_email(tx: &WriteTransaction, email: &Email) -> Result<Option<Profile>, DbError> {
    let uid = {
        let by_email = tx.open_table(USERS_BY_EMAIL)?;
        by_email.get(email.as_str())?.map(|v| v.value().to_owned())
    };
    let Some(uid) = uid else {
        return Ok(None);
    };
    let users = USERS.open_write(tx)?;
    let Some(row) = USERS.get_in(&users, uid.as_str())? else {
        return Ok(None);
    };
    Ok(row.deactivated_at.is_none().then(|| Profile::from(row)))
}

#[cfg(any(test, feature = "test-support"))]
pub fn find_id_by_username(db: &Db, username: &str) -> Result<Option<UserId>, DbError> {
    let tx = db.read()?;
    let by_name = tx.open_table(USERS_BY_USERNAME)?;
    let lower = username.to_lowercase();
    let Some(uid) = by_name.get(lower.as_str())? else {
        return Ok(None);
    };
    uid.value()
        .parse()
        .map(Some)
        .map_err(|e: lobby_protocol::IdError| DbError::Corrupt(e.to_string()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Taken {
    Username,
    Email,
}

/// Usernames are unique case-insensitively across every User and pending Access Requests: a
/// removed Member keeps theirs, except for their own return (the same email). Emails are unique
/// across active Users and pending requests, so a removed Member may ask again. `except` leaves
/// one pending request out (the one being Vouched in). A reserved name is always taken.
pub fn taken(
    tx: &WriteTransaction,
    username: &Username,
    email: &Email,
    except: Option<&AccessRequestId>,
) -> Result<Option<Taken>, DbError> {
    if username.is_reserved() {
        return Ok(Some(Taken::Username));
    }
    let name_lower = username.as_str().to_lowercase();
    let except = except.map(AccessRequestId::as_str);

    // Check existing users for username collision (deactivated user with same email may reclaim).
    let name_hit = {
        let by_name = tx.open_table(USERS_BY_USERNAME)?;
        by_name
            .get(name_lower.as_str())?
            .map(|v| v.value().to_owned())
    };
    if let Some(uid) = name_hit {
        let users = USERS.open_write(tx)?;
        if let Some(row) = USERS.get_in(&users, uid.as_str())? {
            let own_return = row.deactivated_at.is_some() && &row.email == email;
            if !own_return {
                return Ok(Some(Taken::Username));
            }
        }
    }

    // Check pending access requests for username collision.
    {
        let pending_name = tx.open_table(PENDING_REQ_BY_USERNAME)?;
        if let Some(req_id) = pending_name.get(name_lower.as_str())?
            && Some(req_id.value()) != except
        {
            return Ok(Some(Taken::Username));
        }
    }

    // Check active users for email collision.
    let email_hit = {
        let by_email = tx.open_table(USERS_BY_EMAIL)?;
        by_email.get(email.as_str())?.map(|v| v.value().to_owned())
    };
    if let Some(uid) = email_hit {
        let users = USERS.open_write(tx)?;
        if let Some(row) = USERS.get_in(&users, uid.as_str())?
            && row.deactivated_at.is_none()
        {
            return Ok(Some(Taken::Email));
        }
    }

    // Check pending access requests for email collision.
    {
        let pending_email = tx.open_table(PENDING_REQ_BY_EMAIL)?;
        if let Some(req_id) = pending_email.get(email.as_str())?
            && Some(req_id.value()) != except
        {
            return Ok(Some(Taken::Email));
        }
    }

    Ok(None)
}

/// Whether `me` may not take `username`: another User (a removed one too) or a pending Access
/// Request has it, case-insensitively. Their own name in another case is theirs to take.
pub fn username_taken(
    tx: &WriteTransaction,
    username: &Username,
    me: &UserId,
) -> Result<bool, DbError> {
    if username.is_reserved() {
        return Ok(true);
    }
    let name_lower = username.as_str().to_lowercase();
    {
        let by_name = tx.open_table(USERS_BY_USERNAME)?;
        if let Some(uid) = by_name.get(name_lower.as_str())?
            && uid.value() != me.as_str()
        {
            return Ok(true);
        }
    }
    {
        let pending_name = tx.open_table(PENDING_REQ_BY_USERNAME)?;
        if pending_name.get(name_lower.as_str())?.is_some() {
            return Ok(true);
        }
    }
    Ok(false)
}

fn swap_username_index(
    tx: &WriteTransaction,
    user: &UserId,
    old: &Username,
    new: &Username,
) -> Result<(), DbError> {
    let old_lower = old.as_str().to_lowercase();
    let new_lower = new.as_str().to_lowercase();
    if old_lower != new_lower {
        let mut by_name = tx.open_table(USERS_BY_USERNAME)?;
        by_name.remove(old_lower.as_str())?;
        if by_name.get(new_lower.as_str())?.is_some() {
            return Err(DbError::Conflict("users.username".into()));
        }
        by_name.insert(new_lower.as_str(), user.as_str())?;
    }
    Ok(())
}

pub fn rename(
    tx: &WriteTransaction,
    user: &UserId,
    username: &Username,
    now: UnixMs,
) -> Result<(), DbError> {
    let mut users = USERS.open_write(tx)?;
    let mut row = USERS
        .get_in(&users, user.as_str())?
        .ok_or_else(|| DbError::Corrupt(format!("missing user {user}")))?;
    swap_username_index(tx, user, &row.username, username)?;
    row.username = username.clone();
    row.updated_at = Some(now);
    USERS.insert_in(&mut users, user.as_str(), &row)?;
    Ok(())
}

pub fn set_avatar(
    tx: &WriteTransaction,
    user: &UserId,
    avatar: Option<&BlobId>,
    now: UnixMs,
) -> Result<(), DbError> {
    let mut users = USERS.open_write(tx)?;
    let mut row = USERS
        .get_in(&users, user.as_str())?
        .ok_or_else(|| DbError::Corrupt(format!("missing user {user}")))?;
    row.avatar_blob_id = avatar.cloned();
    row.updated_at = Some(now);
    USERS.insert_in(&mut users, user.as_str(), &row)?;
    Ok(())
}

/// Whether the `users` table has ever had a row (deactivated Users count; Users are never deleted).
pub fn any_user(tx: &impl codec::ReadTx) -> Result<bool, DbError> {
    Ok(!USERS.is_empty(tx)?)
}

/// A new active User, in the caller's transaction.
pub fn insert(
    tx: &WriteTransaction,
    username: &Username,
    email: &Email,
    now: UnixMs,
) -> Result<Profile, DbError> {
    let id = UserId::random();
    let name_lower = username.as_str().to_lowercase();
    {
        let mut by_email = tx.open_table(USERS_BY_EMAIL)?;
        if by_email.get(email.as_str())?.is_some() {
            return Err(DbError::Conflict("users.email".into()));
        }
        by_email.insert(email.as_str(), id.as_str())?;
    }
    {
        let mut by_name = tx.open_table(USERS_BY_USERNAME)?;
        if by_name.get(name_lower.as_str())?.is_some() {
            return Err(DbError::Conflict("users.username".into()));
        }
        by_name.insert(name_lower.as_str(), id.as_str())?;
    }
    let default_avatar = settings::default_avatar(tx)?;
    let row = UserRow {
        id: id.clone(),
        username: username.clone(),
        email: email.clone(),
        created_at: now,
        updated_at: None,
        deactivated_at: None,
        avatar_blob_id: default_avatar,
    };
    let mut users = USERS.open_write(tx)?;
    USERS.insert_in(&mut users, id.as_str(), &row)?;
    Ok(Profile::from(row))
}

/// Assigns `default` to every active User row that currently has no avatar.
pub fn backfill_default_avatar(
    tx: &WriteTransaction,
    default: &BlobId,
    now: UnixMs,
) -> Result<usize, DbError> {
    let mut users = USERS.open_write(tx)?;
    let mut missing = Vec::new();
    for entry in users.iter()? {
        let (_, val) = entry?;
        let mut row: UserRow = codec::decode(val.value())?;
        if row.deactivated_at.is_none() && row.avatar_blob_id.is_none() {
            row.avatar_blob_id = Some(default.clone());
            row.updated_at = Some(now);
            missing.push(row);
        }
    }
    let count = missing.len();
    for row in missing {
        USERS.insert_in(&mut users, row.id.as_str(), &row)?;
    }
    Ok(count)
}

pub fn deactivate(tx: &WriteTransaction, user: &UserId, now: UnixMs) -> Result<bool, DbError> {
    let mut users = USERS.open_write(tx)?;
    let Some(mut row) = USERS.get_in(&users, user.as_str())? else {
        return Ok(false);
    };
    if row.deactivated_at.is_some() {
        return Ok(false);
    }
    row.deactivated_at = Some(now);
    row.updated_at = Some(now);
    USERS.insert_in(&mut users, user.as_str(), &row)?;
    Ok(true)
}

pub fn removed_by_email(tx: &WriteTransaction, email: &Email) -> Result<Option<UserId>, DbError> {
    let uid = {
        let by_email = tx.open_table(USERS_BY_EMAIL)?;
        by_email.get(email.as_str())?.map(|v| v.value().to_owned())
    };
    let Some(uid) = uid else {
        return Ok(None);
    };
    let users = USERS.open_write(tx)?;
    let Some(row) = USERS.get_in(&users, uid.as_str())? else {
        return Ok(None);
    };
    Ok(row.deactivated_at.is_some().then_some(row.id))
}

/// A removed User back as a Member with the same id (their Messages stay theirs), under the
/// username of the request they were Vouched in with.
pub fn reactivate(
    tx: &WriteTransaction,
    user: &UserId,
    username: &Username,
    now: UnixMs,
) -> Result<Profile, DbError> {
    let profile = {
        let mut users = USERS.open_write(tx)?;
        let mut row = USERS
            .get_in(&users, user.as_str())?
            .ok_or_else(|| DbError::Corrupt(format!("missing deactivated user {user}")))?;
        if row.deactivated_at.is_none() {
            return Err(DbError::Corrupt(format!("user {user} is already active")));
        }
        swap_username_index(tx, user, &row.username, username)?;
        row.deactivated_at = None;
        row.username = username.clone();
        row.updated_at = Some(now);
        USERS.insert_in(&mut users, user.as_str(), &row)?;
        Profile::from(row)
    };
    // Removal deleted them, but a Sign In racing it may have stored one since: a returning Member
    // starts with no sessions.
    super::sessions::delete_all(tx, user)?;
    Ok(profile)
}
