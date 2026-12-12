//! The app's own updates. A published build knows where its releases live (a [`ReleaseFeed`]); the
//! [`Updater`] reads the feed's manifest now and then, downloads a newer app next to the running
//! one while it reports progress, and checks the download's size and SHA-256 against the
//! manifest. Swapping it in is [`swap_in`], which the app does on its way out.
//!
//! A feed is laid out like a GitHub repository's Releases: the newest manifest at
//! `<base>/latest/download/latest.json`, each version's app at
//! `<base>/download/v<version>/LobbySetup.exe`. On Linux the files are `latest-linux.json` and
//! `lobby-linux-x86_64`.

use std::{
    fmt, fs, io,
    path::{Path, PathBuf},
    str::FromStr,
    sync::Arc,
    time::Duration,
};

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use tokio::{
    io::AsyncWriteExt as _,
    runtime::Handle,
    sync::{Notify, watch},
};
use tokio_util::task::AbortOnDropHandle;
use tracing::{info, warn};
use url::Url;

#[cfg(not(target_os = "linux"))]
pub use names::OLD;
pub use names::{ASSET, EXE, MANIFEST, SETUP_COPY};
use names::{PARTIAL, STAGED};

/// Every file an install or an update makes in the app's folder, for uninstall.
#[cfg(not(target_os = "linux"))]
pub const APP_FILES: [&str; 5] = [EXE, OLD, STAGED, PARTIAL, SETUP_COPY];
/// Every file an install or an update makes in the app's folder, for uninstall.
#[cfg(target_os = "linux")]
pub const APP_FILES: [&str; 4] = [EXE, STAGED, PARTIAL, SETUP_COPY];

/// What each system calls the app's files. Windows keeps the names its installed apps and
/// released feeds already use.
#[cfg(not(target_os = "linux"))]
mod names {
    /// The release asset: the app itself, which installs itself when started from anywhere else.
    pub const ASSET: &str = "LobbySetup.exe";
    pub const MANIFEST: &str = "latest.json";
    /// The installed app.
    pub const EXE: &str = "Lobby.exe";
    /// The download in progress, next to the app, and the finished one waiting for a restart.
    pub const PARTIAL: &str = "Lobby.download";
    pub const STAGED: &str = "Lobby.update.exe";
    /// The app that was running when an update was swapped in; the next start deletes it.
    pub const OLD: &str = "Lobby.old.exe";
    /// Setup's copy of itself, before it is swapped in.
    pub const SETUP_COPY: &str = "Lobby.setup.exe";
}

#[cfg(target_os = "linux")]
mod names {
    pub const ASSET: &str = "lobby-linux-x86_64";
    pub const MANIFEST: &str = "latest-linux.json";
    pub const EXE: &str = "lobby";
    pub const PARTIAL: &str = "lobby.download";
    pub const STAGED: &str = "lobby.update";
    pub const SETUP_COPY: &str = "lobby.setup";
}

const MANIFEST_TIMEOUT: Duration = Duration::from_secs(20);
/// A download that receives nothing for this long is abandoned until the next check.
const STALL_AFTER: Duration = Duration::from_secs(30);
/// Progress is reported in steps of this fraction of the download, so a fast link does not wake
/// the UI for every packet.
const PROGRESS_STEPS: u64 = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("not a version: {0:?}")]
pub struct BadVersion(String);

impl FromStr for Version {
    type Err = BadVersion;

    /// `1.2.3`, or `v1.2.3` as a tag says it.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let bad = || BadVersion(s.to_owned());
        let mut parts = s.strip_prefix('v').unwrap_or(s).split('.');
        let mut next = || -> Result<u32, BadVersion> {
            parts.next().ok_or_else(bad)?.parse().map_err(|_| bad())
        };
        let version = Version {
            major: next()?,
            minor: next()?,
            patch: next()?,
        };
        match parts.next() {
            None => Ok(version),
            Some(_) => Err(bad()),
        }
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

impl Serialize for Version {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Version {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

/// `latest.json`: the newest release and what its app must hash to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub version: Version,
    pub size: u64,
    /// Lowercase hex.
    pub sha256: String,
    /// Minisign signature binding the asset filename and version in its trusted comment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
}

/// The minisign public key compiled into a published build (`LOBBY_UPDATE_PUBKEY`), if any.
pub fn compiled_public_key() -> Option<&'static str> {
    option_env!("LOBBY_UPDATE_PUBKEY").filter(|key| !key.is_empty())
}

/// Builds the minisign trusted comment binding an asset filename and release version.
pub fn trusted_comment(asset: &str, version: Version) -> String {
    format!("file:{asset}\tversion:{version}")
}

/// Where a build's releases live.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseFeed {
    base: Url,
    changelog: Url,
    public_key: Option<String>,
}

