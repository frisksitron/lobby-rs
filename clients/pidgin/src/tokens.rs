//! Atomic plugin-owned token store under `purple_user_dir()`.
//!
//! Writes to a temporary file and atomically renames into place *before* a rotated token pair is
//! ever used on the wire, avoiding libpurple's delayed `accounts.xml` write timer.

use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    sync::Mutex,
};

use serde::{Deserialize, Serialize};

use crate::protocol::SessionTokens;

const TOKENS_FILE: &str = "lobby-tokens.json";

#[derive(Debug, Default, Serialize, Deserialize)]
struct StoreData {
    accounts: BTreeMap<String, SessionTokens>,
}

/// Process-wide lock so multiple Lobby accounts sharing `lobby-tokens.json` never race writes.
static FILE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone)]
pub struct TokenStore {
    path: PathBuf,
}

impl TokenStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn in_dir(dir: &Path) -> Self {
        Self {
            path: dir.join(TOKENS_FILE),
        }
    }

    pub fn key(origin: &str, email: &str) -> String {
        format!(
            "{}|{}",
            origin.trim().trim_end_matches('/'),
            email.trim().to_lowercase()
        )
    }

    pub fn load(&self, key: &str) -> io::Result<Option<SessionTokens>> {
        let _guard = FILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let data = self.read_unlocked()?;
        Ok(data.accounts.get(key).cloned())
    }

    pub fn save(&self, key: &str, tokens: &SessionTokens) -> io::Result<()> {
        let _guard = FILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut data = match self.read_unlocked() {
            Ok(d) => d,
            // Recover from a corrupt token file rather than blocking sign-in forever.
            Err(e) if e.kind() == io::ErrorKind::InvalidData => StoreData::default(),
            Err(e) => return Err(e),
        };
        data.accounts.insert(key.to_owned(), tokens.clone());
        self.write_atomic_unlocked(&data)
    }

    pub fn clear(&self, key: &str) -> io::Result<()> {
        let _guard = FILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut data = match self.read_unlocked() {
            Ok(d) => d,
            Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                let _ = fs::remove_file(&self.path);
                return Ok(());
            }
            Err(e) => return Err(e),
        };
        if data.accounts.remove(key).is_some() {
            self.write_atomic_unlocked(&data)?;
        }
        Ok(())
    }

    fn read_unlocked(&self) -> io::Result<StoreData> {
        match fs::read_to_string(&self.path) {
            Ok(raw) => serde_json::from_str(&raw)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(StoreData::default()),
            Err(e) => Err(e),
        }
    }

    fn write_atomic_unlocked(&self, data: &StoreData) -> io::Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let bytes = serde_json::to_vec_pretty(data).map_err(|e| io::Error::other(e.to_string()))?;
        let tmp = self.path.with_extension("json.tmp");
        {
            use std::io::Write as _;
            let mut opts = fs::OpenOptions::new();
            opts.write(true).create(true).truncate(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt as _;
                opts.mode(0o600);
            }
            let mut f = opts.open(&tmp)?;
            f.write_all(&bytes)?;
            f.sync_all()?;
        }
        // On Windows, `fs::rename` over an existing file can fail with AlreadyExists on older
        // targets; remove destination only if rename fails with AlreadyExists/PermissionDenied.
        match fs::rename(&tmp, &self.path) {
            Ok(()) => Ok(()),
            Err(e)
                if cfg!(windows)
                    && matches!(
                        e.kind(),
                        io::ErrorKind::AlreadyExists | io::ErrorKind::PermissionDenied
                    ) =>
            {
                let _ = fs::remove_file(&self.path);
                fs::rename(&tmp, &self.path)
            }
            Err(e) => {
                let _ = fs::remove_file(&tmp);
                Err(e)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_save_load_overwrite_and_clear() {
        let dir = std::env::temp_dir().join(format!("lobby-pidgin-tok-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let store = TokenStore::in_dir(&dir);
        let key = TokenStore::key("https://lobby.example", "Alice@Example.com");
        assert_eq!(store.load(&key).unwrap(), None);

        let t1 = SessionTokens {
            access_token: "acc1".into(),
            access_expires_at: 1000,
            refresh_token: "ref1".into(),
            refresh_expires_at: 2000,
        };
        store.save(&key, &t1).unwrap();
        assert_eq!(store.load(&key).unwrap().unwrap().access_token, "acc1");

        let t2 = SessionTokens {
            access_token: "acc2".into(),
            access_expires_at: 3000,
            refresh_token: "ref2".into(),
            refresh_expires_at: 4000,
        };
        store.save(&key, &t2).unwrap();
        assert_eq!(store.load(&key).unwrap().unwrap().access_token, "acc2");

        store.clear(&key).unwrap();
        assert!(store.load(&key).unwrap().is_none());
        let _ = fs::remove_dir_all(&dir);
    }
}
