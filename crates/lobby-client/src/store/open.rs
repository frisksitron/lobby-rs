//! Opening, crash-recovery validation, schema checks, and corruption recovery for `lobby.redb`.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use redb::{
    Database, DatabaseError, ReadOnlyDatabase, ReadTransaction, ReadableDatabase as _,
    ReadableTable as _, TableHandle as _,
};
use tracing::{info, warn};

use super::{
    codec::{StoreErr, io_err, write_err},
    schema::{
        self, APP_ID, CACHE_SCHEMA_VERSION, CACHED_MESSAGES, LOBBY_CACHE, META, META_APP_ID,
        META_CACHE_SCHEMA_VERSION, META_SCHEMA_VERSION, SCHEMA_VERSION,
    },
};

#[derive(Debug)]
pub(super) enum OpenErr {
    Corrupt(String),
    Io(io::Error),
}

enum ExistingKind {
    Valid { cache_stale: bool },
    EmptyUninitialized,
    NeedsRepair,
}

pub(super) fn open_or_create(path: &Path) -> Result<Database, OpenErr> {
    let existed = match fs::metadata(path) {
        Ok(m) if m.len() == 0 => {
            fs::remove_file(path).map_err(OpenErr::Io)?;
            false
        }
        Ok(_) => true,
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        Err(e) => return Err(OpenErr::Io(e)),
    };

    let existing = if existed {
        Some(verify_existing_readonly(path)?)
    } else {
        None
    };

    let db = if existed {
        Database::open(path).map_err(map_db_err)?
    } else {
        Database::create(path).map_err(map_db_err)?
    };

    let resolved = match existing {
        Some(ExistingKind::NeedsRepair) => {
            // `ReadOnlyDatabase::open` cannot run crash recovery on an uncleanly closed file;
            // `Database::open` above repaired it, so validate `META` on the repaired database now.
            info!(path = %path.display(), "client store repaired after unclean exit");
            let tx = db
                .begin_read()
                .map_err(|e| OpenErr::Corrupt(e.to_string()))?;
            Some(verify_meta_tx(&tx)?)
        }
        other => other,
    };

    match resolved {
        None | Some(ExistingKind::EmptyUninitialized) => {
            init_fresh(&db).map_err(|e| OpenErr::Io(io_err(format!("{e:?}"))))?;
        }
        Some(ExistingKind::Valid { cache_stale: true }) => {
            info!(path = %path.display(), "client cache schema changed; resetting cache tables");
            if let Err(e) = clear_all_cache(&db) {
                warn!(path = %path.display(), error = ?e, "could not reset cache tables; continuing");
            }
        }
        Some(ExistingKind::Valid { cache_stale: false }) | Some(ExistingKind::NeedsRepair) => {}
    }

    Ok(db)
}

pub(super) fn init_fresh(db: &Database) -> Result<(), StoreErr> {
    let tx = db.begin_write().map_err(write_err)?;
    schema::ensure_tables(&tx)?;
    {
        let mut meta = tx.open_table(META).map_err(write_err)?;
        meta.insert(META_APP_ID, APP_ID).map_err(write_err)?;
        meta.insert(META_SCHEMA_VERSION, SCHEMA_VERSION.to_le_bytes().as_slice())
            .map_err(write_err)?;
        meta.insert(
            META_CACHE_SCHEMA_VERSION,
            CACHE_SCHEMA_VERSION.to_le_bytes().as_slice(),
        )
        .map_err(write_err)?;
    }
    tx.commit().map_err(write_err)?;
    Ok(())
}

/// Drops and recreates only the cache tables (`lobby_cache`, `cached_messages`), leaving device
/// state untouched. Uses untyped table deletion so a key/value type change in a future cache
/// schema version can never fail `open_table` with `TableTypeMismatch`.
fn clear_all_cache(db: &Database) -> Result<(), StoreErr> {
    let tx = db.begin_write().map_err(write_err)?;
    let to_drop: Vec<_> = tx
        .list_tables()
        .map_err(write_err)?
        .filter(|h| matches!(h.name(), "lobby_cache" | "cached_messages"))
        .collect();
    for handle in to_drop {
        tx.delete_table(handle).map_err(write_err)?;
    }
    let _ = LOBBY_CACHE.open_write(&tx)?;
    let _ = CACHED_MESSAGES.open_write(&tx)?;
    {
        let mut meta = tx.open_table(META).map_err(write_err)?;
        meta.insert(
            META_CACHE_SCHEMA_VERSION,
            CACHE_SCHEMA_VERSION.to_le_bytes().as_slice(),
        )
        .map_err(write_err)?;
    }
    tx.commit().map_err(write_err)?;
    Ok(())
}