impl ReleaseFeed {
    /// `owner/name`'s GitHub Releases, and the `CHANGELOG.md` on its main branch.
    pub fn github(repo: &str) -> Result<ReleaseFeed, url::ParseError> {
        Ok(ReleaseFeed {
            base: Url::parse(&format!("https://github.com/{repo}/releases"))?,
            changelog: Url::parse(&format!("https://github.com/{repo}/blob/main/CHANGELOG.md"))?,
            public_key: compiled_public_key().map(str::to_owned),
        })
    }

    /// Any server laid out like GitHub Releases, such as a test's, with `CHANGELOG.md` beside
    /// `latest/`.
    pub fn at(base: &str) -> Result<ReleaseFeed, url::ParseError> {
        let base = base.trim_end_matches('/');
        Ok(ReleaseFeed {
            base: Url::parse(base)?,
            changelog: Url::parse(&format!("{base}/CHANGELOG.md"))?,
            public_key: None,
        })
    }

    /// Requires every downloaded update from this feed to verify against `public_key` (either a
    /// base64 minisign public key or the full `minisign.pub` text).
    pub fn with_public_key(mut self, public_key: impl Into<String>) -> ReleaseFeed {
        self.public_key = Some(public_key.into());
        self
    }

    pub fn public_key(&self) -> Option<&str> {
        self.public_key.as_deref()
    }

    pub fn manifest_url(&self) -> String {
        format!("{}/latest/download/{MANIFEST}", self.base)
    }

    pub fn asset_url(&self, version: Version) -> String {
        format!("{}/download/v{version}/{ASSET}", self.base)
    }

    /// The page a person reads what each release changed on.
    pub fn changelog_url(&self) -> String {
        self.changelog.to_string()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum UpdateError {
    #[error("the release feed could not be reached")]
    Unreachable,
    #[error("the release feed's answer was not a manifest")]
    BadManifest,
    #[error("the download stopped")]
    Interrupted,
    #[error("the download does not match its manifest")]
    Corrupt,
    #[error("the update signature could not be verified")]
    Untrusted,
    #[error("the update could not be saved next to the app")]
    Disk,
}

/// What the app shows about its updates. The title bar shows nothing while the app is current;
/// Settings says what the last check found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateStatus {
    Current(Check),
    Downloading {
        version: Version,
        received: u64,
        total: u64,
    },
    /// Downloaded and checked: a restart runs it.
    Ready {
        version: Version,
        file: PathBuf,
    },
    Failed {
        version: Version,
        error: UpdateError,
    },
}

/// What the last look at the release feed found, while there is no update in hand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    NotYet,
    Checking,
    UpToDate,
    /// Offline, or the feed answered with no manifest: the next check tries again.
    Unreachable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpdateTiming {
    /// The first check waits this long, so it stays out of the way of startup's connect.
    pub first_check: Duration,
    pub check_every: Duration,
}

impl Default for UpdateTiming {
    fn default() -> Self {
        Self {
            first_check: Duration::from_secs(5),
            check_every: Duration::from_secs(60 * 60),
        }
    }
}

/// Checks for updates and downloads them until dropped.
pub struct Updater {
    status: watch::Receiver<UpdateStatus>,
    check_now: Arc<Notify>,
    _task: AbortOnDropHandle<()>,
}

impl Updater {
    /// `dir` is the running app's folder: the update is downloaded there, so the swap is a
    /// rename on one volume.
    pub fn start(
        rt: &Handle,
        http: reqwest::Client,
        feed: ReleaseFeed,
        current: Version,
        dir: PathBuf,
        timing: UpdateTiming,
    ) -> Updater {
        let (tx, status) = watch::channel(UpdateStatus::Current(Check::NotYet));
        let check_now = Arc::new(Notify::new());
        let run = Run {
            http,
            feed,
            current,
            dir,
            tx,
        };
        let task = rt.spawn(run.run(timing, check_now.clone()));
        Updater {
            status,
            check_now,
            _task: AbortOnDropHandle::new(task),
        }
    }

