//! Every `redb` table and stored CBOR record in `lobby-client`.

use lobby_protocol::{BlobId, Emote, LobbyInfo, Member, Message, UserId};
use redb::{TableDefinition, WriteTransaction};
use serde::{Deserialize, Serialize};

use super::codec::{StoreErr, TypedTable, write_err};
use crate::banner::BannerFraming;

pub const APP_ID: &[u8] = b"LOBY-CLI";
pub const SCHEMA_VERSION: u32 = 1;
pub const CACHE_SCHEMA_VERSION: u32 = 1;
/// Maximum number of cached Messages retained per Lobby in `lobby.redb`.
pub const CACHED_TAIL_MAX: usize = 300;

pub const META_APP_ID: &str = "app_id";
pub const META_SCHEMA_VERSION: &str = "schema_version";
pub const META_CACHE_SCHEMA_VERSION: &str = "cache_schema_version";
pub const META_LEGACY_IMPORTED: &str = "legacy_imported";
pub const META_SYNC_GEN: &str = "sync_gen";

pub const META: TableDefinition<'static, &str, &[u8]> = TableDefinition::new("meta");
/// Single-row device state (`KEY_PERSISTED`) stored as one CBOR document.
pub const APP_STATE: TableDefinition<'static, &str, &[u8]> = TableDefinition::new("app_state");
pub const KEY_PERSISTED: &str = "persisted";

pub const BANNER_META: TypedTable<&str, SavedBannerMeta> = TypedTable::new("banner_meta");

/// Per-Lobby cached snapshot metadata keyed by `(origin, instance_id)`.
pub const LOBBY_CACHE: TypedTable<(&str, &str), CachedLobbyRow> = TypedTable::new("lobby_cache");
/// Contiguous tail of cached Messages keyed by `(origin, instance_id, message_id)`.
pub const CACHED_MESSAGES: TypedTable<(&str, &str, i64), Message> =
    TypedTable::new("cached_messages");

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedBannerMeta {
    #[serde(default)]
    pub blob: Option<BlobId>,
    pub framing: BannerFraming,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedLobbyRow {
    pub info: LobbyInfo,
    pub me: UserId,
    #[serde(default)]
    pub members: Vec<Member>,
    #[serde(default)]
    pub emotes: Vec<Emote>,
    pub cursor: u64,
    #[serde(default)]
    pub oldest_cached: Option<i64>,
    #[serde(default)]
    pub has_older: bool,
}

pub(super) fn ensure_tables(tx: &WriteTransaction) -> Result<(), StoreErr> {
    let _ = tx.open_table(META).map_err(write_err)?;
    let _ = tx.open_table(APP_STATE).map_err(write_err)?;
    let _ = BANNER_META.open_write(tx)?;
    let _ = LOBBY_CACHE.open_write(tx)?;
    let _ = CACHED_MESSAGES.open_write(tx)?;
    Ok(())
}
