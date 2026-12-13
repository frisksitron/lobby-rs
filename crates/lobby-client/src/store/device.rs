//! Device-local state (`Persisted`, banner metadata, and durable sync) with a monotonic generation
//! guard so stale background writes can never overwrite a Quit flush or Sign Out clear.

use std::sync::atomic::Ordering;

use lobby_protocol::{LobbyInfo, NotificationLevel};
use redb::{ReadableDatabase as _, ReadableTable as _, WriteTransaction};

use super::{
    ClientStore,
    cache::clear_origin_cache_in,
    codec::{StoreErr, decode, encode, read_err, write_err},
    schema::{APP_STATE, BANNER_META, KEY_PERSISTED, META, META_SYNC_GEN, SavedBannerMeta},
};
use crate::{LobbyOrigin, PersistError, Persisted, Settings, Upserted};

impl ClientStore {
    /// Allocates the next monotonic write generation for [`Self::save_persisted`].
    pub fn next_device_gen(&self) -> u64 {
        self.next_gen.fetch_add(1, Ordering::Relaxed) + 1
    }

    pub fn load_persisted(&self) -> Result<Persisted, PersistError> {
        self.load_persisted_inner().map_err(PersistError::from)
    }

    pub(super) fn load_persisted_inner(&self) -> Result<Persisted, StoreErr> {
        let tx = self.db.begin_read().map_err(read_err)?;
        let app = tx.open_table(APP_STATE).map_err(read_err)?;
        let mut persisted: Persisted = match app.get(KEY_PERSISTED).map_err(read_err)? {
            Some(v) => decode(v.value())?,
            None => Persisted::default(),
        };
        persisted.normalize();
        Ok(persisted)
    }

    /// Durably writes `state` as one CBOR document (and clears caches for any reset/removed
    /// Lobbies in the same transaction) iff `generation` is newer than the last committed
    /// generation. Stale background writes that race behind a Quit flush or Sign Out are dropped.
    pub fn save_persisted(
        &self,
        generation: u64,
        state: &Persisted,
        clear_caches: &[LobbyOrigin],
    ) -> Result<(), PersistError> {
        let mut written = self.written_gen.lock().unwrap_or_else(|e| e.into_inner());
        if generation <= *written {
            return Ok(());
        }
        let tx = self.db.begin_write().map_err(write_err)?;
        write_persisted_in(&tx, state)?;
        for origin in clear_caches {
            let keep = state.lobby(origin).map(|l| l.instance_id.as_str());
            clear_origin_cache_in(&tx, origin.as_str(), keep)?;
        }
        tx.commit().map_err(write_err)?;
        *written = generation;
        self.cache_dirty.store(false, Ordering::Release);
        Ok(())
    }

    /// Atomically reads, mutates, and durably commits `Persisted` under the generation guard.
    fn update_persisted<R>(
        &self,
        f: impl FnOnce(&mut Persisted) -> (R, Vec<LobbyOrigin>),
    ) -> Result<R, PersistError> {
        let mut written = self.written_gen.lock().unwrap_or_else(|e| e.into_inner());
        let generation = self.next_device_gen();
        let tx = self.db.begin_write().map_err(write_err)?;
        let mut state: Persisted = {
            let app = tx.open_table(APP_STATE).map_err(write_err)?;
            match app.get(KEY_PERSISTED).map_err(read_err)? {
                Some(v) => decode(v.value())?,
                None => Persisted::default(),
            }
        };
        state.normalize();
        let (result, clear_caches) = f(&mut state);
        write_persisted_in(&tx, &state)?;
        for origin in &clear_caches {
            let keep = state.lobby(origin).map(|l| l.instance_id.as_str());
            clear_origin_cache_in(&tx, origin.as_str(), keep)?;
        }
        tx.commit().map_err(write_err)?;
        *written = generation.max(*written);
        self.cache_dirty.store(false, Ordering::Release);
        Ok(result)
    }

    pub fn upsert_lobby(
        &self,
        origin: &LobbyOrigin,
        info: &LobbyInfo,
    ) -> Result<Upserted, PersistError> {
        self.update_persisted(|state| {
            let outcome = state.upsert(origin, info);
            let clear = if outcome == Upserted::Reset {
                vec![origin.clone()]
            } else {
                Vec::new()
            };
            (outcome, clear)
        })
    }

    /// Upserts `origin` and sets it as `last_active` in one atomic durable transaction.
    pub fn upsert_and_activate_lobby(
        &self,
        origin: &LobbyOrigin,
        info: &LobbyInfo,
    ) -> Result<Upserted, PersistError> {
        self.update_persisted(|state| {
            let outcome = state.upsert(origin, info);
            state.last_active = Some(origin.clone());
            let clear = if outcome == Upserted::Reset {
                vec![origin.clone()]
            } else {
                Vec::new()
            };
            (outcome, clear)
        })
    }

