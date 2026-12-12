//! `cargo xtask check-ui`: enforces Lobby's self-owned desktop UI layer rules:
//!
//! 1. **Boundary:** non-test code under `crates/lobby-desktop/src/ui/` imports nothing from
//!    `crate::components`, `lobby_client`, or `lobby_protocol`.
//! 2. **No `gpui_kit`:** nothing under `crates/lobby-desktop/` references `gpui_kit`.
//! 3. **No raw colour literals in views:** non-test code outside the allowlisted colour-definition
//!    files does not call `rgb(`, `rgba(`, or `hsla(` without a `// color: <why>` comment.
//! 4. **Global audit:** every `impl Global for <Type>` in `crates/lobby-desktop/src/` is either
//!    in the documented allowlist below or carries a `// global: <why>` comment.

use std::{
    fmt, fs, io,
    path::{Path, PathBuf},
};

const DESKTOP_ROOT: &str = "crates/lobby-desktop";
const COLOR_MARKER: &str = "// color:";
const GLOBAL_MARKER: &str = "// global:";

/// Files relative to `crates/lobby-desktop/` where colour literals define theme tokens, shadows,
/// palette ramps, or primitive fallbacks.
const COLOR_ALLOWLIST: &[&str] = &[
    "src/ui/theme.rs",
    "src/ui/contrast.rs",
    "src/ui/surface.rs",
    "src/ui/icons.rs",
    "src/ui/dialog.rs",
    "src/ui/toast.rs",
    "src/ui/popover.rs",
    "src/ui/scrollbar.rs",
    "src/ui/otp.rs",
    "src/ui/input/state.rs",
    "src/ui/markdown/rich_text.rs",
    "src/components/share/ink.rs",
    "src/components/avatar.rs",
    "src/components/chrome/title_bar.rs",
];

/// Every legitimate GPUI `Global` in `crates/lobby-desktop/src/`, paired with its defining file
/// (relative to `crates/lobby-desktop/`). Adding a new global requires updating this list or
/// writing a `// global: <why>` comment so redraw-broadening state is explicit in review.
const GLOBAL_ALLOWLIST: &[(&str, &str)] = &[
    // App runtime and host services
    ("src/runtime.rs", "TokioRuntime"),
    ("src/updates.rs", "UpdatesGlobal"),
    ("src/settings/voice_shared.rs", "VoiceShared"),
    ("src/components/emotes/images.rs", "EmoteTickScheduler"),
    ("src/os_toasts/linux.rs", "Desktop"),
    // Self-owned UI layer globals
    ("src/ui/theme.rs", "Theme"),
    ("src/ui/theme.rs", "ElevationStack"),
    ("src/ui/style.rs", "GlobalState"),
    ("src/ui/contrast.rs", "Colours"),
    ("src/ui/root.rs", "RootKeyBindings"),
    ("src/ui/root.rs", "PluginRegistry"),
    ("src/ui/menu.rs", "NativeMenuRegistry"),
    ("src/ui/markdown/selection.rs", "SelectionStore"),
    ("src/ui/input/mod.rs", "InputKeybindingsInstalled"),
    ("src/ui/focus.rs", "WindowRoots"),
    ("src/ui/focus_trap.rs", "FocusTrapBindings"),
    ("src/ui/focus_visible.rs", "FocusVisible"),
    // Automation and test recorders
    ("src/files.rs", "FileRecorder"),
    ("src/links.rs", "LinkRecorder"),
    ("src/clipboard.rs", "CopyRecorder"),
    ("src/os_toasts.rs", "OsToastRecorder"),
    ("src/automation/mod.rs", "StartFault"),
    ("src/automation/pipe.rs", "Channel"),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rule {
    UiBoundary(&'static str),
    GpuiKit,
    RawColor(&'static str),
    UnauditedGlobal(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub path: PathBuf,
    pub line: usize,
    pub rule: Rule,
}

impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.rule {
            Rule::UiBoundary(forbidden) => write!(
                f,
                "{}:{}: `src/ui/` must not depend on `{forbidden}`",
                self.path.display(),
                self.line
            ),
            Rule::GpuiKit => write!(
                f,
                "{}:{}: `gpui_kit` has been removed; use `gpui` and `crate::ui`",
                self.path.display(),
                self.line
            ),
            Rule::RawColor(callee) => write!(
                f,
                "{}:{}: raw colour literal `{callee}(..)` in a view: use `cx.theme()`, or add \
                 `{COLOR_MARKER} <why>`",
                self.path.display(),
                self.line
            ),
            Rule::UnauditedGlobal(ty) => write!(
                f,
                "{}:{}: `impl Global for {ty}` is not in `check_ui::GLOBAL_ALLOWLIST`: register \
                 it there or add `{GLOBAL_MARKER} <why>`",
                self.path.display(),
                self.line
            ),
        }
    }
}

pub fn check(workspace: &Path) -> io::Result<Vec<Finding>> {
    let desktop = workspace.join(DESKTOP_ROOT);
    let mut files = Vec::new();
    collect(&desktop, &mut files)?;
    files.sort();
    let mut findings = Vec::new();
    for path in files {
        let shown = path.strip_prefix(workspace).unwrap_or(&path).to_owned();
        let rel = normalized_rel(&path, &desktop);
        let text = fs::read_to_string(&path)?;
        findings.extend(check_file(&rel, &shown, &text));
    }
    Ok(findings)
}

fn collect(dir: &Path, files: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            collect(&path, files)?;
        } else if path.extension().is_some_and(|e| e == "rs") {
            files.push(path);
        }
    }
    Ok(())
}

