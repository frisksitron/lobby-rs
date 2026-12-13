//! Lightweight zero-dependency syntax tokenizer for fenced code blocks.
//!
//! Maps token kinds directly onto [`HighlightTheme`] syntax colors from `themes/look.json`.

mod formats;
mod tables;

use formats::{tokenize_css, tokenize_json, tokenize_markup, tokenize_toml};
use tables::{is_boolean, is_builtin_type, is_keyword};

use std::ops::Range;

use gpui::{Font, FontStyle, Hsla, TextRun};

use crate::ui::theme::HighlightTheme;

/// Normalized language tag parsed from a fenced code block's info string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    Rust,
    JavaScript,
    Python,
    Go,
    CStyle,
    Shell,
    Json,
    Toml,
    Sql,
    Markup,
    Css,
    Generic,
}

impl Language {
    pub fn from_info(info: Option<&str>) -> Self {
        let Some(raw) = info else {
            return Self::Generic;
        };
        let tag = raw
            .split(|c: char| c.is_whitespace() || c == ',' || c == '{')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        match tag.as_str() {
            "rs" | "rust" => Self::Rust,
            "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "javascript" | "typescript" => {
                Self::JavaScript
            }
            "py" | "python" | "pyi" => Self::Python,
            "go" | "golang" => Self::Go,
            "c" | "h" | "cpp" | "cc" | "cxx" | "hpp" | "c++" | "java" | "cs" | "csharp"
            | "swift" | "kotlin" | "kt" | "zig" => Self::CStyle,
            "sh" | "bash" | "zsh" | "fish" | "shell" | "ps1" | "powershell" => Self::Shell,
            "json" | "jsonc" => Self::Json,
            "toml" => Self::Toml,
            "sql" | "postgres" | "postgresql" | "sqlite" | "mysql" => Self::Sql,
            "html" | "htm" | "xml" | "svg" => Self::Markup,
            "css" | "scss" | "less" => Self::Css,
            _ => Self::Generic,
        }
    }
}

/// Semantic syntax token category mapped onto `look.json`'s `highlight.syntax` slots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    Keyword,
    String,
    Comment,
    DocComment,
    Number,
    Type,
    Function,
    Constant,
    Boolean,
    Property,
    Attribute,
    Tag,
    Punctuation,
    Plain,
}

impl TokenKind {
    /// Theme syntax key looked up in [`HighlightTheme::style_for`].
    pub const fn syntax_key(self) -> Option<&'static str> {
        match self {
            Self::Keyword => Some("keyword"),
            Self::String => Some("string"),
            Self::Comment => Some("comment"),
            Self::DocComment => Some("comment.doc"),
            Self::Number => Some("number"),
            Self::Type => Some("type"),
            Self::Function => Some("function"),
            Self::Constant => Some("constant"),
            Self::Boolean => Some("boolean"),
            Self::Property => Some("property"),
            Self::Attribute => Some("attribute"),
            Self::Tag => Some("tag"),
            Self::Punctuation | Self::Plain => None,
        }
    }
}

/// One byte-range token produced by [`tokenize`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub range: Range<usize>,
    pub kind: TokenKind,
}

/// Tokenizes `code` into contiguous, non-overlapping byte ranges covering `0..code.len()`.
pub fn tokenize(code: &str, lang: Language) -> Vec<Token> {
    if code.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    match lang {
        Language::Json => tokenize_json(code, &mut out),
        Language::Toml => tokenize_toml(code, &mut out),
        Language::Markup => tokenize_markup(code, &mut out),
        Language::Css => tokenize_css(code, &mut out),
        _ => tokenize_code(code, lang, &mut out),
    }
    out
}

/// Converts syntax tokens into merged GPUI [`TextRun`]s styled from `highlight`.
pub fn highlight_to_runs(
    code: &str,
    lang: Option<&str>,
    base_font: Font,
    base_color: Hsla,
    highlight: &HighlightTheme,
) -> Vec<TextRun> {
    if code.is_empty() {
        return Vec::new();
    }
    let language = Language::from_info(lang);
    let tokens = tokenize(code, language);
    let mut runs: Vec<TextRun> = Vec::with_capacity(tokens.len());
    for tok in tokens {
        let len = tok.range.len();
        if len == 0 {
            continue;
        }
        let mut color = base_color;
        let mut font = base_font.clone();
        if let Some(key) = tok.kind.syntax_key()
            && let Some(style) = highlight.style_for(key)
        {
            if let Some(c) = style.color {
                color = c;
            }
            if style.is_italic() {
                font.style = FontStyle::Italic;
            }
            if let Some(weight) = style.weight() {
                font.weight = weight;
            }
        }
        if let Some(last) = runs.last_mut()
            && last.color == color
            && last.font == font
        {
            last.len += len;
        } else {
            runs.push(TextRun {
                len,
                font,
                color,
                background_color: None,
                underline: None,
                strikethrough: None,
            });
        }
    }
    runs
}

