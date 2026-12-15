//! Publishing the apps. `cargo xtask release <version>` refuses a commit subject that
//! breaks the rules in `changelog.rs`, writes the release's entry into `CHANGELOG.md`, bumps the
//! workspace version, commits, tags `v<version>` and pushes; the tag's CI run
//! (`.github/workflows/release.yml`) then runs `cargo xtask dist` on each system and attaches
//! its files to a GitHub Release, which every published app reads within the hour. On Windows:
//!
//! - `LobbySetup.exe`: the release `lobby`, built knowing its repository, so it installs and
//!   updates itself from that repository's Releases.
//! - `latest.json`: the version, size and SHA-256 the app checks a download against.
//! - `release-notes.md`: the newest changelog entry, as the Release's description. It is not an
//!   asset.
//!
//! On x86_64 Linux the same two files are `lobby-linux-x86_64` and `latest-linux.json`, and the
//! notes are the Windows job's.

use std::{
    env, fs,
    io::Cursor,
    path::{Path, PathBuf},
};

use minisign::{PublicKey, PublicKeyBox, SecretKey, SecretKeyBox};
use sha2::{Digest as _, Sha256};

use crate::{changelog, git};

const SIGNING_KEY_ENV: &str = "LOBBY_SIGNING_KEY";
const SIGNING_PASSWORD_ENV: &str = "LOBBY_SIGNING_PASSWORD";
const UPDATE_PUBKEY_ENV: &str = "LOBBY_UPDATE_PUBKEY";
const REQUIRED_RELEASE_SECRETS: [&str; 6] = [
    SIGNING_KEY_ENV,
    "ANDROID_KEYSTORE_BASE64",
    "ANDROID_KEYSTORE_PASSWORD",
    "ANDROID_KEY_ALIAS",
    "ANDROID_KEY_PASSWORD",
    "ANDROID_GOOGLE_SERVICES_JSON_BASE64",
];

const NOTES: &str = "release-notes.md";
const DLL_CRT: &[u8] = b"vcruntime140.dll";
/// The newest glibc a Linux build may need: the one on the `ubuntu-24.04` runner that builds a
/// release, and so the oldest system a Release's app is promised to start on.
const GLIBC_CEILING: (u32, u32) = (2, 39);

/// What one system's `dist` builds and checks.
struct Target {
    /// The release asset, and the file `cargo build` writes it from.
    asset: &'static str,
    built: &'static str,
    manifest: &'static str,
    /// Whether this system's job writes the Release's description.
    writes_notes: bool,
    /// Whether the shipped copy drops the debug info a release build embeds: Windows keeps it in
    /// a `.pdb` beside the exe, and on Linux it would be four fifths of every update's download.
    strip_debug: bool,
    /// Fails when the app needs a runtime that a system it is promised to run on lacks.
    check: fn(&[u8]) -> Result<(), String>,
}

const WINDOWS: Target = Target {
    asset: "LobbySetup.exe",
    built: "lobby.exe",
    manifest: "latest.json",
    writes_notes: true,
    strip_debug: false,
    check: check_windows_runtime,
};

const LINUX: Target = Target {
    asset: "lobby-linux-x86_64",
    built: "lobby",
    manifest: "latest-linux.json",
    writes_notes: false,
    strip_debug: true,
    check: check_glibc,
};

fn host_target() -> Result<&'static Target, String> {
    if cfg!(windows) {
        Ok(&WINDOWS)
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Ok(&LINUX)
    } else {
        Err("dist builds the Windows app on Windows and the Linux app on x86_64 Linux".into())
    }
}

/// Import table names are plain ASCII. A dependency built against the DLL C runtime brings this
/// import back, and a Windows without the Visual C++ runtime then cannot start the app.
fn check_windows_runtime(app: &[u8]) -> Result<(), String> {
    if app
        .windows(DLL_CRT.len())
        .any(|w| w.eq_ignore_ascii_case(DLL_CRT))
    {
        return Err(
            "lobby.exe imports VCRUNTIME140.dll: a dependency links the DLL C runtime".into(),
        );
    }
    Ok(())
}