    /// Changes as the checks and the download go. Runtime-agnostic: a GPUI task may await it.
    pub fn status(&self) -> watch::Receiver<UpdateStatus> {
        self.status.clone()
    }

    /// Checks at once instead of at the next interval, as after a failed download or a Lobby
    /// that runs a newer protocol.
    pub fn check_now(&self) {
        self.check_now.notify_one();
    }
}

struct Run {
    http: reqwest::Client,
    feed: ReleaseFeed,
    current: Version,
    dir: PathBuf,
    tx: watch::Sender<UpdateStatus>,
}

impl Run {
    async fn run(self, timing: UpdateTiming, check_now: Arc<Notify>) {
        tokio::select! {
            () = tokio::time::sleep(timing.first_check) => {}
            () = check_now.notified() => {}
        }
        loop {
            self.check().await;
            tokio::select! {
                () = tokio::time::sleep(timing.check_every) => {}
                () = check_now.notified() => {}
            }
        }
    }

    async fn check(&self) {
        // An update downloading or ready stays on show while the feed is read again.
        let quiet =
            |s: &UpdateStatus| matches!(s, UpdateStatus::Current(_) | UpdateStatus::Failed { .. });
        self.tx.send_if_modified(|s| {
            let announce = quiet(s);
            if announce {
                *s = UpdateStatus::Current(Check::Checking);
            }
            announce
        });
        let manifest = match self.manifest().await {
            Ok(m) => m,
            Err(e) => {
                info!(error = %e, "no update manifest");
                self.tx.send_if_modified(|s| {
                    let checking = *s == UpdateStatus::Current(Check::Checking);
                    if checking {
                        *s = UpdateStatus::Current(Check::Unreachable);
                    }
                    checking
                });
                return;
            }
        };
        if manifest.version <= self.current {
            self.tx.send_replace(UpdateStatus::Current(Check::UpToDate));
            return;
        }
        if let UpdateStatus::Ready { version, .. } = &*self.tx.borrow()
            && *version == manifest.version
        {
            return;
        }
        let staged = self.dir.join(STAGED);
        // Downloaded by an earlier run that was never restarted.
        if self.staged_is_valid(&staged, &manifest).await {
            info!(version = %manifest.version, "the update is already downloaded");
            self.ready(manifest.version, staged);
            return;
        }
        info!(version = %manifest.version, size = manifest.size, "downloading the update");
        match self.download(&manifest, &staged).await {
            Ok(()) => {
                info!(version = %manifest.version, "the update is ready");
                self.ready(manifest.version, staged);
            }
            Err(error) => {
                warn!(version = %manifest.version, %error, "the update failed");
                let _ = fs::remove_file(self.dir.join(PARTIAL));
                self.tx.send_replace(UpdateStatus::Failed {
                    version: manifest.version,
                    error,
                });
            }
        }
    }

    async fn staged_is_valid(&self, staged: &Path, manifest: &Manifest) -> bool {
        let path = staged.to_owned();
        let expected_sha = manifest.sha256.clone();
        let pubkey = self.feed.public_key().map(str::to_owned);
        let signature = manifest.signature.clone();
        let version = manifest.version;
        tokio::task::spawn_blocking(move || {
            if !matches!(hash_file(&path), Ok(found) if found == expected_sha) {
                return false;
            }
            let Some(pubkey) = pubkey else {
                return true;
            };
            let Some(signature) = signature else {
                return false;
            };
            verify_file_signature(&path, &pubkey, &signature, ASSET, version).is_ok()
        })
        .await
        .unwrap_or(false)
    }

    fn ready(&self, version: Version, file: PathBuf) {
        self.tx.send_replace(UpdateStatus::Ready { version, file });
    }