fn normalized_rel(path: &Path, root: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn check_file(rel: &str, shown: &Path, text: &str) -> Vec<Finding> {
    let raw_lines: Vec<&str> = text.lines().collect();
    let code_lines = strip_comments_and_strings(text);
    let mut findings = Vec::new();

    // Rule 2: `gpui_kit` is banned everywhere in `crates/lobby-desktop/`, tests included.
    for (ix, code) in code_lines.iter().enumerate() {
        if has_word(code, "gpui_kit") {
            findings.push(Finding {
                path: shown.to_owned(),
                line: ix + 1,
                rule: Rule::GpuiKit,
            });
        }
    }

    if !rel.starts_with("src/") {
        return findings;
    }

    let in_ui = rel.starts_with("src/ui/");
    let color_allowed = COLOR_ALLOWLIST.contains(&rel);

    for (ix, (raw, code)) in raw_lines.iter().zip(code_lines.iter()).enumerate() {
        if raw.trim_start().starts_with("#[cfg(test)]") {
            break;
        }
        let line = ix + 1;

        // Rule 1: `src/ui/` must not import or reference `crate::components`, `lobby_client`, or
        // `lobby_protocol`.
        if in_ui && let Some(forbidden) = forbidden_ui_ref(code) {
            findings.push(Finding {
                path: shown.to_owned(),
                line,
                rule: Rule::UiBoundary(forbidden),
            });
        }

        // Rule 3: no raw colour literals in non-allowlisted view files.
        if !color_allowed
            && !raw.contains(COLOR_MARKER)
            && let Some(callee) = raw_color_call(code)
        {
            findings.push(Finding {
                path: shown.to_owned(),
                line,
                rule: Rule::RawColor(callee),
            });
        }

        // Rule 4: every `impl Global for <Type>` must be allowlisted or explained.
        if let Some(ty) = global_impl_type(code) {
            let allowlisted = GLOBAL_ALLOWLIST.contains(&(rel, ty.as_str()));
            let documented = raw.contains(GLOBAL_MARKER)
                || ix
                    .checked_sub(1)
                    .is_some_and(|prev| raw_lines[prev].contains(GLOBAL_MARKER));
            if !allowlisted && !documented {
                findings.push(Finding {
                    path: shown.to_owned(),
                    line,
                    rule: Rule::UnauditedGlobal(ty),
                });
            }
        }
    }

    findings
}

fn forbidden_ui_ref(code: &str) -> Option<&'static str> {
    if has_word(code, "lobby_client") {
        return Some("lobby_client");
    }
    if has_word(code, "lobby_protocol") {
        return Some("lobby_protocol");
    }
    if has_crate_components(code) {
        return Some("crate::components");
    }
    None
}

/// Matches `crate::components` as a path even with spaces around `::`, while ignoring substrings
/// like `my_crate::components` or `crate::components_extra`.
fn has_crate_components(code: &str) -> bool {
    code.match_indices("crate").any(|(at, _)| {
        let before = code[..at].chars().next_back();
        if before.is_some_and(is_ident) {
            return false;
        }
        let rest = code[at + "crate".len()..].trim_start();
        let Some(rest) = rest.strip_prefix("::") else {
            return false;
        };
        let rest = rest.trim_start();
        let Some(after) = rest.strip_prefix("components") else {
            return false;
        };
        !after.chars().next().is_some_and(is_ident)
    })
}