/// The newest `GLIBC_<major>.<minor>` the binary asks the system for, read from the version names
/// in its dynamic symbol table (each ends in a NUL).
fn glibc_needed(app: &[u8]) -> Option<(u32, u32)> {
    const PREFIX: &[u8] = b"GLIBC_";
    let mut newest = None;
    for (at, _) in app
        .windows(PREFIX.len())
        .enumerate()
        .filter(|(_, w)| *w == PREFIX)
    {
        let rest = &app[at + PREFIX.len()..];
        let Some(end) = rest.iter().position(|&b| b == 0) else {
            continue;
        };
        let Ok(name) = std::str::from_utf8(&rest[..end]) else {
            continue;
        };
        let mut parts = name.split('.').map(|p| p.parse::<u32>().ok());
        if let (Some(Some(major)), Some(Some(minor))) = (parts.next(), parts.next()) {
            newest = newest.max(Some((major, minor)));
        }
    }
    newest
}

fn check_glibc(app: &[u8]) -> Result<(), String> {
    match glibc_needed(app) {
        Some(needed) if needed > GLIBC_CEILING => Err(format!(
            "lobby needs glibc {}.{}, newer than the {}.{} of ubuntu-24.04: build it there",
            needed.0, needed.1, GLIBC_CEILING.0, GLIBC_CEILING.1
        )),
        _ => Ok(()),
    }
}

/// The bytes of `built` without its debug info (its symbols stay, so a backtrace names functions),
/// made through `scratch`, which is deleted again.
fn without_debug_info(built: &Path, scratch: &Path) -> Result<Vec<u8>, String> {
    fs::copy(built, scratch).map_err(|e| format!("{}: {e}", scratch.display()))?;
    let status = std::process::Command::new("strip")
        .arg("--strip-debug")
        .arg(scratch)
        .status()
        .map_err(|e| format!("strip: {e}"))?;
    let bytes = fs::read(scratch).map_err(|e| format!("{}: {e}", scratch.display()));
    let _ = fs::remove_file(scratch);
    if !status.success() {
        return Err("strip failed".into());
    }
    bytes
}

fn non_empty_env(name: &str) -> Option<String> {
    env::var(name).ok().filter(|v| !v.trim().is_empty())
}

fn parse_public_key(raw: &str) -> Result<PublicKey, String> {
    let trimmed = raw.trim();
    let pk = if trimmed.contains('\n') {
        PublicKey::from_box(PublicKeyBox::from_string(trimmed).map_err(|e| e.to_string())?)
    } else {
        PublicKey::from_base64(trimmed)
    };
    pk.map_err(|e| format!("{UPDATE_PUBKEY_ENV}: {e}"))
}

fn load_signing_key(
    raw_key: &str,
    password: Option<String>,
    expected_pubkey: Option<&str>,
) -> Result<(PublicKey, SecretKey), String> {
    let trimmed = raw_key.trim();
    let boxed = if trimmed.contains('\n') {
        trimmed.to_owned()
    } else {
        format!("untrusted comment: minisign secret key\n{trimmed}")
    };
    let sk_box =
        SecretKeyBox::from_string(&boxed).map_err(|e| format!("{SIGNING_KEY_ENV}: {e}"))?;
    let sk = match password {
        Some(pw) => sk_box.into_secret_key(Some(pw)),
        None => sk_box.into_unencrypted_secret_key(),
    }
    .map_err(|e| format!("{SIGNING_KEY_ENV}: {e}"))?;
    let pk = PublicKey::from_secret_key(&sk).map_err(|e| format!("{SIGNING_KEY_ENV}: {e}"))?;
    if let Some(expected) = expected_pubkey {
        let parsed = parse_public_key(expected)?;
        if parsed != pk {
            return Err(format!(
                "{UPDATE_PUBKEY_ENV} does not match {SIGNING_KEY_ENV}"
            ));
        }
    }
    Ok((pk, sk))
}

