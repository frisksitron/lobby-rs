//! `cargo xtask check-cfg`: catches two cross-platform and CI-flake mistake classes before CI:
//!
//! 1. **Platform-only imports:** an unconditional `use` whose imported identifier is only
//!    referenced inside platform `#[cfg(...)]` blocks (`windows`, `linux`, `macos`, `unix`,
//!    `target_os`). It compiles on the author's OS and fails with `unused_imports` on the other.
//! 2. **Short integration test waits:** `Duration::from_secs(n)` with `n < 10` in a `WAIT`
//!    constant or `tokio::time::timeout(...)` under `crates/*/tests/integration/`, unless marked
//!    with `// wait: <why>`. Short wall-clock waits flake under parallel CI runner I/O contention.

use std::{
    collections::{BTreeMap, HashSet},
    fmt, fs, io,
    path::{Path, PathBuf},
};

const MIN_INTEGRATION_WAIT_SECS: u64 = 10;
const WAIT_MARKER: &str = "// wait:";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rule {
    PlatformOnlyImport { name: String, cfg: String },
    ShortIntegrationWait { secs: u64 },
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
            Rule::PlatformOnlyImport { name, cfg } => write!(
                f,
                "{}:{}: `{name}` is imported unconditionally but only used under `{cfg}`: gate \
                 the import with `{cfg}` or move it inside the cfg block",
                self.path.display(),
                self.line
            ),
            Rule::ShortIntegrationWait { secs } => write!(
                f,
                "{}:{}: integration wait `Duration::from_secs({secs})` is under \
                 {MIN_INTEGRATION_WAIT_SECS} s and flakes on busy CI runners: use `common::WAIT` \
                 (15 s) or add `{WAIT_MARKER} <why>`",
                self.path.display(),
                self.line
            ),
        }
    }
}

pub fn check(workspace: &Path) -> io::Result<Vec<Finding>> {
    let mut files = Vec::new();
    for root in ["crates", "xtask"] {
        let dir = workspace.join(root);
        if dir.exists() {
            collect(&dir, &mut files)?;
        }
    }
    files.sort();
    let mut findings = Vec::new();
    for path in files {
        let rel = path.strip_prefix(workspace).unwrap_or(&path).to_path_buf();
        let text = fs::read_to_string(&path)?;
        check_source(workspace, &rel, &text, &mut findings);
    }
    Ok(findings)
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            if path.file_name().is_some_and(|n| n == "target") {
                continue;
            }
            collect(&path, out)?;
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
    Ok(())
}

fn check_source(workspace: &Path, rel: &Path, text: &str, findings: &mut Vec<Finding>) {
    if is_integration_test(rel) {
        check_short_waits(rel, text, findings);
    }
    check_platform_only_imports(workspace, rel, text, findings);
}

fn is_integration_test(rel: &Path) -> bool {
    let norm = rel.to_string_lossy().replace('\\', "/");
    norm.starts_with("crates/") && norm.contains("/tests/integration/")
}

fn check_short_waits(rel: &Path, text: &str, findings: &mut Vec<Finding>) {
    let lines: Vec<&str> = text.lines().collect();
    for (idx, line) in lines.iter().enumerate() {
        let code = strip_line_comment(line);
        let is_wait_const = code.contains("const ")
            && code.contains("WAIT")
            && code.contains("Duration::from_secs(");
        let is_timeout_call =
            code.contains("tokio::time::timeout(") && code.contains("Duration::from_secs(");
        if !is_wait_const && !is_timeout_call {
            continue;
        }
        let Some(secs) = extract_from_secs_arg(code) else {
            continue;
        };
        if secs >= MIN_INTEGRATION_WAIT_SECS {
            continue;
        }
        let marked = line.contains(WAIT_MARKER)
            || (idx > 0 && lines[idx - 1].trim_start().contains(WAIT_MARKER));
        if !marked {
            findings.push(Finding {
                path: rel.to_path_buf(),
                line: idx + 1,
                rule: Rule::ShortIntegrationWait { secs },
            });
        }
    }
}

