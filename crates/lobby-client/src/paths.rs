//! Where the client keeps its files: logs under `<data_dir>/logs`, the
//! Lobbies in `<data_dir>/state.json`, and the media cache under `<data_dir>/cache`.

use std::{
    fs,
    path::{Path, PathBuf},
};

use sha2::{Digest as _, Sha256};

use crate::LobbyOrigin;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    pub data_dir: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DataDirMigration {
    /// No migration ran (fresh install, already on the new path, or explicit `user_data_dir`).
    None,
    /// Moved the legacy `lobby-rs` directory to the new `lobby` path.
    Migrated { from: PathBuf, to: PathBuf },
    /// Moving the legacy directory failed; kept using `from` so existing data stays intact.
    Fallback {
        from: PathBuf,
        to: PathBuf,
        error: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PathsError {
    #[error("no per-user data directory is known for this system; set LOBBY_USER_DATA_DIR")]
    NoDataDir,
}

impl Paths {
    pub const APP_NAME: &'static str = "lobby";
    pub const LEGACY_APP_NAME: &'static str = "lobby-rs";

    /// `user_data_dir` (`LOBBY_USER_DATA_DIR`) wins. Otherwise the per-user data directory of
    /// `lobby`, or `lobby-<instance>` so two dev instances never share files. On Linux this nests
    /// under `.../lobby/data` so it never collides with the installed binary in
    /// `~/.local/share/lobby`.
    pub fn resolve(
        instance_id: Option<&str>,
        user_data_dir: Option<&Path>,
    ) -> Result<Paths, PathsError> {
        if let Some(dir) = user_data_dir {
            return Ok(Paths {
                data_dir: dir.to_owned(),
            });
        }
        let data_dir = project_data_dir(Self::APP_NAME, instance_id)?;
        #[cfg(target_os = "linux")]
        let data_dir = data_dir.join("data");
        Ok(Paths { data_dir })
    }

    /// Resolves the data directory and, when `user_data_dir` is not overridden, transparently
    /// migrates an existing legacy `lobby-rs` directory into place. Call only after acquiring the
    /// single-instance lock so migration cannot race a running process.
    pub fn resolve_and_migrate(
        instance_id: Option<&str>,
        user_data_dir: Option<&Path>,
    ) -> Result<(Paths, DataDirMigration), PathsError> {
        let target = Self::resolve(instance_id, user_data_dir)?;
        if user_data_dir.is_some() {
            return Ok((target, DataDirMigration::None));
        }
        let legacy = project_data_dir(Self::LEGACY_APP_NAME, instance_id)?;
        let (data_dir, migration) = migrate_dir(&legacy, &target.data_dir, cfg!(windows));
        Ok((Paths { data_dir }, migration))
    }

    pub fn logs_dir(&self) -> PathBuf {
        self.data_dir.join("logs")
    }

    pub fn state_file(&self) -> PathBuf {
        self.data_dir.join("state.json")
    }

    pub fn store_file(&self) -> PathBuf {
        self.data_dir.join("lobby.redb")
    }

    /// One Lobby's blobs, content-addressed:
    /// `<data_dir>/cache/media/<origin-hash>/<blob_id>[.preview]`. The origin is hashed so a
    /// host name never has to be a directory name.
    pub fn media_cache_dir(&self, origin: &LobbyOrigin) -> PathBuf {
        self.data_dir
            .join("cache")
            .join("media")
            .join(origin_hash(origin))
    }

    /// Saved uncropped Member banner source and framing for one Lobby, so Settings can adjust the
    /// crop without re-uploading a fresh picture: `<data_dir>/cache/banner/<origin-hash>`.
    pub fn banner_dir(&self, origin: &LobbyOrigin) -> PathBuf {
        self.data_dir
            .join("cache")
            .join("banner")
            .join(origin_hash(origin))
    }

    pub fn open_dir(&self) -> PathBuf {
        self.data_dir.join("cache").join("open")
    }

    /// 7TV emote images shared across Lobbies on this device: `<data_dir>/cache/emotes/<id>`.
    pub fn emote_cache_dir(&self) -> PathBuf {
        self.data_dir.join("cache").join("emotes")
    }

    /// Written before probing the hardware H.264 encoder and deleted on clean return.
    pub fn encoder_probe_active_file(&self) -> PathBuf {
        self.data_dir.join("encoder-probe.active")
    }

    /// Recorded after an unclean hardware encoder probe so buggy drivers do not crash-loop.
    pub fn encoder_probe_disabled_file(&self) -> PathBuf {
        self.data_dir.join("encoder-probe.disabled")
    }
}

fn project_data_dir(base: &str, instance_id: Option<&str>) -> Result<PathBuf, PathsError> {
    let app = match instance_id {
        Some(id) => format!("{base}-{id}"),
        None => base.to_owned(),
    };
    let dirs = directories::ProjectDirs::from("", "", &app).ok_or(PathsError::NoDataDir)?;
    Ok(dirs.data_dir().to_owned())
}

fn migrate_dir(
    legacy: &Path,
    target: &Path,
    prune_legacy_parent: bool,
) -> (PathBuf, DataDirMigration) {
    if target.exists() || !legacy.exists() {
        return (target.to_owned(), DataDirMigration::None);
    }
    if let Some(parent) = target.parent()
        && let Err(e) = fs::create_dir_all(parent)
    {
        return (
            legacy.to_owned(),
            DataDirMigration::Fallback {
                from: legacy.to_owned(),
                to: target.to_owned(),
                error: e.to_string(),
            },
        );
    }
    match fs::rename(legacy, target) {
        Ok(()) => {
            if prune_legacy_parent && let Some(parent) = legacy.parent() {
                let _ = fs::remove_dir(parent);
            }
            (
                target.to_owned(),
                DataDirMigration::Migrated {
                    from: legacy.to_owned(),
                    to: target.to_owned(),
                },
            )
        }
        Err(e) => (
            legacy.to_owned(),
            DataDirMigration::Fallback {
                from: legacy.to_owned(),
                to: target.to_owned(),
                error: e.to_string(),
            },
        ),
    }
}

fn origin_hash(origin: &LobbyOrigin) -> String {
    let digest = Sha256::digest(origin.as_str().as_bytes());
    digest[..8].iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrate_dir_moves_legacy_data_and_prunes_empty_parent_when_requested() {
        let root = tempfile::tempdir().unwrap();
        let legacy = root.path().join("lobby-rs").join("data");
        let target = root.path().join("lobby").join("data");
        fs::create_dir_all(&legacy).unwrap();
        fs::write(legacy.join("lobby.redb"), b"db").unwrap();

        let (chosen, outcome) = migrate_dir(&legacy, &target, true);
        assert_eq!(chosen, target);
        assert_eq!(
            outcome,
            DataDirMigration::Migrated {
                from: legacy.clone(),
                to: target.clone(),
            }
        );
        assert_eq!(fs::read(target.join("lobby.redb")).unwrap(), b"db");
        assert!(!legacy.exists());
        assert!(!root.path().join("lobby-rs").exists());

        // Second run finds target already present and does nothing.
        let (again, outcome) = migrate_dir(&legacy, &target, true);
        assert_eq!(again, target);
        assert_eq!(outcome, DataDirMigration::None);
    }

    #[test]
    fn migrate_dir_handles_linux_nested_target_beside_installed_binary() {
        let root = tempfile::tempdir().unwrap();
        let legacy = root.path().join("lobby-rs");
        let install_dir = root.path().join("lobby");
        let target = install_dir.join("data");
        fs::create_dir_all(&legacy).unwrap();
        fs::write(legacy.join("lobby.redb"), b"db").unwrap();
        fs::create_dir_all(&install_dir).unwrap();
        fs::write(install_dir.join("lobby"), b"binary").unwrap();

        let (chosen, outcome) = migrate_dir(&legacy, &target, false);
        assert_eq!(chosen, target);
        assert!(matches!(outcome, DataDirMigration::Migrated { .. }));
        assert_eq!(fs::read(target.join("lobby.redb")).unwrap(), b"db");
        assert_eq!(fs::read(install_dir.join("lobby")).unwrap(), b"binary");
        assert!(!legacy.exists());
    }

    #[test]
    fn migrate_dir_does_not_overwrite_existing_target() {
        let root = tempfile::tempdir().unwrap();
        let legacy = root.path().join("lobby-rs");
        let target = root.path().join("lobby");
        fs::create_dir_all(&legacy).unwrap();
        fs::write(legacy.join("lobby.redb"), b"old").unwrap();
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("lobby.redb"), b"new").unwrap();

        let (chosen, outcome) = migrate_dir(&legacy, &target, false);
        assert_eq!(chosen, target);
        assert_eq!(outcome, DataDirMigration::None);
        assert_eq!(fs::read(target.join("lobby.redb")).unwrap(), b"new");
        assert!(legacy.exists());
    }
}