fn sign_release(
    pk: &PublicKey,
    sk: &SecretKey,
    app: &[u8],
    asset: &str,
    version: &str,
) -> Result<String, String> {
    let trusted_comment = format!("file:{asset}\tversion:{version}");
    let untrusted_comment = format!("Lobby {version} ({asset})");
    minisign::sign(
        Some(pk),
        sk,
        Cursor::new(app),
        Some(&trusted_comment),
        Some(&untrusted_comment),
    )
    .map(|sig| sig.to_string())
    .map_err(|e| format!("minisign sign: {e}"))
}

/// Builds the release app for `repo` (`owner/name`) and writes `dist/` at the workspace root.
pub fn dist(workspace: &Path, repo: &str, allow_unsigned: bool) -> Result<PathBuf, String> {
    let target = host_target()?;
    if repo.split('/').filter(|part| !part.is_empty()).count() != 2 {
        return Err(format!("--repo wants owner/name, got {repo:?}"));
    }
    let configured_pubkey = non_empty_env(UPDATE_PUBKEY_ENV);
    let signing = match non_empty_env(SIGNING_KEY_ENV) {
        Some(raw) => Some(load_signing_key(
            &raw,
            non_empty_env(SIGNING_PASSWORD_ENV),
            configured_pubkey.as_deref(),
        )?),
        None => None,
    };
    let build_pubkey = match (&signing, configured_pubkey.as_deref()) {
        (Some((pk, _)), _) => Some(pk.to_base64()),
        (None, Some(_)) => {
            return Err(format!(
                "{UPDATE_PUBKEY_ENV} is set without {SIGNING_KEY_ENV}: refusing to build a \
                 pubkey-enforcing binary with an unsigned manifest"
            ));
        }
        (None, None) if allow_unsigned => None,
        (None, None) => {
            return Err(format!(
                "{SIGNING_KEY_ENV} is required for release builds (pass --allow-unsigned for \
                 local unsigned testing)"
            ));
        }
    };
    let entries = changelog::parse(&changelog::read(workspace)?)?;
    let newest = match entries.first() {
        Some(entry) if entry.version == env!("CARGO_PKG_VERSION") => entry,
        _ => {
            return Err(format!(
                "{} has no newest entry for {}",
                changelog::FILE,
                env!("CARGO_PKG_VERSION")
            ));
        }
    };
    let mut build = crate::workspace_cargo(env!("CARGO"));
    build
        .args([
            "build",
            "--release",
            "-p",
            "lobby-desktop",
            "--bin",
            "lobby",
        ])
        .env("LOBBY_UPDATE_REPO", repo)
        .current_dir(workspace);
    if let Some(pubkey) = &build_pubkey {
        build.env(UPDATE_PUBKEY_ENV, pubkey);
    }
    let status = build.status().map_err(|e| format!("cargo build: {e}"))?;
    if !status.success() {
        return Err("cargo build failed".into());
    }
    let built = crate::target_dir(workspace)
        .join("release")
        .join(target.built);
    let out = workspace.join("dist");
    fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    let app = if target.strip_debug {
        without_debug_info(&built, &out.join(format!("{}.strip", target.asset)))?
    } else {
        fs::read(&built).map_err(|e| format!("{}: {e}", built.display()))?
    };
    (target.check)(&app)?;
    fs::write(out.join(target.asset), &app).map_err(|e| format!("{}: {e}", target.asset))?;
    let sha256: String = Sha256::digest(&app)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let signature = signing
        .as_ref()
        .map(|(pk, sk)| sign_release(pk, sk, &app, target.asset, env!("CARGO_PKG_VERSION")))
        .transpose()?;
    let mut manifest = serde_json::json!({
        "version": env!("CARGO_PKG_VERSION"),
        "size": app.len(),
        "sha256": sha256,
    });
    if let Some(sig) = signature {
        manifest["signature"] = serde_json::Value::String(sig);
    }
    let manifest = serde_json::to_string_pretty(&manifest).expect("JSON");
    fs::write(out.join(target.manifest), manifest + "\n")
        .map_err(|e| format!("{}: {e}", target.manifest))?;
    if target.writes_notes {
        fs::write(out.join(NOTES), newest.body()).map_err(|e| format!("{NOTES}: {e}"))?;
    }
    Ok(out)
}