fn map_db_err(e: DatabaseError) -> OpenErr {
    match e {
        DatabaseError::Storage(redb::StorageError::Corrupted(msg)) => OpenErr::Corrupt(msg),
        DatabaseError::UpgradeRequired(v) => {
            OpenErr::Corrupt(format!("unsupported redb file format version {v}"))
        }
        DatabaseError::Storage(redb::StorageError::Io(io))
            if matches!(
                io.kind(),
                io::ErrorKind::UnexpectedEof | io::ErrorKind::InvalidData
            ) =>
        {
            OpenErr::Corrupt(io.to_string())
        }
        DatabaseError::Storage(redb::StorageError::Io(io)) => OpenErr::Io(io),
        other => OpenErr::Io(io_err(other)),
    }
}

fn verify_existing_readonly(path: &Path) -> Result<ExistingKind, OpenErr> {
    let db = match ReadOnlyDatabase::open(path) {
        Ok(db) => db,
        Err(DatabaseError::RepairAborted) => return Ok(ExistingKind::NeedsRepair),
        Err(e) => return Err(map_db_err(e)),
    };
    let tx = db
        .begin_read()
        .map_err(|e| OpenErr::Corrupt(e.to_string()))?;
    verify_meta_tx(&tx)
}

fn verify_meta_tx(tx: &ReadTransaction) -> Result<ExistingKind, OpenErr> {
    let meta = match tx.open_table(META) {
        Ok(meta) => meta,
        Err(redb::TableError::TableDoesNotExist(_)) => {
            let empty = tx
                .list_tables()
                .map_err(|e| OpenErr::Corrupt(e.to_string()))?
                .next()
                .is_none();
            return if empty {
                Ok(ExistingKind::EmptyUninitialized)
            } else {
                Err(OpenErr::Corrupt("foreign database file".into()))
            };
        }
        Err(e) => return Err(OpenErr::Corrupt(e.to_string())),
    };
    let app_id = meta
        .get(META_APP_ID)
        .map_err(|e| OpenErr::Corrupt(e.to_string()))?
        .ok_or_else(|| OpenErr::Corrupt("missing app_id".into()))?;
    if app_id.value() != APP_ID {
        return Err(OpenErr::Corrupt("foreign database file".into()));
    }
    let ver = meta
        .get(META_SCHEMA_VERSION)
        .map_err(|e| OpenErr::Corrupt(e.to_string()))?
        .ok_or_else(|| OpenErr::Corrupt("missing schema_version".into()))?;
    let arr: [u8; 4] = ver
        .value()
        .try_into()
        .map_err(|_| OpenErr::Corrupt("invalid schema_version".into()))?;
    let found = u32::from_le_bytes(arr);
    if found != SCHEMA_VERSION {
        return Err(OpenErr::Corrupt(format!(
            "unsupported schema version {found} (expected {SCHEMA_VERSION})"
        )));
    }
    let cache_stale = match meta
        .get(META_CACHE_SCHEMA_VERSION)
        .map_err(|e| OpenErr::Corrupt(e.to_string()))?
    {
        Some(v) => {
            let bytes: Option<[u8; 4]> = v.value().try_into().ok();
            bytes.map(u32::from_le_bytes) != Some(CACHE_SCHEMA_VERSION)
        }
        None => true,
    };
    Ok(ExistingKind::Valid { cache_stale })
}

pub(super) fn bad_path(path: &Path, now: chrono::NaiveDateTime) -> PathBuf {
    let name = path.file_name().map_or_else(
        || "lobby.redb".to_owned(),
        |n| n.to_string_lossy().into_owned(),
    );
    let stamp = now.format("%Y-%m-%d_%H-%M-%S");
    let mut candidate = path.with_file_name(format!("{name}.bad-{stamp}"));
    for n in 1u32.. {
        if !candidate.exists() {
            return candidate;
        }
        candidate = path.with_file_name(format!("{name}.bad-{stamp}-{n}"));
    }
    candidate
}
