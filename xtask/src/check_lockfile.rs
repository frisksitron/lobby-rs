//! `cargo xtask check-lockfile`: fails in under a second when `Cargo.lock` has drifted from
//! `Cargo.toml`. Docker and Linux release builds pass `--locked`, so catching drift here avoids
//! burning a CI run on a stale lockfile.

use std::path::Path;

/// Returns one finding if `Cargo.lock` is out of sync with the workspace manifests.
pub fn check(workspace: &Path) -> Result<Vec<String>, String> {
    let out = crate::workspace_cargo(env!("CARGO"))
        .args(["metadata", "--locked", "--format-version", "1"])
        .current_dir(workspace)
        .output()
        .map_err(|e| format!("cargo metadata: {e}"))?;
    if out.status.success() {
        return Ok(Vec::new());
    }
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
    Ok(vec![format!(
        "Cargo.lock is out of sync with Cargo.toml (run `cargo check` to update it): {stderr}"
    )])
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn stale_lockfile_is_refused() {
        let dir = std::env::temp_dir().join(format!("lobby-check-lockfile-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src")).expect("src dir");
        fs::write(dir.join("src/lib.rs"), "").expect("lib.rs");
        fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        )
        .expect("Cargo.toml v0.1.0");
        // Generate an initial matching lockfile, then bump Cargo.toml without updating it.
        let status = crate::workspace_cargo(env!("CARGO"))
            .args(["generate-lockfile"])
            .current_dir(&dir)
            .status()
            .expect("generate-lockfile");
        assert!(status.success(), "generate-lockfile failed");
        assert!(check(&dir).expect("check synced").is_empty());

        fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"demo\"\nversion = \"0.2.0\"\nedition = \"2024\"\n",
        )
        .expect("Cargo.toml v0.2.0");
        let findings = check(&dir).expect("check stale");
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert!(
            findings[0].contains("Cargo.lock is out of sync"),
            "{findings:?}"
        );
    }
}
