//! Per-Lobby cached snapshot, roster, emotes, and bounded contiguous message tail.
//!
//! Cache mutations commit with `Durability::None` (no per-message `fsync`) and are promoted to
//! disk by the next durable device-state commit or [`ClientStore::sync_durable`] on shutdown/quit.

use std::{
    collections::BTreeMap,
    sync::{Arc, atomic::Ordering},
};

use lobby_protocol::{
    Emote, LobbyInfo, LobbyInstanceId, Member, Message, MessageId, MessagePage, Presence, Ready,
};
use redb::{Durability, ReadableDatabase as _, ReadableTable as _, WriteTransaction};
use tracing::warn;

use super::{
    ClientStore, LoadedLobbyCache,
    codec::{StoreErr, decode, read_err, write_err},
    schema::{CACHED_MESSAGES, CACHED_TAIL_MAX, CachedLobbyRow, LOBBY_CACHE},
};
use crate::{LobbyOrigin, PersistError};

impl ClientStore {
    /// Loads the cached Lobby metadata, roster, emotes, cursor, and bounded message tail for
    /// `origin`. If any cached row fails CBOR decoding, drops only this Lobby's cache and returns
    /// `Ok(None)`; transient storage IO errors propagate without wiping the cache.
    pub fn load_lobby_cache(
        &self,
        origin: &LobbyOrigin,
    ) -> Result<Option<LoadedLobbyCache>, PersistError> {
        match self.load_lobby_cache_inner(origin) {
            Ok(loaded) => Ok(loaded),
            Err(StoreErr::Decode(reason)) => {
                warn!(lobby = %origin, error = %reason, "cached lobby unreadable; clearing cache");
                let _ = self.clear_lobby_cache(origin);
                Ok(None)
            }
            Err(other) => Err(PersistError::from(other)),
        }
    }

    fn load_lobby_cache_inner(
        &self,
        origin: &LobbyOrigin,
    ) -> Result<Option<LoadedLobbyCache>, StoreErr> {
        let persisted = self.load_persisted_inner()?;
        let tx = self.db.begin_read().map_err(read_err)?;
        let cache_t = LOBBY_CACHE.open_read(&tx)?;
        let (instance, row) = match persisted.lobby(origin) {
            Some(saved) => {
                let inst = saved.instance_id.as_str().to_owned();
                let Some(row) = LOBBY_CACHE.get_in(&cache_t, (origin.as_str(), inst.as_str()))?
                else {
                    return Ok(None);
                };
                (inst, row)
            }
            None => {
                let mut iter = cache_t
                    .range((origin.as_str(), "")..=(origin.as_str(), "\u{10ffff}"))
                    .map_err(read_err)?;
                let Some(entry) = iter.next() else {
                    return Ok(None);
                };
                let (k, v) = entry.map_err(read_err)?;
                let (_, inst) = k.value();
                let row: CachedLobbyRow = decode(v.value())?;
                (inst.to_owned(), row)
            }
        };
        let msgs_t = CACHED_MESSAGES.open_read(&tx)?;
        let mut messages = BTreeMap::new();
        for entry in msgs_t
            .range(
                (origin.as_str(), instance.as_str(), i64::MIN)
                    ..=(origin.as_str(), instance.as_str(), i64::MAX),
            )
            .map_err(read_err)?
        {
            let (_, v) = entry.map_err(read_err)?;
            let msg: Message = decode(v.value())?;
            messages.insert(msg.id, Arc::new(msg));
        }
        Ok(Some(LoadedLobbyCache {
            info: row.info,
            me: row.me,
            members: row.members,
            emotes: row.emotes,
            cursor: row.cursor,
            has_older: row.has_older,
            messages,
        }))
    }

    /// Discards the cached Lobby metadata, roster, emotes, and messages for `origin`.
    pub fn clear_lobby_cache(&self, origin: &LobbyOrigin) -> Result<(), PersistError> {
        let tx = self.db.begin_write().map_err(write_err)?;
        clear_origin_cache_in(&tx, origin.as_str(), None)?;
        tx.commit().map_err(write_err)?;
        self.cache_dirty.store(false, Ordering::Release);
        Ok(())
    }

