//! `cargo xtask check-linux` and `cargo xtask check-notices`: catch Linux-only clippy failures
//! and third-party license failures locally before pushing a tag to GitHub Actions.

#[cfg(target_os = "windows")]
use std::process::Command;
use std::{env, fs, path::Path};

#[cfg(target_os = "windows")]
const DEFAULT_WSL_DISTRO: &str = "Ubuntu";
#[cfg(target_os = "windows")]
const WSL_DISTRO_ENV: &str = "LOBBY_WSL_DISTRO";

/// Runs the Linux `clippy` checks (`--all-targets` and shipped) with `-D warnings`. On Windows
/// this shells into WSL (`LOBBY_WSL_DISTRO`, default `Ubuntu`) using an isolated Linux target
/// directory under `$HOME/.cache/lobby-rs-linux-target` so Windows `./target` stays untouched.
pub fn check_clippy(workspace: &Path) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        for args in [
            &[
                "clippy",
                "--locked",
                "--workspace",
                "--all-targets",
                "--",
                "-D",
                "warnings",
            ][..],
            &["clippy", "--locked", "--workspace", "--", "-D", "warnings"][..],
        ] {
            let status = crate::workspace_cargo(env!("CARGO"))
                .args(args)
                .current_dir(workspace)
                .status()
                .map_err(|e| format!("cargo {}: {e}", args.join(" ")))?;
            if !status.success() {
                return Err(format!("Linux `cargo {}` failed", args.join(" ")));
            }
        }
        Ok(())
    }

    #[cfg(target_os = "windows")]
    {
        let distro = env::var(WSL_DISTRO_ENV)
            .ok()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_WSL_DISTRO.to_owned());
        let wsl_path = windows_to_wsl_path(workspace)?;
        let script = format!(
            "set -euo pipefail; \
             export PATH=\"$HOME/.cargo/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin\"; \
             export CARGO_TARGET_DIR=\"$HOME/.cache/lobby-rs-linux-target\"; \
             cd {quoted}; \
             cargo clippy --locked --workspace --all-targets -- -D warnings; \
             cargo clippy --locked --workspace -- -D warnings",
            quoted = shell_quote(&wsl_path)
        );
        let status = Command::new("wsl")
            .args(["-d", &distro, "-e", "bash", "-lc", &script])
            .status()
            .map_err(|e| {
                format!(
                    "wsl -d {distro} failed to start ({e}): install WSL with Ubuntu + Rust + \
                     Linux dev packages (see .github/workflows/ci.yml) or set {WSL_DISTRO_ENV}"
                )
            })?;
        if !status.success() {
            return Err(format!(
                "Linux clippy failed in WSL distro `{distro}` (fix the Linux warnings above \
                 before pushing or releasing)"
            ));
        }
        Ok(())
    }

    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = workspace;
        Err("check-linux is supported on Linux (native) and Windows (via WSL)".into())
    }
}

/// Runs `cargo about generate` against `packaging/notices/about.toml` (matching the `notices`
/// job in `.github/workflows/release.yml`) and deletes the temporary HTML output afterward.
pub fn check_notices(workspace: &Path) -> Result<(), String> {
    let notices_dir = workspace.join("packaging").join("notices");
    let temp_out = env::temp_dir().join(format!("lobby-notices-{}.html", std::process::id()));
    let status = crate::workspace_cargo(env!("CARGO"))
        .args([
            "about",
            "generate",
            "-m",
            "../../crates/lobby-desktop/Cargo.toml",
            "about.hbs",
            "-o",
        ])
        .arg(&temp_out)
        .current_dir(&notices_dir)
        .status()
        .map_err(|e| {
            format!(
                "cargo about failed to start ({e}): install it with `cargo install cargo-about`"
            )
        })?;
    let _ = fs::remove_file(&temp_out);
    if !status.success() {
        return Err(
            "cargo about failed: review unaccepted crate licenses in packaging/notices/about.toml"
                .into(),
        );
    }
    Ok(())
}

/// Converts a Windows drive path (`C:\Users\...` or `\\?\C:\Users\...`) to `/mnt/c/Users/...`.
pub fn windows_to_wsl_path(path: &Path) -> Result<String, String> {
    let raw = path.to_string_lossy();
    let stripped = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    let mut chars = stripped.chars();
    let drive = chars
        .next()
        .filter(char::is_ascii_alphabetic)
        .ok_or_else(|| format!("cannot map non-drive path to WSL: {stripped}"))?;
    if chars.next() != Some(':') {
        return Err(format!("cannot map non-drive path to WSL: {stripped}"));
    }
    let rest = chars.as_str().replace('\\', "/");
    let rest = rest.trim_start_matches('/');
    Ok(format!("/mnt/{}/{}", drive.to_ascii_lowercase(), rest))
}

#[cfg(any(target_os = "windows", test))]
fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_paths_map_to_wsl_mount_paths() {
        assert_eq!(
            windows_to_wsl_path(Path::new(r"C:\Users\borris\projects\lobby-rs")).unwrap(),
            "/mnt/c/Users/borris/projects/lobby-rs"
        );
        assert_eq!(
            windows_to_wsl_path(Path::new(r"\\?\D:\work\lobby-rs")).unwrap(),
            "/mnt/d/work/lobby-rs"
        );
        assert_eq!(shell_quote("/mnt/c/a'b"), "'/mnt/c/a'\\''b'");
    }
}