fn extract_from_secs_arg(code: &str) -> Option<u64> {
    let after = code.split_once("Duration::from_secs(")?.1;
    let end = after.find(')')?;
    let raw = after[..end].trim().replace('_', "");
    raw.parse::<u64>().ok()
}

fn strip_line_comment(line: &str) -> &str {
    match line.find("//") {
        Some(pos) => &line[..pos],
        None => line,
    }
}

#[derive(Debug, Clone)]
enum TokKind {
    Ident(String),
    Attr(String),
    Semi,
    LBrace,
    RBrace,
    LParen,
    RParen,
    Punct(char),
}

#[derive(Debug, Clone)]
struct Tok {
    kind: TokKind,
    line: usize,
}

/// Minimal Rust lexer that ignores comments, strings, raw strings, and char literals so brace
/// depth and identifier scans never trip on prose or fixtures.
fn lex(src: &str) -> Vec<Tok> {
    let b = src.as_bytes();
    let len = b.len();
    let mut i = 0;
    let mut line = 1usize;
    let mut out = Vec::new();
    while i < len {
        let c = b[i];
        if c == b'\n' {
            line += 1;
            i += 1;
            continue;
        }
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Line comment.
        if c == b'/' && i + 1 < len && b[i + 1] == b'/' {
            while i < len && b[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Nested block comment.
        if c == b'/' && i + 1 < len && b[i + 1] == b'*' {
            i += 2;
            let mut depth = 1usize;
            while i < len && depth > 0 {
                if b[i] == b'\n' {
                    line += 1;
                    i += 1;
                } else if b[i] == b'/' && i + 1 < len && b[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if b[i] == b'*' && i + 1 < len && b[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            continue;
        }
        // Raw string literal: r"...", r#"..."#, br#"..."#.
        if let Some((next, newlines)) = skip_raw_string(b, i) {
            line += newlines;
            i = next;
            continue;
        }
        // Regular string literal (or byte string b"...").
        if c == b'"' || (c == b'b' && i + 1 < len && b[i + 1] == b'"') {
            i += if c == b'b' { 2 } else { 1 };
            while i < len {
                if b[i] == b'\\' {
                    i = (i + 2).min(len);
                } else if b[i] == b'"' {
                    i += 1;
                    break;
                } else {
                    if b[i] == b'\n' {
                        line += 1;
                    }
                    i += 1;
                }
            }
            continue;
        }
        // Char literal vs lifetime.
        if c == b'\'' {
            if let Some(next) = skip_char_literal(b, i) {
                i = next;
                continue;
            }
            i += 1;
            continue;
        }
        // Outer attribute `#[...]` (skip inner `#![...]`).
        if c == b'#' && i + 1 < len && b[i + 1] == b'[' {
            let start = i;
            let attr_line = line;
            i += 2;
            let mut depth = 1usize;
            while i < len && depth > 0 {
                if b[i] == b'\n' {
                    line += 1;
                } else if b[i] == b'[' {
                    depth += 1;
                } else if b[i] == b']' {
                    depth -= 1;
                } else if b[i] == b'"' {
                    i += 1;
                    while i < len && b[i] != b'"' {
                        if b[i] == b'\\' {
                            i += 1;
                        }
                        if i < len && b[i] == b'\n' {
                            line += 1;
                        }
                        i += 1;
                    }
                }
                i += 1;
            }
            let text = String::from_utf8_lossy(&b[start..i]).into_owned();
            out.push(Tok {
                kind: TokKind::Attr(text),
                line: attr_line,
            });
            continue;
        }
        if is_ident_start(c) {
            let start = i;
            i += 1;
            while i < len && is_ident_continue(b[i]) {
                i += 1;
            }
            let ident = String::from_utf8_lossy(&b[start..i]).into_owned();
            out.push(Tok {
                kind: TokKind::Ident(ident),
                line,
            });
            continue;
        }
        let kind = match c {
            b';' => TokKind::Semi,
            b'{' => TokKind::LBrace,
            b'}' => TokKind::RBrace,
            b'(' => TokKind::LParen,
            b')' => TokKind::RParen,
            other => TokKind::Punct(other as char),
        };
        out.push(Tok { kind, line });
        i += 1;
    }
    out
}

fn skip_raw_string(b: &[u8], start: usize) -> Option<(usize, usize)> {
    let len = b.len();
    let mut i = start;
    if b[i] == b'b' {
        i += 1;
        if i >= len {
            return None;
        }
    }
    if b[i] != b'r' {
        return None;
    }
    i += 1;
    let mut hashes = 0usize;
    while i < len && b[i] == b'#' {
        hashes += 1;
        i += 1;
    }
    if i >= len || b[i] != b'"' {
        return None;
    }
    i += 1;
    let mut newlines = 0usize;
    while i < len {
        if b[i] == b'\n' {
            newlines += 1;
            i += 1;
        } else if b[i] == b'"' {
            i += 1;
            let mut close = 0usize;
            while close < hashes && i + close < len && b[i + close] == b'#' {
                close += 1;
            }
            if close == hashes {
                return Some((i + close, newlines));
            }
        } else {
            i += 1;
        }
    }
    Some((len, newlines))
}

fn skip_char_literal(b: &[u8], start: usize) -> Option<usize> {
    let len = b.len();
    if start + 2 >= len {
        return None;
    }
    if b[start + 1] == b'\\' {
        let mut i = start + 2;
        while i < len && i <= start + 8 {
            if b[i] == b'\'' {
                return Some(i + 1);
            }
            i += 1;
        }
        return None;
    }
    if b[start + 2] == b'\'' {
        return Some(start + 3);
    }
    None
}

fn is_ident_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_'
}

fn is_ident_continue(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

fn is_platform_cfg(attr: &str) -> bool {
    let compact: String = attr.chars().filter(|c| !c.is_whitespace()).collect();
    if !compact.starts_with("#[cfg(") {
        return false;
    }
    compact.contains("target_os=")
        || compact.contains("(windows)")
        || compact.contains("(unix)")
        || compact.contains("not(windows)")
        || compact.contains("not(unix)")
        || compact.contains(",windows")
        || compact.contains("windows,")
        || compact.contains(",unix")
        || compact.contains("unix,")
}

/// Checks each module scope (the file root and every inline `mod name { ... }`) for unconditional
/// `use` imports whose imported identifier is only referenced inside platform-`cfg` regions.
fn check_platform_only_imports(
    workspace: &Path,
    rel: &Path,
    text: &str,
    findings: &mut Vec<Finding>,
) {
    let toks = lex(text);
    // File root is analyzed as a single module; inline `mod foo { ... }` blocks are analyzed
    // independently because `use` statements in an inner module do not escape outward.
    check_module_slice(workspace, rel, &toks, true, findings);
}

fn check_module_slice(
    workspace: &Path,
    rel: &Path,
    toks: &[Tok],
    is_file_root: bool,
    findings: &mut Vec<Finding>,
) {
    let mut imports: BTreeMap<String, usize> = BTreeMap::new();
    let mut unguarded_uses: HashSet<String> = HashSet::new();
    let mut platform_uses: BTreeMap<String, HashSet<String>> = BTreeMap::new();

    // First pass over top-level items in this module: collect unconditional `use` imports and
    // recurse into inline `mod <name> { ... }`, while recording identifier usage inside vs outside
    // platform-`cfg` items and blocks.
    let mut i = 0;
    let mut pending_attrs: Vec<String> = Vec::new();
    let mut item_is_pub = false;
    let mut depth = 0usize;
    let mut platform_cfg_stack: Vec<(usize, String)> = Vec::new();

    while i < toks.len() {
        let tok = &toks[i];
        match &tok.kind {
            TokKind::Attr(attr) => {
                pending_attrs.push(attr.clone());
                i += 1;
            }
            TokKind::Ident(id) if depth == 0 && id == "pub" => {
                item_is_pub = true;
                i += 1;
                if i < toks.len() && matches!(toks[i].kind, TokKind::LParen) {
                    i = skip_parens(toks, i);
                }
            }
            TokKind::Ident(id) if depth == 0 && id == "use" => {
                let is_gated = pending_attrs.iter().any(|a| a.starts_with("#[cfg("));
                let use_line = tok.line;
                let end = find_semi(toks, i + 1);
                if !is_gated && !item_is_pub {
                    for name in extract_use_names(&toks[i + 1..end]) {
                        imports.entry(name).or_insert(use_line);
                    }
                }
                pending_attrs.clear();
                item_is_pub = false;
                i = (end + 1).min(toks.len());
            }
            TokKind::Ident(id) if depth == 0 && id == "mod" => {
                let mod_platform = pending_attrs.iter().find(|a| is_platform_cfg(a)).cloned();
                let mod_name = toks.get(i + 1).and_then(|t| match &t.kind {
                    TokKind::Ident(n) => Some(n.as_str()),
                    _ => None,
                });
                pending_attrs.clear();
                item_is_pub = false;
                // `mod foo;` vs `mod foo { ... }`.
                if i + 2 < toks.len() && matches!(toks[i + 2].kind, TokKind::LBrace) {
                    let close = find_matching_brace(toks, i + 2);
                    let inner = &toks[i + 3..close];
                    if inner_uses_super_glob(inner) {
                        record_idents(
                            inner,
                            mod_platform.as_deref(),
                            &mut unguarded_uses,
                            &mut platform_uses,
                        );
                    } else if mod_platform.is_none() {
                        record_super_refs(inner, &mut unguarded_uses);
                    }
                    check_module_slice(workspace, rel, inner, false, findings);
                    i = (close + 1).min(toks.len());
                } else {
                    if is_file_root
                        && let Some(child_name) = mod_name
                        && let Some(child_src) = read_child_module(workspace, rel, child_name)
                    {
                        let child_toks = lex(&child_src);
                        if inner_uses_super_glob(&child_toks) {
                            record_idents(
                                &child_toks,
                                mod_platform.as_deref(),
                                &mut unguarded_uses,
                                &mut platform_uses,
                            );
                        } else if mod_platform.is_none() {
                            record_super_refs(&child_toks, &mut unguarded_uses);
                        }
                    }
                    i = (find_semi(toks, i + 1) + 1).min(toks.len());
                }
            }
            TokKind::LBrace => {
                depth += 1;
                if let Some(cfg) = pending_attrs.iter().find(|a| is_platform_cfg(a)).cloned() {
                    platform_cfg_stack.push((depth, cfg));
                }
                pending_attrs.clear();
                item_is_pub = false;
                i += 1;
            }
            TokKind::RBrace => {
                if platform_cfg_stack.last().is_some_and(|(d, _)| *d == depth) {
                    platform_cfg_stack.pop();
                }
                depth = depth.saturating_sub(1);
                pending_attrs.clear();
                item_is_pub = false;
                i += 1;
            }
            TokKind::Semi | TokKind::Punct(',') => {
                pending_attrs.clear();
                item_is_pub = false;
                i += 1;
            }
            TokKind::Ident(id) => {
                let item_platform = pending_attrs.iter().find(|a| is_platform_cfg(a)).cloned();
                if let Some(cfg) = platform_cfg_stack
                    .last()
                    .map(|(_, c)| c)
                    .or(item_platform.as_ref())
                {
                    platform_uses
                        .entry(id.clone())
                        .or_default()
                        .insert(cfg.clone());
                } else {
                    unguarded_uses.insert(id.clone());
                }
                if !matches!(
                    id.as_str(),
                    "fn" | "async"
                        | "unsafe"
                        | "const"
                        | "static"
                        | "struct"
                        | "enum"
                        | "trait"
                        | "impl"
                        | "type"
                        | "extern"
                        | "let"
                        | "pub"
                ) && depth > 0
                    && item_platform.is_none()
                {
                    pending_attrs.clear();
                }
                i += 1;
            }
            _ => {
                i += 1;
            }
        }
    }

    for (name, line) in imports {
        if !unguarded_uses.contains(&name)
            && let Some(cfgs) = platform_uses.get(&name)
            && !covers_all_platforms(cfgs)
            && let Some(cfg) = cfgs.iter().min()
        {
            findings.push(Finding {
                path: rel.to_path_buf(),
                line,
                rule: Rule::PlatformOnlyImport {
                    name,
                    cfg: cfg.clone(),
                },
            });
        }
    }
}

fn record_idents(
    toks: &[Tok],
    mod_platform: Option<&str>,
    unguarded_uses: &mut HashSet<String>,
    platform_uses: &mut BTreeMap<String, HashSet<String>>,
) {
    for t in toks {
        if let TokKind::Ident(name) = &t.kind {
            if let Some(cfg) = mod_platform {
                platform_uses
                    .entry(name.clone())
                    .or_default()
                    .insert(cfg.to_owned());
            } else {
                unguarded_uses.insert(name.clone());
            }
        }
    }
}

fn read_child_module(workspace: &Path, rel: &Path, child: &str) -> Option<String> {
    let abs = workspace.join(rel);
    let parent = abs.parent()?;
    let stem = abs.file_stem()?.to_str()?;
    let base_dir = if stem == "mod" || stem == "lib" || stem == "main" {
        parent.to_path_buf()
    } else {
        parent.join(stem)
    };
    let candidates = [
        base_dir.join(format!("{child}.rs")),
        base_dir.join(child).join("mod.rs"),
    ];
    candidates
        .into_iter()
        .find_map(|p| fs::read_to_string(p).ok())
}

/// True when the set of platform `#[cfg(...)]` attributes contains a complementary pair
/// (`#[cfg(X)]` and `#[cfg(not(X))]`), so the identifier is used on every OS.
fn covers_all_platforms(cfgs: &HashSet<String>) -> bool {
    let normalized: HashSet<String> = cfgs
        .iter()
        .filter_map(|c| {
            let compact: String = c.chars().filter(|ch| !ch.is_whitespace()).collect();
            compact
                .strip_prefix("#[cfg(")
                .and_then(|s| s.strip_suffix(")]"))
                .map(str::to_owned)
        })
        .collect();
    normalized.iter().any(|pred| {
        if let Some(inner) = pred.strip_prefix("not(").and_then(|s| s.strip_suffix(')')) {
            normalized.contains(inner)
        } else {
            normalized.contains(&format!("not({pred})"))
        }
    })
}

fn inner_uses_super_glob(toks: &[Tok]) -> bool {
    for w in toks.windows(5) {
        if matches!(&w[0].kind, TokKind::Ident(u) if u == "use")
            && matches!(&w[1].kind, TokKind::Ident(s) if s == "super")
            && matches!(w[2].kind, TokKind::Punct(':'))
            && matches!(w[3].kind, TokKind::Punct(':'))
            && matches!(w[4].kind, TokKind::Punct('*'))
        {
            return true;
        }
    }
    false
}

fn record_super_refs(toks: &[Tok], out: &mut HashSet<String>) {
    for w in toks.windows(4) {
        if matches!(&w[0].kind, TokKind::Ident(s) if s == "super")
            && matches!(w[1].kind, TokKind::Punct(':'))
            && matches!(w[2].kind, TokKind::Punct(':'))
            && let TokKind::Ident(name) = &w[3].kind
        {
            out.insert(name.clone());
        }
    }
}

fn skip_parens(toks: &[Tok], open: usize) -> usize {
    let mut depth = 0usize;
    let mut i = open;
    while i < toks.len() {
        match toks[i].kind {
            TokKind::LParen => depth += 1,
            TokKind::RParen => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return i + 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    toks.len()
}

fn find_semi(toks: &[Tok], start: usize) -> usize {
    let mut depth = 0usize;
    for (offset, tok) in toks[start..].iter().enumerate() {
        match tok.kind {
            TokKind::LBrace => depth += 1,
            TokKind::RBrace => depth = depth.saturating_sub(1),
            TokKind::Semi if depth == 0 => return start + offset,
            _ => {}
        }
    }
    toks.len()
}

fn find_matching_brace(toks: &[Tok], open: usize) -> usize {
    let mut depth = 0usize;
    for (offset, tok) in toks[open..].iter().enumerate() {
        match tok.kind {
            TokKind::LBrace => depth += 1,
            TokKind::RBrace => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return open + offset;
                }
            }
            _ => {}
        }
    }
    toks.len().saturating_sub(1)
}

/// Extracts explicitly bound identifiers from the body of a `use ...;` statement, ignoring `*`
/// globs, `self`, and anonymous `as _` trait imports (which `check-linux` catches via real rustc).
fn extract_use_names(toks: &[Tok]) -> Vec<String> {
    let mut names = Vec::new();
    let mut i = 0;
    while i < toks.len() {
        match &toks[i].kind {
            TokKind::LBrace => {
                let close = find_matching_brace(toks, i);
                let inner = &toks[i + 1..close];
                names.extend(extract_use_names(inner));
                i = close + 1;
            }
            TokKind::Ident(id) => {
                // Skip path segments followed by `::`.
                if i + 2 < toks.len()
                    && matches!(toks[i + 1].kind, TokKind::Punct(':'))
                    && matches!(toks[i + 2].kind, TokKind::Punct(':'))
                {
                    i += 3;
                    continue;
                }
                // Handle `Foo as Bar` vs `Foo as _`.
                if i + 2 < toks.len()
                    && matches!(&toks[i + 1].kind, TokKind::Ident(kw) if kw == "as")
                {
                    if let TokKind::Ident(alias) = &toks[i + 2].kind
                        && alias != "_"
                    {
                        names.push(alias.clone());
                    }
                    i += 3;
                    continue;
                }
                if id != "self" && id != "super" && id != "crate" {
                    names.push(id.clone());
                }
                i += 1;
            }
            _ => {
                i += 1;
            }
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_integration_wait_is_refused_unless_marked() {
        let rel = Path::new("crates/lobby-server/tests/integration/common/mod.rs");
        let past_mistake = r#"
const WAIT: Duration = Duration::from_secs(5);
async fn next(rx: &mut Rx) {
    tokio::time::timeout(Duration::from_secs(5), rx.recv()).await.unwrap();
}
"#;
        let mut findings = Vec::new();
        check_source(Path::new("."), rel, past_mistake, &mut findings);
        assert_eq!(findings.len(), 2, "{findings:?}");
        assert!(matches!(
            findings[0].rule,
            Rule::ShortIntegrationWait { secs: 5 }
        ));

        let fixed = r#"
pub const WAIT: Duration = Duration::from_secs(15);
async fn negative(rx: &mut Rx) {
    // wait: deliberate negative check for silence
    let _ = tokio::time::timeout(Duration::from_secs(1), rx.recv()).await;
}
"#;
        let mut ok = Vec::new();
        check_source(Path::new("."), rel, fixed, &mut ok);
        assert!(ok.is_empty(), "{ok:?}");
    }

    #[test]
    fn unconditional_import_used_only_under_platform_cfg_is_refused() {
        let rel = Path::new("crates/lobby-desktop/src/ui/example.rs");
        let bad = r#"
#[cfg(test)]
mod tests {
    use crate::ui::test_probe::{Probe, WinOnlyHelper};

    #[test]
    fn renders() {
        let _ = Probe::new();
        #[cfg(target_os = "windows")]
        {
            WinOnlyHelper::check();
        }
    }
}
"#;
        let mut findings = Vec::new();
        check_source(Path::new("."), rel, bad, &mut findings);
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert!(matches!(
            &findings[0].rule,
            Rule::PlatformOnlyImport { name, .. } if name == "WinOnlyHelper"
        ));

        let fixed = r#"
#[cfg(test)]
mod tests {
    use crate::ui::test_probe::Probe;
    #[cfg(target_os = "windows")]
    use crate::ui::test_probe::WinOnlyHelper;

    #[test]
    fn renders() {
        let _ = Probe::new();
        #[cfg(target_os = "windows")]
        {
            WinOnlyHelper::check();
        }
    }
}
"#;
        let mut ok = Vec::new();
        check_source(Path::new("."), rel, fixed, &mut ok);
        assert!(ok.is_empty(), "{ok:?}");
    }
}