    /// Commits a `READY` snapshot atomically: replaces the message tail, updates cached Lobby
    /// metadata/roster/emotes, records `ready.cursor`, and prunes any stale `instance_id` cache
    /// for `origin`.
    pub fn apply_ready_snapshot(
        &self,
        origin: &LobbyOrigin,
        ready: &Ready,
        page: &MessagePage,
    ) -> Result<(), PersistError> {
        let mut tx = self.db.begin_write().map_err(write_err)?;
        tx.set_durability(Durability::None).map_err(write_err)?;
        let inst = ready.lobby.instance_id.as_str();
        clear_origin_cache_in(&tx, origin.as_str(), Some(inst))?;
        clear_messages_in(&tx, origin.as_str(), inst)?;
        {
            let mut msgs = CACHED_MESSAGES.open_write(&tx)?;
            for m in &page.messages {
                CACHED_MESSAGES.insert_in(&mut msgs, (origin.as_str(), inst, m.id.get()), m)?;
            }
        }
        let mut row = CachedLobbyRow {
            info: ready.lobby.clone(),
            me: ready.me.clone(),
            members: strip_live_member_fields(&ready.members),
            emotes: ready.emotes.clone(),
            cursor: ready.cursor,
            oldest_cached: page.messages.first().map(|m| m.id.get()),
            has_older: page.has_more,
        };
        if trim_tail_in(&tx, origin.as_str(), inst, &mut row)? {
            let mut cache = LOBBY_CACHE.open_write(&tx)?;
            LOBBY_CACHE.insert_in(&mut cache, (origin.as_str(), inst), &row)?;
        } else {
            clear_origin_cache_in(&tx, origin.as_str(), None)?;
        }
        tx.commit().map_err(write_err)?;
        self.cache_dirty.store(true, Ordering::Release);
        Ok(())
    }

    /// Commits the result of folding a `READY` delta atomically. Skips when no base snapshot
    /// exists for this instance so we never invent a `has_older = false` row.
    pub fn apply_ready_delta(
        &self,
        origin: &LobbyOrigin,
        ready: &Ready,
        upserted: &[&Message],
        deleted: &[MessageId],
    ) -> Result<(), PersistError> {
        let mut tx = self.db.begin_write().map_err(write_err)?;
        tx.set_durability(Durability::None).map_err(write_err)?;
        let inst = ready.lobby.instance_id.as_str();
        let Some(mut row) = ({
            let cache = LOBBY_CACHE.open_write(&tx)?;
            LOBBY_CACHE.get_in(&cache, (origin.as_str(), inst))?
        }) else {
            return Ok(());
        };
        row.info = ready.lobby.clone();
        row.me = ready.me.clone();
        row.members = strip_live_member_fields(&ready.members);
        row.emotes = ready.emotes.clone();
        row.cursor = row.cursor.max(ready.cursor);
        if write_message_changes_in(&tx, origin.as_str(), inst, &mut row, upserted, deleted)? {
            let mut cache = LOBBY_CACHE.open_write(&tx)?;
            LOBBY_CACHE.insert_in(&mut cache, (origin.as_str(), inst), &row)?;
        } else {
            clear_origin_cache_in(&tx, origin.as_str(), None)?;
        }
        tx.commit().map_err(write_err)?;
        self.cache_dirty.store(true, Ordering::Release);
        Ok(())
    }

    /// Persists the Messages mutated or deleted by a folded live `CHAT_EVENT` and advances
    /// `cursor` atomically. Folding happens once in `LobbyState`.
    pub fn save_chat_changes(
        &self,
        origin: &LobbyOrigin,
        instance_id: &LobbyInstanceId,
        cursor: u64,
        upserted: &[&Message],
        deleted: &[MessageId],
    ) -> Result<(), PersistError> {
        let mut tx = self.db.begin_write().map_err(write_err)?;
        tx.set_durability(Durability::None).map_err(write_err)?;
        let inst = instance_id.as_str();
        let Some(mut row) = ({
            let cache = LOBBY_CACHE.open_write(&tx)?;
            LOBBY_CACHE.get_in(&cache, (origin.as_str(), inst))?
        }) else {
            return Ok(());
        };
        if cursor <= row.cursor && upserted.is_empty() && deleted.is_empty() {
            return Ok(());
        }
        row.cursor = row.cursor.max(cursor);
        if write_message_changes_in(&tx, origin.as_str(), inst, &mut row, upserted, deleted)? {
            let mut cache = LOBBY_CACHE.open_write(&tx)?;
            LOBBY_CACHE.insert_in(&mut cache, (origin.as_str(), inst), &row)?;
        } else {
            clear_origin_cache_in(&tx, origin.as_str(), None)?;
        }
        tx.commit().map_err(write_err)?;
        self.cache_dirty.store(true, Ordering::Release);
        Ok(())
    }