    async fn manifest(&self) -> Result<Manifest, UpdateError> {
        let response = self
            .http
            .get(self.feed.manifest_url())
            .timeout(MANIFEST_TIMEOUT)
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .map_err(|_| UpdateError::Unreachable)?;
        let body = response
            .bytes()
            .await
            .map_err(|_| UpdateError::Unreachable)?;
        serde_json::from_slice(&body).map_err(|_| UpdateError::BadManifest)
    }

    async fn download(&self, manifest: &Manifest, staged: &Path) -> Result<(), UpdateError> {
        let required_sig = match self.feed.public_key() {
            Some(pubkey) => {
                let sig = manifest
                    .signature
                    .as_deref()
                    .ok_or(UpdateError::Untrusted)?;
                Some((pubkey.to_owned(), sig.to_owned()))
            }
            None => None,
        };
        let (version, total) = (manifest.version, manifest.size);
        let progress = |received| {
            self.tx.send_replace(UpdateStatus::Downloading {
                version,
                received,
                total,
            });
        };
        progress(0);
        let mut response = self
            .http
            .get(self.feed.asset_url(version))
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .map_err(|_| UpdateError::Unreachable)?;
        let partial = self.dir.join(PARTIAL);
        let mut open = tokio::fs::OpenOptions::new();
        open.write(true).create(true).truncate(true);
        // No sharing: a second Lobby in this folder gets an error instead of writing into it.
        #[cfg(windows)]
        open.share_mode(0);
        let mut file = open.open(&partial).await.map_err(|_| UpdateError::Disk)?;
        let mut hash = Sha256::new();
        let (mut received, mut reported) = (0u64, 0u64);
        let step = (total / PROGRESS_STEPS).max(1);
        loop {
            let chunk = tokio::time::timeout(STALL_AFTER, response.chunk())
                .await
                .map_err(|_| UpdateError::Interrupted)?
                .map_err(|_| UpdateError::Interrupted)?;
            let Some(chunk) = chunk else { break };
            received += chunk.len() as u64;
            if received > total {
                return Err(UpdateError::Corrupt);
            }
            hash.update(&chunk);
            file.write_all(&chunk)
                .await
                .map_err(|_| UpdateError::Disk)?;
            if received - reported >= step {
                reported = received;
                progress(received);
            }
        }
        // On disk before it can become the app: a power cut after the swap must not leave a
        // Lobby.exe whose data was still only in the cache.
        file.sync_all().await.map_err(|_| UpdateError::Disk)?;
        drop(file);
        if received != total || hex(&hash.finalize()) != manifest.sha256 {
            return Err(UpdateError::Corrupt);
        }
        if let Some((pubkey, sig)) = required_sig {
            let check = partial.clone();
            tokio::task::spawn_blocking(move || {
                verify_file_signature(&check, &pubkey, &sig, ASSET, version)
            })
            .await
            .map_err(|_| UpdateError::Disk)??;
        }
        fs::rename(&partial, staged).map_err(|_| UpdateError::Disk)?;
        // What a restart would run is the file, so the file is what gets checked.
        let check = staged.to_owned();
        let on_disk = tokio::task::spawn_blocking(move || hash_file(&check))
            .await
            .map_err(|_| UpdateError::Disk)?
            .map_err(|_| UpdateError::Disk)?;
        if on_disk != manifest.sha256 {
            let _ = fs::remove_file(staged);
            return Err(UpdateError::Corrupt);
        }
        progress(total);
        Ok(())
    }
}

fn parse_public_key(raw: &str) -> Result<minisign_verify::PublicKey, UpdateError> {
    let trimmed = raw.trim();
    if trimmed.contains('\n') {
        minisign_verify::PublicKey::decode(trimmed)
    } else {
        minisign_verify::PublicKey::from_base64(trimmed)
    }
    .map_err(|_| UpdateError::Untrusted)
}

fn verify_trusted_comment(comment: &str, expected_asset: &str, expected_version: Version) -> bool {
    let expected_version_str = expected_version.to_string();
    let mut file = None;
    let mut version = None;
    for field in comment.split('\t') {
        if let Some(value) = field.strip_prefix("file:") {
            if file.replace(value).is_some() {
                return false;
            }
        } else if let Some(value) = field.strip_prefix("version:")
            && version.replace(value).is_some()
        {
            return false;
        }
    }
    file == Some(expected_asset) && version == Some(expected_version_str.as_str())
}

/// Verifies `path` against `signature` with `public_key` using streaming verification, and checks
/// that the verified trusted comment binds both `expected_asset` and `expected_version`.
pub fn verify_file_signature(
    path: &Path,
    public_key: &str,
    signature: &str,
    expected_asset: &str,
    expected_version: Version,
) -> Result<(), UpdateError> {
    let pk = parse_public_key(public_key)?;
    let sig = minisign_verify::Signature::decode(signature).map_err(|_| UpdateError::Untrusted)?;
    let mut verifier = pk.verify_stream(&sig).map_err(|_| UpdateError::Untrusted)?;
    let mut file = fs::File::open(path).map_err(|_| UpdateError::Disk)?;
    let mut buf = [0u8; 8192];
    loop {
        let n = io::Read::read(&mut file, &mut buf).map_err(|_| UpdateError::Disk)?;
        if n == 0 {
            break;
        }
        verifier.update(&buf[..n]);
    }
    verifier.finalize().map_err(|_| UpdateError::Untrusted)?;
    if !verify_trusted_comment(sig.trusted_comment(), expected_asset, expected_version) {
        return Err(UpdateError::Untrusted);
    }
    Ok(())
}

fn hash_file(path: &Path) -> io::Result<String> {
    let mut file = fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut buf = [0u8; 8192];
    loop {
        let n = io::Read::read(&mut file, &mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    Ok(hex(&hash.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The SHA-256 a manifest names for `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// Puts `new` where `exe` is. A running exe cannot be overwritten or deleted on Windows, but it
/// can be renamed: it moves aside to `Lobby.old.exe`, which [`clean_up`] deletes once it no
/// longer runs. If the second rename fails the first is undone. Linux renames `new` over `exe`
/// in one step: the running process keeps its inode, and the name stays the installed app's, so
/// the process is never found under a moved-aside name. The new file is made executable first.
pub fn swap_in(exe: &Path, new: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(new, fs::Permissions::from_mode(0o755))?;
    }
    swap_names(exe, new)
}

#[cfg(target_os = "linux")]
fn swap_names(exe: &Path, new: &Path) -> io::Result<()> {
    fs::rename(new, exe)
}

#[cfg(not(target_os = "linux"))]
fn swap_names(exe: &Path, new: &Path) -> io::Result<()> {
    let old = exe.with_file_name(OLD);
    match fs::remove_file(&old) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let moved_aside = match fs::rename(exe, &old) {
        Ok(()) => true,
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        Err(e) => return Err(e),
    };
    if let Err(e) = fs::rename(new, exe) {
        if moved_aside {
            let _ = fs::rename(&old, exe);
        }
        return Err(e);
    }
    Ok(())
}

/// Deletes what an earlier update or install left beside `exe`: the app it replaced (Linux
/// replaces it in place), and setup's copy. Whatever is still in use stays for the next start. A
/// cut-off download is the updater's: it starts over in the same file.
pub fn clean_up(exe: &Path) {
    #[cfg(not(target_os = "linux"))]
    let _ = fs::remove_file(exe.with_file_name(OLD));
    let _ = fs::remove_file(exe.with_file_name(SETUP_COPY));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn a_swap_replaces_the_app_in_place_and_leaves_nothing_aside() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join(EXE);
        let new = dir.path().join(STAGED);
        fs::write(&exe, b"old").unwrap();
        fs::write(&new, b"new").unwrap();
        // A process running `old` holds this open: it keeps the replaced inode.
        let running = fs::File::open(&exe).unwrap();
        let files = || {
            fs::read_dir(dir.path())
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect::<Vec<_>>()
        };
        swap_in(&exe, &new).unwrap();
        assert_eq!(fs::read(&exe).unwrap(), b"new");
        assert_eq!(
            fs::metadata(&exe).unwrap().permissions().mode() & 0o777,
            0o755
        );
        assert_eq!(files(), [EXE]);
        assert_eq!(io::read_to_string(running).unwrap(), "old");
        // A second update while the first one still runs lands on the same name.
        fs::write(&new, b"newer").unwrap();
        swap_in(&exe, &new).unwrap();
        assert_eq!(fs::read(&exe).unwrap(), b"newer");
        assert_eq!(files(), [EXE]);
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn a_swap_moves_the_running_app_aside_and_the_next_start_clears_it() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join(EXE);
        let new = dir.path().join(STAGED);
        fs::write(&exe, b"old").unwrap();
        fs::write(&new, b"new").unwrap();
        swap_in(&exe, &new).unwrap();
        assert_eq!(fs::read(&exe).unwrap(), b"new");
        assert_eq!(fs::read(dir.path().join(OLD)).unwrap(), b"old");
        assert!(!new.exists());
        clean_up(&exe);
        assert!(!dir.path().join(OLD).exists());
        assert!(exe.exists());
    }

    fn sign_bytes(kp: &minisign::KeyPair, payload: &[u8], comment: &str) -> String {
        minisign::sign(Some(&kp.pk), &kp.sk, payload, Some(comment), None)
            .expect("sign")
            .to_string()
    }

    #[test]
    fn signature_verification_binds_payload_asset_and_version() {
        let kp = minisign::KeyPair::generate_unencrypted_keypair(minisign::KeyAlgorithm::Ed25519)
            .expect("keypair");
        let pubkey_b64 = kp.pk.to_base64();
        let pubkey_box = kp.pk.to_box().expect("box").into_string();
        let version = Version {
            major: 0,
            minor: 5,
            patch: 0,
        };
        let payload = b"signed lobby binary payload";
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(STAGED);
        fs::write(&file, payload).unwrap();

        let good_sig = sign_bytes(&kp, payload, &trusted_comment(ASSET, version));
        assert_eq!(
            verify_file_signature(&file, &pubkey_b64, &good_sig, ASSET, version),
            Ok(())
        );
        assert_eq!(
            verify_file_signature(&file, &pubkey_box, &good_sig, ASSET, version),
            Ok(())
        );

        // Wrong filename in trusted comment (e.g. Linux binary replayed on Windows).
        let wrong_file_sig = sign_bytes(&kp, payload, &trusted_comment("other-binary", version));
        assert_eq!(
            verify_file_signature(&file, &pubkey_b64, &wrong_file_sig, ASSET, version),
            Err(UpdateError::Untrusted)
        );

        // Wrong version in trusted comment (downgrade/replay attack).
        let older = Version {
            major: 0,
            minor: 4,
            patch: 9,
        };
        let wrong_version_sig = sign_bytes(&kp, payload, &trusted_comment(ASSET, older));
        assert_eq!(
            verify_file_signature(&file, &pubkey_b64, &wrong_version_sig, ASSET, version),
            Err(UpdateError::Untrusted)
        );

        // Duplicate fields in trusted comment are rejected.
        let dup_comment = format!("file:{ASSET}\tfile:evil\tversion:{version}");
        let dup_sig = sign_bytes(&kp, payload, &dup_comment);
        assert_eq!(
            verify_file_signature(&file, &pubkey_b64, &dup_sig, ASSET, version),
            Err(UpdateError::Untrusted)
        );

        // Wrong public key is rejected.
        let other =
            minisign::KeyPair::generate_unencrypted_keypair(minisign::KeyAlgorithm::Ed25519)
                .expect("other keypair");
        assert_eq!(
            verify_file_signature(&file, &other.pk.to_base64(), &good_sig, ASSET, version),
            Err(UpdateError::Untrusted)
        );

        // Malformed public key or signature fails closed.
        assert_eq!(
            verify_file_signature(&file, "not-a-key", &good_sig, ASSET, version),
            Err(UpdateError::Untrusted)
        );
        assert_eq!(
            verify_file_signature(&file, &pubkey_b64, "not-a-sig", ASSET, version),
            Err(UpdateError::Untrusted)
        );

        // Tampered file fails verification.
        fs::write(&file, b"tampered lobby binary payload").unwrap();
        assert_eq!(
            verify_file_signature(&file, &pubkey_b64, &good_sig, ASSET, version),
            Err(UpdateError::Untrusted)
        );
    }
}