fn raw_color_call(code: &str) -> Option<&'static str> {
    for callee in ["rgb", "rgba", "hsla"] {
        let needle = format!("{callee}(");
        let found = code.match_indices(&needle).any(|(at, _)| {
            let before = code[..at].chars().next_back();
            !before.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '.')
                && !code[..at].trim_end().ends_with("fn")
        });
        if found {
            return Some(callee);
        }
    }
    None
}

/// Extracts `<Type>` from `impl Global for <Type>` or `impl gpui::Global for <Type>`.
fn global_impl_type(code: &str) -> Option<String> {
    let trimmed = code.trim();
    if !trimmed.starts_with("impl") {
        return None;
    }
    let rest = trimmed.strip_prefix("impl")?;
    if rest.chars().next().is_some_and(is_ident) {
        return None;
    }
    // Skip optional generic parameter list `impl<...>`.
    let rest = rest.trim_start();
    let rest = if rest.starts_with('<') {
        let end = rest.find('>')?;
        rest[end + 1..].trim_start()
    } else {
        rest
    };
    let rest = rest
        .strip_prefix("gpui::Global")
        .or_else(|| rest.strip_prefix("Global"))?;
    if rest.chars().next().is_some_and(is_ident) {
        return None;
    }
    let rest = rest.trim_start().strip_prefix("for")?;
    if rest.chars().next().is_some_and(is_ident) {
        return None;
    }
    let ty: String = rest
        .trim_start()
        .chars()
        .take_while(|&c| is_ident(c) || c == ':')
        .collect();
    (!ty.is_empty()).then_some(ty)
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn has_word(code: &str, word: &str) -> bool {
    code.match_indices(word).any(|(at, _)| {
        let before = code[..at].chars().next_back();
        let after = code[at + word.len()..].chars().next();
        !before.is_some_and(is_ident) && !after.is_some_and(is_ident)
    })
}

/// Replaces comments and string/char literals with spaces while keeping line breaks intact, so
/// every line number matches the original source.
fn strip_comments_and_strings(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let mut block_depth = 0usize;
    let mut in_line_comment = false;
    let mut in_string = false;
    let mut raw_hashes: Option<usize> = None;

    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\n' {
            in_line_comment = false;
            out.push('\n');
            i += 1;
            continue;
        }
        if in_line_comment {
            out.push(' ');
            i += 1;
            continue;
        }
        if block_depth > 0 {
            if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
                block_depth += 1;
                out.push_str("  ");
                i += 2;
            } else if b == b'*' && bytes.get(i + 1) == Some(&b'/') {
                block_depth -= 1;
                out.push_str("  ");
                i += 2;
            } else {
                out.push(' ');
                i += 1;
            }
            continue;
        }
        if let Some(hashes) = raw_hashes {
            if b == b'"' && bytes[i + 1..].starts_with(&vec![b'#'; hashes]) {
                out.push(' ');
                for _ in 0..hashes {
                    out.push(' ');
                }
                i += 1 + hashes;
                raw_hashes = None;
            } else {
                out.push(' ');
                i += 1;
            }
            continue;
        }
        if in_string {
            if b == b'\\' && i + 1 < bytes.len() && bytes[i + 1] != b'\n' {
                out.push_str("  ");
                i += 2;
            } else if b == b'"' {
                in_string = false;
                out.push(' ');
                i += 1;
            } else {
                out.push(' ');
                i += 1;
            }
            continue;
        }

        // Line or block comment start.
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            in_line_comment = true;
            out.push_str("  ");
            i += 2;
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            block_depth = 1;
            out.push_str("  ");
            i += 2;
            continue;
        }

        // Raw string literal: `r"..."`, `r#"..."#`, `br#"..."#`, `cr#"..."#`.
        let prev_is_ident = i > 0 && is_ident(bytes[i - 1] as char);
        if !prev_is_ident {
            let prefix_len = if b == b'r' {
                Some(1)
            } else if (b == b'b' || b == b'c') && bytes.get(i + 1) == Some(&b'r') {
                Some(2)
            } else {
                None
            };
            if let Some(plen) = prefix_len {
                let mut j = i + plen;
                while bytes.get(j) == Some(&b'#') {
                    j += 1;
                }
                if bytes.get(j) == Some(&b'"') {
                    let hashes = j - (i + plen);
                    raw_hashes = Some(hashes);
                    for _ in i..=j {
                        out.push(' ');
                    }
                    i = j + 1;
                    continue;
                }
            }
        }

        // Normal string literal.
        if b == b'"' {
            in_string = true;
            out.push(' ');
            i += 1;
            continue;
        }

        // Character literal (e.g. `'"'` or `'\''`), without swallowing lifetimes like `'a`.
        if b == b'\'' {
            if bytes.get(i + 1) == Some(&b'\\') {
                if let Some(end) = bytes[i + 2..]
                    .iter()
                    .position(|&c| c == b'\'' || c == b'\n')
                    && bytes[i + 2 + end] == b'\''
                {
                    let len = end + 3;
                    for _ in 0..len {
                        out.push(' ');
                    }
                    i += len;
                    continue;
                }
            } else if i + 2 < bytes.len() && bytes[i + 1] != b'\n' && bytes[i + 2] == b'\'' {
                out.push_str("   ");
                i += 3;
                continue;
            }
        }

        // Copy UTF-8 character intact.
        let ch = text[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    out.lines().map(ToOwned::to_owned).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(rel: &str, text: &str) -> Vec<(usize, Rule)> {
        check_file(rel, Path::new(rel), text)
            .into_iter()
            .map(|f| (f.line, f.rule))
            .collect()
    }

    #[test]
    fn ui_boundary_blocks_components_client_and_protocol_in_code_only() {
        let text = "\
//! `ui` imports nothing from `crate::components`, `lobby_client`, or `lobby_protocol`.
use crate::components::avatar::Avatar;
let _ = lobby_client::Settings::default();
let _ = lobby_protocol::UserId::default();
let msg = \"crate::components lobby_client lobby_protocol\";
/* crate::components::foo */
#[cfg(test)]
mod tests {
    use lobby_client::Settings;
}
";
        assert_eq!(
            rules("src/ui/button.rs", text),
            vec![
                (2, Rule::UiBoundary("crate::components")),
                (3, Rule::UiBoundary("lobby_client")),
                (4, Rule::UiBoundary("lobby_protocol")),
            ]
        );
    }

    #[test]
    fn gpui_kit_is_banned_across_desktop_sources_and_tests() {
        let text = "\
use gpui_kit::App;
// gpui_kit in a comment is fine
let s = \"gpui_kit in a string\";
#[cfg(test)]
#[gpui_kit::test]
fn t() { let _ = gpui_kit::px(1.); }
";
        assert_eq!(
            rules("tests/layout.rs", text),
            vec![(1, Rule::GpuiKit), (5, Rule::GpuiKit), (6, Rule::GpuiKit),]
        );
    }

    #[test]
    fn raw_color_literals_require_allowlist_or_reason_outside_tests() {
        let text = "\
let a = rgb(0xff00ff);
let b = rgba(0x112233ff);
let c = gpui::hsla(0., 0., 0., 1.);
let d = hsla(0., 0., 0., 0.2); // color: scrim backdrop
let e = color.to_rgb();
let f = image::Rgba([0, 0, 0, 255]);
fn rgb(v: u32) -> u32 { v }
#[cfg(test)]
fn sample() { let _ = hsla(0.5, 0.5, 0.5, 1.); }
";
        assert_eq!(
            rules("src/lobby_view/body.rs", text),
            vec![
                (1, Rule::RawColor("rgb")),
                (2, Rule::RawColor("rgba")),
                (3, Rule::RawColor("hsla")),
            ]
        );
        assert!(rules("src/ui/theme.rs", text).is_empty());
        assert!(rules("src/components/share/ink.rs", text).is_empty());
    }

    #[test]
    fn global_audit_requires_allowlist_or_reason() {
        let text = "\
impl Global for Theme {}
impl Global for UnlistedState {}
impl gpui::Global for AnotherGlobal {}
impl Global for InlineReason {} // global: shared cache
// global: needed across windows
impl Global for AboveReason {}
#[cfg(test)]
impl Global for TestOnlyGlobal {}
";
        assert_eq!(
            rules("src/ui/theme.rs", text),
            vec![
                (2, Rule::UnauditedGlobal("UnlistedState".into())),
                (3, Rule::UnauditedGlobal("AnotherGlobal".into())),
            ]
        );
        // `Theme` is only allowlisted in `src/ui/theme.rs`, not in other files.
        assert_eq!(
            rules("src/shell/mod.rs", "impl Global for Theme {}\n"),
            vec![(1, Rule::UnauditedGlobal("Theme".into()))]
        );
    }
}