    /// Persists an older history page (already reconciled with any live events that arrived while
    /// it was in flight) when it directly adjoins the cached tail, trimming to [`CACHED_TAIL_MAX`].
    /// Pages requested before a Message older than the cached tail are skipped so a delete in the
    /// tail cannot leave an island/hole or overwrite `has_older`.
    pub fn prepend_older_page(
        &self,
        origin: &LobbyOrigin,
        instance_id: &LobbyInstanceId,
        before: MessageId,
        messages: &[&Message],
        has_more: bool,
    ) -> Result<(), PersistError> {
        let mut tx = self.db.begin_write().map_err(write_err)?;
        tx.set_durability(Durability::None).map_err(write_err)?;
        let inst = instance_id.as_str();
        let Some(mut row) = ({
            let cache = LOBBY_CACHE.open_write(&tx)?;
            LOBBY_CACHE.get_in(&cache, (origin.as_str(), inst))?
        }) else {
            return Ok(());
        };
        if row.oldest_cached != Some(before.get()) {
            return Ok(());
        }
        {
            let mut msgs = CACHED_MESSAGES.open_write(&tx)?;
            for m in messages {
                CACHED_MESSAGES.insert_in(&mut msgs, (origin.as_str(), inst, m.id.get()), *m)?;
            }
        }
        row.has_older = has_more;
        if trim_tail_in(&tx, origin.as_str(), inst, &mut row)? {
            let mut cache = LOBBY_CACHE.open_write(&tx)?;
            LOBBY_CACHE.insert_in(&mut cache, (origin.as_str(), inst), &row)?;
        } else {
            clear_origin_cache_in(&tx, origin.as_str(), None)?;
        }
        tx.commit().map_err(write_err)?;
        self.cache_dirty.store(true, Ordering::Release);
        Ok(())
    }

    pub fn update_cached_lobby_info(&self, origin: &LobbyOrigin, info: &LobbyInfo) {
        self.update_cached_row(origin, &info.instance_id, |row| row.info = info.clone());
    }

    pub fn update_cached_members(
        &self,
        origin: &LobbyOrigin,
        instance_id: &LobbyInstanceId,
        members: &[Member],
    ) {
        self.update_cached_row(origin, instance_id, |row| {
            row.members = strip_live_member_fields(members);
        });
    }

    pub fn update_cached_emotes(
        &self,
        origin: &LobbyOrigin,
        instance_id: &LobbyInstanceId,
        emotes: &[Emote],
    ) {
        self.update_cached_row(origin, instance_id, |row| row.emotes = emotes.to_vec());
    }

    fn update_cached_row(
        &self,
        origin: &LobbyOrigin,
        instance_id: &LobbyInstanceId,
        mutate: impl FnOnce(&mut CachedLobbyRow),
    ) {
        let res: Result<(), StoreErr> = (|| {
            let mut tx = self.db.begin_write().map_err(write_err)?;
            tx.set_durability(Durability::None).map_err(write_err)?;
            let inst = instance_id.as_str();
            let mut cache = LOBBY_CACHE.open_write(&tx)?;
            let Some(mut row) = LOBBY_CACHE.get_in(&cache, (origin.as_str(), inst))? else {
                return Ok(());
            };
            mutate(&mut row);
            LOBBY_CACHE.insert_in(&mut cache, (origin.as_str(), inst), &row)?;
            drop(cache);
            tx.commit().map_err(write_err)?;
            self.cache_dirty.store(true, Ordering::Release);
            Ok(())
        })();
        if let Err(e) = res {
            warn!(lobby = %origin, error = ?e, "could not update cached lobby metadata; clearing cache");
            let _ = self.clear_lobby_cache(origin);
        }
    }
}

fn strip_live_member_fields(members: &[Member]) -> Vec<Member> {
    members
        .iter()
        .cloned()
        .map(|mut m| {
            m.presence = Presence::Offline;
            m.voice = None;
            m
        })
        .collect()
}