    pub fn remove_lobby(&self, origin: &LobbyOrigin) -> Result<bool, PersistError> {
        self.update_persisted(|state| {
            let existed = state.remove(origin);
            (existed, vec![origin.clone()])
        })
    }

    pub fn set_last_active(&self, origin: Option<&LobbyOrigin>) -> Result<(), PersistError> {
        self.update_persisted(|state| {
            state.last_active = origin.cloned();
            ((), Vec::new())
        })
    }

    pub fn set_unsent(&self, origin: &LobbyOrigin, text: &str) -> Result<(), PersistError> {
        self.update_persisted(|state| {
            if text.is_empty() {
                state.unsent.remove(origin);
            } else {
                state.unsent.insert(origin.clone(), text.to_owned());
            }
            ((), Vec::new())
        })
    }

    pub fn set_settings(&self, settings: &Settings) -> Result<(), PersistError> {
        self.update_persisted(|state| {
            let mut next = settings.clone();
            next.normalize();
            state.settings = next;
            ((), Vec::new())
        })
    }

    pub fn set_notification_level(
        &self,
        origin: &LobbyOrigin,
        level: NotificationLevel,
    ) -> Result<(), PersistError> {
        self.update_persisted(|state| {
            state.set_notification_level(origin, level);
            ((), Vec::new())
        })
    }

    /// Monotonically advances the newest Message ID seen in `origin` on this device.
    pub fn set_seen(
        &self,
        origin: &LobbyOrigin,
        newest: lobby_protocol::MessageId,
    ) -> Result<(), PersistError> {
        self.update_persisted(|state| {
            if state.seen.get(origin).is_none_or(|seen| *seen < newest) {
                state.seen.insert(origin.clone(), newest);
            }
            ((), Vec::new())
        })
    }

    /// Clears all per-account local data for `origin`: cached chat/roster, unsent draft, and
    /// `seen` marker (used on Sign Out / Leave / removal). Advances the device generation guard
    /// so an older in-flight background save cannot restore the signed-out user's draft or `seen`.
    pub fn clear_account_data(&self, origin: &LobbyOrigin) -> Result<(), PersistError> {
        self.update_persisted(|state| {
            state.unsent.remove(origin);
            state.seen.remove(origin);
            ((), vec![origin.clone()])
        })
    }

    pub fn banner_meta(&self, origin: &LobbyOrigin) -> Option<SavedBannerMeta> {
        let tx = self.db.begin_read().ok()?;
        BANNER_META.get_read(&tx, origin.as_str()).ok().flatten()
    }

    pub fn set_banner_meta(
        &self,
        origin: &LobbyOrigin,
        meta: &SavedBannerMeta,
    ) -> Result<(), PersistError> {
        let tx = self.db.begin_write().map_err(write_err)?;
        {
            let mut table = BANNER_META.open_write(&tx)?;
            BANNER_META.insert_in(&mut table, origin.as_str(), meta)?;
        }
        tx.commit().map_err(write_err)?;
        self.cache_dirty.store(false, Ordering::Release);
        Ok(())
    }

    pub fn clear_banner_meta(&self, origin: &LobbyOrigin) -> Result<(), PersistError> {
        let tx = self.db.begin_write().map_err(write_err)?;
        {
            let mut table = BANNER_META.open_write(&tx)?;
            table.remove(origin.as_str()).map_err(write_err)?;
        }
        tx.commit().map_err(write_err)?;
        self.cache_dirty.store(false, Ordering::Release);
        Ok(())
    }

    /// Promotes any prior `Durability::None` cache commits to disk with a single durable commit
    /// so OS logoff (`process::exit` without `Database::drop`) cannot roll them back. No-op when
    /// no non-durable cache write has happened since the last durable commit.
    pub fn sync_durable(&self) -> Result<(), PersistError> {
        if !self.cache_dirty.load(Ordering::Acquire) {
            return Ok(());
        }
        let tx = self.db.begin_write().map_err(write_err)?;
        {
            let mut meta = tx.open_table(META).map_err(write_err)?;
            let next = meta
                .get(META_SYNC_GEN)
                .map_err(read_err)?
                .and_then(|v| <[u8; 8]>::try_from(v.value()).ok())
                .map(u64::from_le_bytes)
                .unwrap_or(0)
                .wrapping_add(1);
            meta.insert(META_SYNC_GEN, next.to_le_bytes().as_slice())
                .map_err(write_err)?;
        }
        tx.commit().map_err(write_err)?;
        self.cache_dirty.store(false, Ordering::Release);
        Ok(())
    }
}

pub(super) fn write_persisted_in(tx: &WriteTransaction, state: &Persisted) -> Result<(), StoreErr> {
    let mut app = tx.open_table(APP_STATE).map_err(write_err)?;
    let bytes = encode(state)?;
    app.insert(KEY_PERSISTED, bytes.as_slice())
        .map_err(write_err)?;
    Ok(())
}