pub(super) fn push_token(out: &mut Vec<Token>, range: Range<usize>, kind: TokenKind) {
    if range.is_empty() {
        return;
    }
    if let Some(last) = out.last_mut()
        && last.kind == kind
        && last.range.end == range.start
    {
        last.range.end = range.end;
    } else {
        out.push(Token { range, kind });
    }
}

pub(super) fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b == b'$'
}

pub(super) fn is_ident_cont(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

pub(super) fn next_char_end(s: &str, i: usize) -> usize {
    let ch = s[i..].chars().next().expect("valid index");
    i + ch.len_utf8()
}

pub(super) fn scan_line_end(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && bytes[i] != b'\n' {
        i += 1;
    }
    i
}

pub(super) fn scan_quoted(bytes: &[u8], start: usize, quote: u8, multiline: bool) -> usize {
    let mut i = start + 1;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' && i + 1 < bytes.len() {
            i += 2;
            continue;
        }
        if b == quote {
            return i + 1;
        }
        if !multiline && b == b'\n' {
            return i;
        }
        i += 1;
    }
    bytes.len()
}

pub(super) fn scan_triple_quoted(bytes: &[u8], start: usize, quote: u8) -> usize {
    let mut i = start + 3;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            i += 2;
            continue;
        }
        if i + 2 < bytes.len()
            && bytes[i] == quote
            && bytes[i + 1] == quote
            && bytes[i + 2] == quote
        {
            return i + 3;
        }
        i += 1;
    }
    bytes.len()
}

pub(super) fn scan_block_comment(bytes: &[u8], start: usize) -> usize {
    let mut i = start + 2;
    while i + 1 < bytes.len() {
        if bytes[i] == b'*' && bytes[i + 1] == b'/' {
            return i + 2;
        }
        i += 1;
    }
    bytes.len()
}

pub(super) fn scan_number(bytes: &[u8], start: usize) -> usize {
    let mut i = start;
    if bytes[i] == b'0'
        && i + 1 < bytes.len()
        && matches!(bytes[i + 1], b'x' | b'X' | b'b' | b'B' | b'o' | b'O')
    {
        i += 2;
        while i < bytes.len() && (bytes[i].is_ascii_hexdigit() || bytes[i] == b'_') {
            i += 1;
        }
    } else {
        while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
            i += 1;
        }
        if i + 1 < bytes.len() && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                i += 1;
            }
        }
        if i < bytes.len() && matches!(bytes[i], b'e' | b'E') {
            let mut j = i + 1;
            if j < bytes.len() && matches!(bytes[j], b'+' | b'-') {
                j += 1;
            }
            if j < bytes.len() && bytes[j].is_ascii_digit() {
                i = j;
                while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                    i += 1;
                }
            }
        }
    }
    // Optional numeric suffix (e.g. `u32`, `f64`, `usize`, `n`).
    while i < bytes.len() && bytes[i].is_ascii_alphanumeric() {
        i += 1;
    }
    i
}

fn scan_rust_raw_string(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = start + 1;
    let mut hashes = 0usize;
    while i < bytes.len() && bytes[i] == b'#' {
        hashes += 1;
        i += 1;
    }
    if i >= bytes.len() || bytes[i] != b'"' {
        return None;
    }
    i += 1;
    while i < bytes.len() {
        if bytes[i] == b'"' {
            let mut matched = 0usize;
            while matched < hashes && i + 1 + matched < bytes.len() {
                if bytes[i + 1 + matched] == b'#' {
                    matched += 1;
                } else {
                    break;
                }
            }
            if matched == hashes {
                return Some(i + 1 + hashes);
            }
        }
        i += 1;
    }
    Some(bytes.len())
}

pub(super) fn skip_spaces(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
        i += 1;
    }
    i
}

