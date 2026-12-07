//! One-shot idempotent migration from legacy `state.json` (and `cache/banner/*/meta.json`) into
//! `lobby.redb`.

use std::{fs, io, path::PathBuf};

use tracing::{info, warn};

use super::{
    ClientStore,
    codec::{StoreErr, write_err},
    device::write_persisted_in,
    open::bad_path,
    schema::{BANNER_META, META, META_LEGACY_IMPORTED, SavedBannerMeta},
};
use crate::{Paths, PersistError, Persisted};

/// Imports `<data_dir>/state.json` (and any `cache/banner/*/meta.json`) once, recording
/// `META_LEGACY_IMPORTED` inside the same transaction so a failed rename cannot overwrite newer
/// state on the next launch.
pub(super) fn import_legacy_state(store: &ClientStore, paths: &Paths) -> Option<PersistError> {
    let json_path = paths.state_file();
    let text = match fs::read_to_string(&json_path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return None,
        Err(e) => {
            warn!(path = %json_path.display(), error = %e, "cannot read legacy state.json");
            return Some(PersistError::Read(e));
        }
    };
    let mut legacy: Persisted = match serde_json::from_str(&text) {
        Ok(state) => state,
        Err(cause) => {
            let moved_to = bad_path(&json_path, chrono::Local::now().naive_local());
            let prob = match fs::rename(&json_path, &moved_to) {
                Ok(()) => PersistError::Corrupt {
                    moved_to,
                    cause: cause.to_string(),
                },
                Err(e) => PersistError::Read(e),
            };
            warn!(path = %json_path.display(), error = %prob, "legacy state.json is corrupt");
            return Some(prob);
        }
    };
    legacy.normalize();

    let (banners, meta_files) = collect_legacy_banners(&legacy, paths);

    let result: Result<(), StoreErr> = (|| {
        let tx = store.db.begin_write().map_err(write_err)?;
        write_persisted_in(&tx, &legacy)?;
        if !banners.is_empty() {
            let mut banner_t = BANNER_META.open_write(&tx)?;
            for (origin, meta) in &banners {
                BANNER_META.insert_in(&mut banner_t, origin.as_str(), meta)?;
            }
        }
        {
            let mut meta = tx.open_table(META).map_err(write_err)?;
            meta.insert(META_LEGACY_IMPORTED, b"1".as_slice())
                .map_err(write_err)?;
        }
        tx.commit().map_err(write_err)?;
        Ok(())
    })();
    if let Err(e) = result {
        let err = PersistError::from(e);
        warn!(error = %err, "cannot commit legacy state.json import");
        return Some(err);
    }

    for meta_path in meta_files {
        let _ = fs::remove_file(&meta_path);
    }
    let migrated = json_path.with_extension("json.migrated");
    if let Err(e) = fs::rename(&json_path, &migrated) {
        warn!(
            from = %json_path.display(),
            to = %migrated.display(),
            error = %e,
            "could not rename migrated state.json"
        );
    }
    info!(
        lobbies = legacy.lobbies.len(),
        "migrated legacy state.json into lobby.redb"
    );
    None
}

fn collect_legacy_banners(
    legacy: &Persisted,
    paths: &Paths,
) -> (Vec<(String, SavedBannerMeta)>, Vec<PathBuf>) {
    let mut banners = Vec::new();
    let mut meta_files = Vec::new();
    for lobby in &legacy.lobbies {
        let meta_path = paths.banner_dir(&lobby.origin).join("meta.json");
        let Ok(raw) = fs::read_to_string(&meta_path) else {
            continue;
        };
        if let Ok(parsed) = serde_json::from_str::<SavedBannerMeta>(&raw) {
            banners.push((lobby.origin.as_str().to_owned(), parsed));
            meta_files.push(meta_path);
        }
    }
    (banners, meta_files)
}
