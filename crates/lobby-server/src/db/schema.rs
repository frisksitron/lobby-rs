//! Every `redb` table and stored CBOR row in `lobby-server`.

use lobby_protocol::{
    AccessRequestId, BlobId, ChatEvent, Email, EmoteName, LobbyInstanceId, MessageId,
    NotificationLevel, Reaction, SevenTvId, UnixMs, UserId, Username,
};
use redb::{TableDefinition, WriteTransaction};
use serde::{Deserialize, Serialize};

use super::{
    DbError,
    codec::{TypedTable, bytes32, opt_bytes32},
};
use crate::blobs::BlobKind;

pub const APP_ID: &[u8] = b"LOBY-SRV";
pub const SCHEMA_VERSION: u32 = 1;

pub const META_APP_ID: &str = "app_id";
pub const META_SCHEMA_VERSION: &str = "schema_version";
pub const META_NEXT_SEQ: &str = "next_seq";
pub const META_NEXT_CURSOR: &str = "next_cursor";
pub const META_NEXT_SESSION_ID: &str = "next_session_id";

pub const META: TableDefinition<'static, &str, &[u8]> = TableDefinition::new("meta");

pub const LOBBY_SETTINGS: TypedTable<u8, LobbySettingsRow> = TypedTable::new("lobby_settings");
pub const SETTINGS_KEY: u8 = 1;

pub const USERS: TypedTable<&str, UserRow> = TypedTable::new("users");
pub const USERS_BY_EMAIL: TableDefinition<'static, &str, &str> =
    TableDefinition::new("users_by_email");
pub const USERS_BY_USERNAME: TableDefinition<'static, &str, &str> =
    TableDefinition::new("users_by_username");

pub const SESSIONS: TypedTable<u64, SessionRow> = TypedTable::new("sessions");
pub const SESSIONS_BY_ACCESS: TableDefinition<'static, &[u8; 32], u64> =
    TableDefinition::new("sessions_by_access");
pub const SESSIONS_BY_REFRESH: TableDefinition<'static, &[u8; 32], u64> =
    TableDefinition::new("sessions_by_refresh");
pub const SESSIONS_BY_PREV_REFRESH: TableDefinition<'static, &[u8; 32], u64> =
    TableDefinition::new("sessions_by_prev_refresh");
pub const SESSIONS_BY_USER: TableDefinition<'static, (&str, u64), ()> =
    TableDefinition::new("sessions_by_user");

pub const MAGIC_CODES: TypedTable<&[u8; 32], MagicCodeRow> = TypedTable::new("magic_codes");
pub const JOIN_TICKETS: TypedTable<&[u8; 32], JoinTicketRow> = TypedTable::new("join_tickets");
pub const ACCESS_REQUESTS: TypedTable<&str, AccessRequestRow> = TypedTable::new("access_requests");
pub const PENDING_REQ_BY_EMAIL: TableDefinition<'static, &str, &str> =
    TableDefinition::new("pending_req_by_email");
pub const PENDING_REQ_BY_USERNAME: TableDefinition<'static, &str, &str> =
    TableDefinition::new("pending_req_by_username");
pub const JOIN_WAITS: TypedTable<&[u8; 32], JoinWaitRow> = TypedTable::new("join_waits");

pub const BLOBS: TypedTable<&str, BlobRow> = TypedTable::new("blobs");
pub const BLOBS_BY_PATH: TableDefinition<'static, &str, &str> =
    TableDefinition::new("blobs_by_path");

pub const LOBBY_EMOTES: TypedTable<&str, EmoteRow> = TypedTable::new("lobby_emotes");

pub const MESSAGES: TypedTable<i64, MessageRow> = TypedTable::new("messages");
pub const MESSAGES_BY_NONCE: TableDefinition<'static, (&str, &str), i64> =
    TableDefinition::new("messages_by_nonce");