fn tokenize_code(code: &str, lang: Language, out: &mut Vec<Token>) {
    let bytes = code.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    let hash_comments = matches!(lang, Language::Python | Language::Shell);
    let slash_comments = !matches!(lang, Language::Python | Language::Shell);
    let sql_comments = lang == Language::Sql;

    while i < len {
        let b = bytes[i];

        // Whitespace
        if b.is_ascii_whitespace() {
            let start = i;
            while i < len && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            push_token(out, start..i, TokenKind::Plain);
            continue;
        }

        // Line & doc comments (`//`, `///`, `//!`, `#`, `--`)
        if slash_comments && i + 1 < len && b == b'/' && bytes[i + 1] == b'/' {
            let start = i;
            let is_doc = i + 2 < len && matches!(bytes[i + 2], b'/' | b'!');
            i = scan_line_end(bytes, i + 2);
            push_token(
                out,
                start..i,
                if is_doc {
                    TokenKind::DocComment
                } else {
                    TokenKind::Comment
                },
            );
            continue;
        }
        if slash_comments && i + 1 < len && b == b'/' && bytes[i + 1] == b'*' {
            let start = i;
            i = scan_block_comment(bytes, i);
            push_token(out, start..i, TokenKind::Comment);
            continue;
        }
        if hash_comments && b == b'#' {
            let start = i;
            i = scan_line_end(bytes, i + 1);
            push_token(out, start..i, TokenKind::Comment);
            continue;
        }
        if sql_comments && i + 1 < len && b == b'-' && bytes[i + 1] == b'-' {
            let start = i;
            i = scan_line_end(bytes, i + 2);
            push_token(out, start..i, TokenKind::Comment);
            continue;
        }

        // Attributes & decorators (`#[...]`, `#![...]`, `@decorator`, C `#include`)
        if lang == Language::Rust
            && b == b'#'
            && i + 1 < len
            && (bytes[i + 1] == b'[' || (bytes[i + 1] == b'!' && bytes.get(i + 2) == Some(&b'[')))
        {
            let start = i;
            let mut depth = 0usize;
            while i < len {
                match bytes[i] {
                    b'[' => depth += 1,
                    b']' => {
                        depth = depth.saturating_sub(1);
                        if depth == 0 {
                            i += 1;
                            break;
                        }
                    }
                    b'\n' if depth == 0 => break,
                    _ => {}
                }
                i += 1;
            }
            push_token(out, start..i, TokenKind::Attribute);
            continue;
        }
        if lang == Language::Python && b == b'@' {
            let start = i;
            i += 1;
            while i < len && (is_ident_cont(bytes[i]) || bytes[i] == b'.') {
                i += 1;
            }
            push_token(out, start..i, TokenKind::Attribute);
            continue;
        }
        if lang == Language::CStyle && b == b'#' {
            let start = i;
            i += 1;
            while i < len && bytes[i].is_ascii_alphabetic() {
                i += 1;
            }
            push_token(out, start..i, TokenKind::Attribute);
            continue;
        }

        // Rust raw strings `r#"..."#`
        if lang == Language::Rust
            && b == b'r'
            && let Some(end) = scan_rust_raw_string(bytes, i)
        {
            push_token(out, i..end, TokenKind::String);
            i = end;
            continue;
        }

        // Python triple-quoted strings
        if lang == Language::Python
            && matches!(b, b'"' | b'\'')
            && i + 2 < len
            && bytes[i + 1] == b
            && bytes[i + 2] == b
        {
            let start = i;
            i = scan_triple_quoted(bytes, i, b);
            push_token(out, start..i, TokenKind::String);
            continue;
        }

        // Strings & char literals
        if b == b'"' {
            let start = i;
            i = scan_quoted(bytes, i, b'"', false);
            push_token(out, start..i, TokenKind::String);
            continue;
        }
        if b == b'`' && matches!(lang, Language::JavaScript | Language::Go | Language::Shell) {
            let start = i;
            i = scan_quoted(bytes, i, b'`', true);
            push_token(out, start..i, TokenKind::String);
            continue;
        }
        if b == b'\'' {
            if lang == Language::Rust {
                // Distinguish Rust lifetimes (`'a`, `'static`) from char literals (`'x'`, `'\n'`).
                if i + 1 < len && bytes[i + 1] == b'\\' {
                    let start = i;
                    i = scan_quoted(bytes, i, b'\'', false);
                    push_token(out, start..i, TokenKind::String);
                    continue;
                }
                if i + 2 < len && bytes[i + 2] == b'\'' {
                    push_token(out, i..i + 3, TokenKind::String);
                    i += 3;
                    continue;
                }
                if i + 1 < len && is_ident_start(bytes[i + 1]) {
                    let start = i;
                    i += 1;
                    while i < len && is_ident_cont(bytes[i]) {
                        i += 1;
                    }
                    push_token(out, start..i, TokenKind::Type);
                    continue;
                }
            } else {
                let start = i;
                i = scan_quoted(bytes, i, b'\'', false);
                push_token(out, start..i, TokenKind::String);
                continue;
            }
        }

        // Shell variables `$FOO`, `${FOO}`
        if lang == Language::Shell && b == b'$' {
            let start = i;
            i += 1;
            if i < len && bytes[i] == b'{' {
                while i < len && bytes[i] != b'}' && bytes[i] != b'\n' {
                    i += 1;
                }
                if i < len && bytes[i] == b'}' {
                    i += 1;
                }
            } else {
                while i < len && is_ident_cont(bytes[i]) {
                    i += 1;
                }
            }
            push_token(out, start..i, TokenKind::Property);
            continue;
        }

        // Numbers
        if b.is_ascii_digit() {
            let start = i;
            i = scan_number(bytes, i);
            push_token(out, start..i, TokenKind::Number);
            continue;
        }

        // Identifiers, keywords, booleans, types, functions, constants
        if is_ident_start(b) {
            let start = i;
            i += 1;
            while i < len && is_ident_cont(bytes[i]) {
                i += 1;
            }
            let word = &code[start..i];
            let kind = classify_identifier(word, lang, bytes, i);
            push_token(out, start..i, kind);
            continue;
        }

        // Punctuation or non-ASCII characters
        let next = next_char_end(code, i);
        let kind = if b.is_ascii_punctuation() {
            TokenKind::Punctuation
        } else {
            TokenKind::Plain
        };
        push_token(out, i..next, kind);
        i = next;
    }
}