/// Writes the release's changelog entry and bumps the workspace to `version`, commits and tags
/// it, and pushes both when there is an `origin`.
pub fn release(workspace: &Path, version: &str) -> Result<String, String> {
    let next = parse(version).ok_or_else(|| format!("{version:?} is not major.minor.patch"))?;
    let current = env!("CARGO_PKG_VERSION");
    if next <= parse(current).expect("the workspace version parses") {
        return Err(format!("{version} is not newer than {current}"));
    }
    let git = |args: &[&str]| git(workspace, args);
    if !git(&["status", "--porcelain", "--untracked-files=no"])?.is_empty() {
        return Err("commit or drop your changes first: a release is one commit".into());
    }
    let subjects = changelog::subjects_since_last_tag(workspace)?;
    let date = changelog::head_date(workspace)?;
    let entry = changelog::entry(version, &date, &subjects).map_err(|problems| {
        format!(
            "reword these commits first (see AGENTS.md, Commits):\n{}",
            problems.join("\n")
        )
    })?;
    preflight(workspace)?;
    let changelog_path = workspace.join(changelog::FILE);
    let changelog_text = changelog::prepend(&changelog::read(workspace)?, &entry)?;
    let manifest = workspace.join("Cargo.toml");
    let text = fs::read_to_string(&manifest).map_err(|e| format!("Cargo.toml: {e}"))?;
    let from = format!("[workspace.package]\nversion = \"{current}\"");
    if !text.contains(&from) {
        return Err("Cargo.toml has no `version` right under [workspace.package]".into());
    }
    let to = format!("[workspace.package]\nversion = \"{version}\"");
    fs::write(&manifest, text.replacen(&from, &to, 1)).map_err(|e| format!("Cargo.toml: {e}"))?;
    fs::write(&changelog_path, changelog_text).map_err(|e| format!("{}: {e}", changelog::FILE))?;
    // Cargo.lock names each workspace crate's version.
    let status = crate::workspace_cargo(env!("CARGO"))
        .args(["update", "--workspace", "--offline"])
        .current_dir(workspace)
        .status()
        .map_err(|e| format!("cargo update: {e}"))?;
    if !status.success() {
        return Err("cargo update --workspace failed".into());
    }
    let tag = format!("v{version}");
    let message = format!("build: release {version}");
    git(&["commit", "-a", "-m", &message])?;
    git(&["tag", "-a", &tag, "-m", &message])?;
    if git(&["remote", "get-url", "origin"]).is_err() {
        return Ok(format!(
            "tagged {tag}; no `origin` yet, so push it yourself: git push --atomic origin HEAD {tag}"
        ));
    }
    git(&["push", "--atomic", "origin", "HEAD", &tag])?;
    Ok(format!(
        "pushed {tag}: CI builds it and publishes the Release, and the apps update within the hour"
    ))
}

fn preflight(workspace: &Path) -> Result<(), String> {
    if git(workspace, &["remote", "get-url", "origin"]).is_ok() {
        check_signing_secret(workspace)?;
    }
    if !crate::gates::run(workspace) {
        return Err("gates failed: refusing to tag or push an unverified release".into());
    }
    let spec_findings = crate::check_spec::check_strict(workspace)?;
    if !spec_findings.is_empty() {
        return Err(format!(
            "check-spec (strict) failed:\n{}",
            spec_findings.join("\n")
        ));
    }
    #[cfg(not(target_os = "linux"))]
    crate::check_linux::check_clippy(workspace)?;
    crate::check_linux::check_notices(workspace)?;
    Ok(())
}