/// Writes folded chat mutations into `cached_messages` while preserving tail contiguity. Returns
/// `false` if deletions emptied the tail while `row.has_older` is still `true` (so the caller
/// drops the cache and forces a clean `Snapshot` on reconnect instead of stranding an empty feed).
fn write_message_changes_in(
    tx: &WriteTransaction,
    origin: &str,
    inst: &str,
    row: &mut CachedLobbyRow,
    upserted: &[&Message],
    deleted: &[MessageId],
) -> Result<bool, StoreErr> {
    {
        let mut msgs = CACHED_MESSAGES.open_write(tx)?;
        let mut newest_cached = msgs
            .range((origin, inst, i64::MIN)..=(origin, inst, i64::MAX))
            .map_err(read_err)?
            .next_back()
            .transpose()
            .map_err(read_err)?
            .map(|(k, _)| k.value().2);
        for m in upserted {
            let seq = m.id.get();
            let in_tail = msgs.get((origin, inst, seq)).map_err(read_err)?.is_some();
            // Refuse uncached inserts into an empty tail that has older history behind it: we
            // cannot tell whether `m` is a brand-new message or an edit to an older one.
            let allowed = in_tail
                || match newest_cached {
                    Some(newest) => seq > newest,
                    None => !row.has_older,
                };
            if allowed {
                CACHED_MESSAGES.insert_in(&mut msgs, (origin, inst, seq), *m)?;
                newest_cached = Some(newest_cached.map_or(seq, |n| n.max(seq)));
            }
        }
        for id in deleted {
            msgs.remove((origin, inst, id.get())).map_err(write_err)?;
        }
    }
    trim_tail_in(tx, origin, inst, row)
}

/// Bounds `cached_messages` for `(origin, inst)` to the newest [`CACHED_TAIL_MAX`] entries,
/// updating `row.oldest_cached` and setting `row.has_older = true` whenever older entries were
/// trimmed. Returns `false` when the tail became empty while `row.has_older` is `true`.
fn trim_tail_in(
    tx: &WriteTransaction,
    origin: &str,
    inst: &str,
    row: &mut CachedLobbyRow,
) -> Result<bool, StoreErr> {
    let mut msgs = CACHED_MESSAGES.open_write(tx)?;
    let keys: Vec<i64> = msgs
        .range((origin, inst, i64::MIN)..=(origin, inst, i64::MAX))
        .map_err(read_err)?
        .map(|e| e.map(|(k, _)| k.value().2).map_err(read_err))
        .collect::<Result<_, _>>()?;
    if keys.is_empty() && row.has_older {
        return Ok(false);
    }
    if keys.len() > CACHED_TAIL_MAX {
        let drop_count = keys.len() - CACHED_TAIL_MAX;
        for &seq in &keys[..drop_count] {
            msgs.remove((origin, inst, seq)).map_err(write_err)?;
        }
        row.has_older = true;
        row.oldest_cached = keys.get(drop_count).copied();
    } else {
        row.oldest_cached = keys.first().copied();
    }
    Ok(true)
}

fn clear_messages_in(tx: &WriteTransaction, origin: &str, inst: &str) -> Result<(), StoreErr> {
    let mut msgs = CACHED_MESSAGES.open_write(tx)?;
    let keys: Vec<i64> = msgs
        .range((origin, inst, i64::MIN)..=(origin, inst, i64::MAX))
        .map_err(read_err)?
        .map(|e| e.map(|(k, _)| k.value().2).map_err(read_err))
        .collect::<Result<_, _>>()?;
    for seq in keys {
        msgs.remove((origin, inst, seq)).map_err(write_err)?;
    }
    Ok(())
}

pub(super) fn clear_origin_cache_in(
    tx: &WriteTransaction,
    origin: &str,
    keep_instance: Option<&str>,
) -> Result<(), StoreErr> {
    let stale_instances: Vec<String> = {
        let cache = LOBBY_CACHE.open_write(tx)?;
        let mut out = Vec::new();
        for entry in cache.iter().map_err(read_err)? {
            let (k, _) = entry.map_err(read_err)?;
            let (o, inst) = k.value();
            if o == origin && keep_instance != Some(inst) {
                out.push(inst.to_owned());
            }
        }
        out
    };
    for inst in &stale_instances {
        clear_messages_in(tx, origin, inst)?;
    }
    let mut cache = LOBBY_CACHE.open_write(tx)?;
    for inst in &stale_instances {
        cache.remove((origin, inst.as_str())).map_err(write_err)?;
    }
    Ok(())
}