fn classify_identifier(word: &str, lang: Language, bytes: &[u8], end: usize) -> TokenKind {
    if is_boolean(word, lang) {
        return TokenKind::Boolean;
    }
    if is_keyword(word, lang) {
        return TokenKind::Keyword;
    }
    if is_builtin_type(word, lang) {
        return TokenKind::Type;
    }
    // Macro invocation in Rust (`println!`, `vec!`).
    if lang == Language::Rust && bytes.get(end) == Some(&b'!') {
        return TokenKind::Function;
    }
    let after_space = skip_spaces(bytes, end);
    if bytes.get(after_space) == Some(&b'(') {
        return TokenKind::Function;
    }
    if word.len() >= 2
        && word
            .bytes()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
        && word.bytes().any(|c| c.is_ascii_uppercase())
    {
        return TokenKind::Constant;
    }
    if word.as_bytes()[0].is_ascii_uppercase() && word.bytes().any(|c| c.is_ascii_lowercase()) {
        return TokenKind::Type;
    }
    TokenKind::Plain
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme::Theme;

    fn assert_full_coverage(code: &str, tokens: &[Token]) {
        let mut cursor = 0;
        for tok in tokens {
            assert_eq!(tok.range.start, cursor, "gap or overlap in tokens");
            assert!(tok.range.end > tok.range.start);
            assert!(code.is_char_boundary(tok.range.start));
            assert!(code.is_char_boundary(tok.range.end));
            cursor = tok.range.end;
        }
        assert_eq!(cursor, code.len());
    }

    fn has(code: &str, tokens: &[Token], needle: &str, expected: TokenKind) -> bool {
        tokens
            .iter()
            .any(|t| &code[t.range.clone()] == needle && t.kind == expected)
    }

    #[test]
    fn highlights_rust_keywords_types_functions_strings_and_comments() {
        let code = "/// Doc\n#[derive(Debug)]\npub fn run(n: usize) -> String {\n    let ok = true;\n    format!(\"{n}\")\n}\n";
        let tokens = tokenize(code, Language::Rust);
        assert_full_coverage(code, &tokens);
        assert!(has(code, &tokens, "/// Doc", TokenKind::DocComment));
        assert!(has(code, &tokens, "#[derive(Debug)]", TokenKind::Attribute));
        assert!(has(code, &tokens, "pub", TokenKind::Keyword));
        assert!(has(code, &tokens, "fn", TokenKind::Keyword));
        assert!(has(code, &tokens, "run", TokenKind::Function));
        assert!(has(code, &tokens, "usize", TokenKind::Type));
        assert!(has(code, &tokens, "String", TokenKind::Type));
        assert!(has(code, &tokens, "true", TokenKind::Boolean));
        assert!(has(code, &tokens, "format", TokenKind::Function));
        assert!(has(code, &tokens, "\"{n}\"", TokenKind::String));
    }

    #[test]
    fn highlights_javascript_and_typescript() {
        let code = "export const greet = (name: string): number => {\n  // hi\n  return 42;\n};\n";
        let tokens = tokenize(code, Language::from_info(Some("ts")));
        assert_full_coverage(code, &tokens);
        assert!(has(code, &tokens, "export", TokenKind::Keyword));
        assert!(has(code, &tokens, "const", TokenKind::Keyword));
        assert!(has(code, &tokens, "string", TokenKind::Type));
        assert!(has(code, &tokens, "number", TokenKind::Type));
        assert!(has(code, &tokens, "// hi", TokenKind::Comment));
        assert!(has(code, &tokens, "42", TokenKind::Number));
    }

    #[test]
    fn highlights_python_decorators_comments_and_booleans() {
        let code = "@cache\ndef fib(n):\n    # base\n    if n <= 1:\n        return True\n";
        let tokens = tokenize(code, Language::from_info(Some("python")));
        assert_full_coverage(code, &tokens);
        assert!(has(code, &tokens, "@cache", TokenKind::Attribute));
        assert!(has(code, &tokens, "def", TokenKind::Keyword));
        assert!(has(code, &tokens, "fib", TokenKind::Function));
        assert!(has(code, &tokens, "# base", TokenKind::Comment));
        assert!(has(code, &tokens, "True", TokenKind::Boolean));
    }

    #[test]
    fn highlights_json_properties_strings_numbers_and_booleans() {
        let code = "{\"name\": \"Lobby\", \"count\": 3, \"active\": false}";
        let tokens = tokenize(code, Language::from_info(Some("json")));
        assert_full_coverage(code, &tokens);
        assert!(has(code, &tokens, "\"name\"", TokenKind::Property));
        assert!(has(code, &tokens, "\"Lobby\"", TokenKind::String));
        assert!(has(code, &tokens, "3", TokenKind::Number));
        assert!(has(code, &tokens, "false", TokenKind::Boolean));
    }

    #[test]
    fn highlights_bash_keywords_vars_and_comments() {
        let code = "# deploy\nexport PORT=8080\nif [ \"$PORT\" ]; then echo $PORT; fi\n";
        let tokens = tokenize(code, Language::from_info(Some("bash")));
        assert_full_coverage(code, &tokens);
        assert!(has(code, &tokens, "# deploy", TokenKind::Comment));
        assert!(has(code, &tokens, "export", TokenKind::Keyword));
        assert!(has(code, &tokens, "8080", TokenKind::Number));
        assert!(has(code, &tokens, "$PORT", TokenKind::Property));
    }

    #[test]
    fn unknown_language_falls_back_gracefully_and_maps_to_look_json_colors() {
        let code = "// comment\nfn test() { \"café\" + 99 }";
        let tokens = tokenize(code, Language::from_info(Some("unknown-lang")));
        assert_full_coverage(code, &tokens);
        assert!(has(code, &tokens, "// comment", TokenKind::Comment));
        assert!(has(code, &tokens, "fn", TokenKind::Keyword));
        assert!(has(code, &tokens, "\"café\"", TokenKind::String));
        assert!(has(code, &tokens, "99", TokenKind::Number));

        let theme = Theme::default();
        let runs = highlight_to_runs(
            code,
            Some("rust"),
            gpui::font("monospace"),
            theme.foreground,
            &theme.highlight_theme,
        );
        let total_len: usize = runs.iter().map(|r| r.len).sum();
        assert_eq!(total_len, code.len());
        let kw_color = theme
            .highlight_theme
            .style_for("keyword")
            .and_then(|s| s.color)
            .expect("look.json has keyword color");
        assert!(runs.iter().any(|r| r.color == kw_color));
    }
}