/// Verifies the required desktop and Android signing secrets exist in GitHub Actions when `gh`
/// is available so release builds will not fail closed after the tag is pushed.
fn check_signing_secret(workspace: &Path) -> Result<(), String> {
    let Ok(out) = std::process::Command::new("gh")
        .args(["secret", "list", "--json", "name"])
        .current_dir(workspace)
        .output()
    else {
        return Ok(());
    };
    if !out.status.success() {
        return Err(format!(
            "gh secret list failed (authenticate `gh` so release can verify release secrets): \
             {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let body = String::from_utf8_lossy(&out.stdout);
    let missing = missing_release_secrets(&body)?;
    if !missing.is_empty() {
        return Err(format!(
            "GitHub Actions secret(s) not configured: {} (set each with `gh secret set <NAME>` \
             before releasing)",
            missing.join(", ")
        ));
    }
    Ok(())
}

fn missing_release_secrets(json: &str) -> Result<Vec<&'static str>, String> {
    let entries: Vec<serde_json::Value> =
        serde_json::from_str(json).map_err(|e| format!("gh secret list JSON: {e}"))?;
    let present: std::collections::HashSet<&str> = entries
        .iter()
        .filter_map(|entry| entry.get("name").and_then(|v| v.as_str()))
        .collect();
    Ok(REQUIRED_RELEASE_SECRETS
        .into_iter()
        .filter(|name| !present.contains(name))
        .collect())
}

fn parse(version: &str) -> Option<(u32, u32, u32)> {
    let mut parts = version.split('.').map(|p| p.parse::<u32>().ok());
    let v = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A binary's dynamic string table: names, each ended by a NUL.
    fn strings(names: &[&str]) -> Vec<u8> {
        names
            .iter()
            .flat_map(|n| format!("{n}\0").into_bytes())
            .collect()
    }

    #[test]
    fn a_linux_app_may_need_the_ceilings_glibc_and_nothing_newer() {
        let at_ceiling = strings(&["GLIBC_2.2.5", "GLIBC_2.39", "libc.so.6", "GLIBC_TUNABLES"]);
        assert_eq!(glibc_needed(&at_ceiling), Some((2, 39)));
        assert!(check_glibc(&at_ceiling).is_ok());

        let too_new = strings(&["GLIBC_2.17", "GLIBC_2.43", "GLIBC_2.38"]);
        let refused = check_glibc(&too_new).unwrap_err();
        assert!(
            refused.contains("2.43") && refused.contains("2.39"),
            "{refused}"
        );

        assert_eq!(glibc_needed(&strings(&["libc.so.6"])), None);
    }

    #[test]
    fn signing_binds_asset_and_version_and_checks_public_key_match() {
        let kp = minisign::KeyPair::generate_unencrypted_keypair(minisign::KeyAlgorithm::Ed25519)
            .expect("keypair");
        let sk_box = kp.sk.to_box(None).expect("secret box").into_string();
        let pk_b64 = kp.pk.to_base64();

        let (pk, sk) = load_signing_key(&sk_box, None, Some(&pk_b64)).expect("load key");
        assert_eq!(pk, kp.pk);

        let payload = b"release payload bytes";
        let sig_text = sign_release(&pk, &sk, payload, "LobbySetup.exe", "0.4.2").expect("sign");
        let sig_box = minisign::SignatureBox::from_string(&sig_text).expect("signature box");
        assert_eq!(
            sig_box.trusted_comment().expect("trusted comment"),
            "file:LobbySetup.exe\tversion:0.4.2"
        );
        minisign::verify(&pk, &sig_box, Cursor::new(payload), true, false, false)
            .expect("signature verifies");

        let other =
            minisign::KeyPair::generate_unencrypted_keypair(minisign::KeyAlgorithm::Ed25519)
                .expect("other keypair");
        let err = load_signing_key(&sk_box, None, Some(&other.pk.to_base64())).unwrap_err();
        assert!(err.contains("does not match"), "{err}");
    }

    #[test]
    fn signing_secret_check_detects_missing_or_present_keys() {
        assert_eq!(
            missing_release_secrets("[]").expect("empty list"),
            REQUIRED_RELEASE_SECRETS.to_vec()
        );
        let all_json = serde_json::Value::Array(
            REQUIRED_RELEASE_SECRETS
                .iter()
                .map(|name| serde_json::json!({ "name": name }))
                .collect(),
        )
        .to_string();
        assert!(
            missing_release_secrets(&all_json)
                .expect("configured list")
                .is_empty()
        );
    }
}