pub const CHAT_EVENTS: TypedTable<u64, ChatEvent> = TypedTable::new("chat_events");
pub const PUSH_SUBSCRIPTIONS: TypedTable<(&str, &str), PushSubscriptionRow> =
    TypedTable::new("push_subscriptions");

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LobbySettingsRow {
    pub instance_id: LobbyInstanceId,
    pub icon_blob_id: Option<BlobId>,
    #[serde(default)]
    pub default_avatar_blob_id: Option<BlobId>,
    pub owner_id: Option<UserId>,
    pub created_at: UnixMs,
    pub updated_at: UnixMs,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserRow {
    pub id: UserId,
    pub username: Username,
    pub email: Email,
    pub created_at: UnixMs,
    pub updated_at: Option<UnixMs>,
    pub deactivated_at: Option<UnixMs>,
    pub avatar_blob_id: Option<BlobId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionRow {
    pub id: u64,
    pub user_id: UserId,
    #[serde(with = "bytes32")]
    pub access_hash: [u8; 32],
    pub access_expires_at: UnixMs,
    #[serde(with = "bytes32")]
    pub refresh_hash: [u8; 32],
    pub refresh_expires_at: UnixMs,
    #[serde(with = "opt_bytes32")]
    pub prev_refresh_hash: Option<[u8; 32]>,
    pub rotated_at: Option<UnixMs>,
    pub current_used_at: Option<UnixMs>,
    pub created_at: UnixMs,
    pub last_seen_at: UnixMs,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MagicCodeRow {
    pub email: Email,
    #[serde(with = "bytes32")]
    pub code_hash: [u8; 32],
    pub attempts: u32,
    pub expires_at: UnixMs,
    pub used_at: Option<UnixMs>,
    pub created_at: UnixMs,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JoinTicketRow {
    pub email: Email,
    pub expires_at: UnixMs,
    pub used_at: Option<UnixMs>,
    pub created_at: UnixMs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RequestStatus {
    Pending,
    VouchedIn,
    Declined,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccessRequestRow {
    pub id: AccessRequestId,
    pub username: Username,
    pub email: Email,
    pub status: RequestStatus,
    pub handled_at: Option<UnixMs>,
    pub handled_by_user_id: Option<UserId>,
    pub approved_user_id: Option<UserId>,
    pub created_at: UnixMs,
    pub updated_at: UnixMs,
    #[serde(default)]
    pub site: String,
    #[serde(default)]
    pub mailbox: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JoinWaitRow {
    pub request_id: AccessRequestId,
    pub expires_at: UnixMs,
    pub used_at: Option<UnixMs>,
    pub created_at: UnixMs,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredPreviewRow {
    pub path: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlobRow {
    pub id: BlobId,
    pub kind: BlobKind,
    pub storage_path: String,
    pub mime_type: String,
    pub size_bytes: u64,
    pub original_name: String,
    pub uploaded_by: UserId,
    pub message_id: Option<MessageId>,
    pub preview: Option<StoredPreviewRow>,
    pub expires_at: Option<UnixMs>,
    pub created_at: UnixMs,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmoteRow {
    pub name: EmoteName,
    pub seven_tv_id: SevenTvId,
    pub width: u16,
    pub height: u16,
    pub animated: bool,
    pub added_by: UserId,
    pub created_at: UnixMs,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessageRow {
    pub id: MessageId,
    pub author_id: UserId,
    pub content: String,
    pub reply_to: Option<MessageId>,
    pub nonce: String,
    pub created_at: UnixMs,
    pub edited_at: Option<UnixMs>,
    pub deleted_at: Option<UnixMs>,
    /// The cursor assigned when this Message was created, reused on duplicate nonce replays.
    pub created_cursor: u64,
    #[serde(default)]
    pub attachment_ids: Vec<BlobId>,
    #[serde(default)]
    pub reactions: Vec<Reaction>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PushSubscriptionRow {
    pub user_id: UserId,
    pub device_id: String,
    #[serde(default)]
    pub session_id: Option<u64>,
    pub endpoint: String,
    pub token: String,
    #[serde(default)]
    pub level: NotificationLevel,
    pub updated_at: UnixMs,
}

/// Opens every table once inside an initializing transaction so read transactions never see
/// `TableDoesNotExist`.
pub fn ensure_tables(tx: &WriteTransaction) -> Result<(), DbError> {
    let _ = tx.open_table(META)?;
    let _ = LOBBY_SETTINGS.open_write(tx)?;
    let _ = USERS.open_write(tx)?;
    let _ = tx.open_table(USERS_BY_EMAIL)?;
    let _ = tx.open_table(USERS_BY_USERNAME)?;
    let _ = SESSIONS.open_write(tx)?;
    let _ = tx.open_table(SESSIONS_BY_ACCESS)?;
    let _ = tx.open_table(SESSIONS_BY_REFRESH)?;
    let _ = tx.open_table(SESSIONS_BY_PREV_REFRESH)?;
    let _ = tx.open_table(SESSIONS_BY_USER)?;
    let _ = MAGIC_CODES.open_write(tx)?;
    let _ = JOIN_TICKETS.open_write(tx)?;
    let _ = ACCESS_REQUESTS.open_write(tx)?;
    let _ = tx.open_table(PENDING_REQ_BY_EMAIL)?;
    let _ = tx.open_table(PENDING_REQ_BY_USERNAME)?;
    let _ = JOIN_WAITS.open_write(tx)?;
    let _ = BLOBS.open_write(tx)?;
    let _ = tx.open_table(BLOBS_BY_PATH)?;
    let _ = LOBBY_EMOTES.open_write(tx)?;
    let _ = MESSAGES.open_write(tx)?;
    let _ = tx.open_table(MESSAGES_BY_NONCE)?;
    let _ = CHAT_EVENTS.open_write(tx)?;
    let _ = PUSH_SUBSCRIPTIONS.open_write(tx)?;
    Ok(())
}

pub fn read_meta_u64(
    table: &impl redb::ReadableTable<&'static str, &'static [u8]>,
    key: &str,
) -> Result<u64, DbError> {
    let Some(val) = table.get(key)? else {
        return Ok(0);
    };
    let arr: [u8; 8] = val
        .value()
        .try_into()
        .map_err(|_| DbError::Corrupt(format!("meta {key} is not u64")))?;
    Ok(u64::from_le_bytes(arr))
}

pub fn bump_meta_u64(tx: &WriteTransaction, key: &str) -> Result<u64, DbError> {
    let mut meta = tx.open_table(META)?;
    let next = read_meta_u64(&meta, key)? + 1;
    meta.insert(key, next.to_le_bytes().as_slice())?;
    Ok(next)
}
