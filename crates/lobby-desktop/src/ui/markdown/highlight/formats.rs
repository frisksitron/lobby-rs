//! Format-specific tokenizers for JSON, TOML, HTML/XML markup, and CSS code blocks.

use super::{
    Token, TokenKind, next_char_end, push_token, scan_block_comment, scan_line_end, scan_number,
    scan_quoted, skip_spaces,
};

pub(super) fn tokenize_json(code: &str, out: &mut Vec<Token>) {
    let bytes = code.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            let start = i;
            while i < len && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            push_token(out, start..i, TokenKind::Plain);
            continue;
        }
        if i + 1 < len && b == b'/' && bytes[i + 1] == b'/' {
            let start = i;
            i = scan_line_end(bytes, i + 2);
            push_token(out, start..i, TokenKind::Comment);
            continue;
        }
        if b == b'"' {
            let start = i;
            i = scan_quoted(bytes, i, b'"', false);
            let after = skip_spaces(bytes, i);
            let kind = if bytes.get(after) == Some(&b':') {
                TokenKind::Property
            } else {
                TokenKind::String
            };
            push_token(out, start..i, kind);
            continue;
        }
        if b == b'-' && i + 1 < len && bytes[i + 1].is_ascii_digit() {
            let start = i;
            i = scan_number(bytes, i + 1);
            push_token(out, start..i, TokenKind::Number);
            continue;
        }
        if b.is_ascii_digit() {
            let start = i;
            i = scan_number(bytes, i);
            push_token(out, start..i, TokenKind::Number);
            continue;
        }
        if b.is_ascii_alphabetic() {
            let start = i;
            while i < len && bytes[i].is_ascii_alphabetic() {
                i += 1;
            }
            let word = &code[start..i];
            let kind = if matches!(word, "true" | "false" | "null") {
                TokenKind::Boolean
            } else {
                TokenKind::Plain
            };
            push_token(out, start..i, kind);
            continue;
        }
        let next = next_char_end(code, i);
        push_token(out, i..next, TokenKind::Punctuation);
        i = next;
    }
}

pub(super) fn tokenize_toml(code: &str, out: &mut Vec<Token>) {
    let bytes = code.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut line_start = true;

    while i < len {
        let b = bytes[i];
        if b == b'\n' {
            push_token(out, i..i + 1, TokenKind::Plain);
            i += 1;
            line_start = true;
            continue;
        }
        if b.is_ascii_whitespace() {
            let start = i;
            while i < len && bytes[i].is_ascii_whitespace() && bytes[i] != b'\n' {
                i += 1;
            }
            push_token(out, start..i, TokenKind::Plain);
            continue;
        }
        if b == b'#' {
            let start = i;
            i = scan_line_end(bytes, i + 1);
            push_token(out, start..i, TokenKind::Comment);
            line_start = false;
            continue;
        }
        if line_start && b == b'[' {
            let start = i;
            i = scan_line_end(bytes, i);
            push_token(out, start..i, TokenKind::Attribute);
            line_start = false;
            continue;
        }
        if b == b'"' || b == b'\'' {
            let start = i;
            i = scan_quoted(bytes, i, b, false);
            let after = skip_spaces(bytes, i);
            let kind = if line_start && bytes.get(after) == Some(&b'=') {
                TokenKind::Property
            } else {
                TokenKind::String
            };
            push_token(out, start..i, kind);
            line_start = false;
            continue;
        }
        if line_start && (b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
            let start = i;
            while i < len
                && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'_' | b'-' | b'.'))
            {
                i += 1;
            }
            let after = skip_spaces(bytes, i);
            let kind = if bytes.get(after) == Some(&b'=') {
                TokenKind::Property
            } else {
                TokenKind::Plain
            };
            push_token(out, start..i, kind);
            line_start = false;
            continue;
        }
        line_start = false;
        if b.is_ascii_digit() {
            let start = i;
            i = scan_number(bytes, i);
            push_token(out, start..i, TokenKind::Number);
            continue;
        }
        if b.is_ascii_alphabetic() {
            let start = i;
            while i < len && bytes[i].is_ascii_alphabetic() {
                i += 1;
            }
            let kind = if matches!(&code[start..i], "true" | "false") {
                TokenKind::Boolean
            } else {
                TokenKind::Plain
            };
            push_token(out, start..i, kind);
            continue;
        }
        let next = next_char_end(code, i);
        push_token(out, i..next, TokenKind::Punctuation);
        i = next;
    }
}

pub(super) fn tokenize_markup(code: &str, out: &mut Vec<Token>) {
    let bytes = code.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        if bytes[i..].starts_with(b"<!--") {
            let start = i;
            i += 4;
            while i + 2 < len && !bytes[i..].starts_with(b"-->") {
                i += 1;
            }
            i = (i + 3).min(len);
            push_token(out, start..i, TokenKind::Comment);
            continue;
        }
        if bytes[i] == b'<' {
            let open_start = i;
            i += 1;
            if i < len && matches!(bytes[i], b'/' | b'!' | b'?') {
                i += 1;
            }
            push_token(out, open_start..i, TokenKind::Punctuation);
            let name_start = i;
            while i < len
                && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'-' | b'_' | b':'))
            {
                i += 1;
            }
            push_token(out, name_start..i, TokenKind::Tag);
            // Attributes inside tag until `>`
            while i < len && bytes[i] != b'>' {
                let b = bytes[i];
                if b.is_ascii_whitespace() {
                    let s = i;
                    while i < len && bytes[i].is_ascii_whitespace() {
                        i += 1;
                    }
                    push_token(out, s..i, TokenKind::Plain);
                } else if b == b'"' || b == b'\'' {
                    let s = i;
                    i = scan_quoted(bytes, i, b, false);
                    push_token(out, s..i, TokenKind::String);
                } else if b.is_ascii_alphabetic() || b == b'_' {
                    let s = i;
                    while i < len
                        && (bytes[i].is_ascii_alphanumeric()
                            || matches!(bytes[i], b'-' | b'_' | b':'))
                    {
                        i += 1;
                    }
                    push_token(out, s..i, TokenKind::Attribute);
                } else {
                    let next = next_char_end(code, i);
                    push_token(out, i..next, TokenKind::Punctuation);
                    i = next;
                }
            }
            if i < len && bytes[i] == b'>' {
                push_token(out, i..i + 1, TokenKind::Punctuation);
                i += 1;
            }
            continue;
        }
        let start = i;
        while i < len && bytes[i] != b'<' {
            i = next_char_end(code, i);
        }
        push_token(out, start..i, TokenKind::Plain);
    }
}

pub(super) fn tokenize_css(code: &str, out: &mut Vec<Token>) {
    let bytes = code.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            let s = i;
            while i < len && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            push_token(out, s..i, TokenKind::Plain);
            continue;
        }
        if i + 1 < len && b == b'/' && bytes[i + 1] == b'*' {
            let s = i;
            i = scan_block_comment(bytes, i);
            push_token(out, s..i, TokenKind::Comment);
            continue;
        }
        if b == b'"' || b == b'\'' {
            let s = i;
            i = scan_quoted(bytes, i, b, false);
            push_token(out, s..i, TokenKind::String);
            continue;
        }
        if b == b'#' {
            let s = i;
            i += 1;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-') {
                i += 1;
            }
            push_token(out, s..i, TokenKind::Constant);
            continue;
        }
        if b == b'@' {
            let s = i;
            i += 1;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-') {
                i += 1;
            }
            push_token(out, s..i, TokenKind::Keyword);
            continue;
        }
        if b.is_ascii_digit() {
            let s = i;
            i = scan_number(bytes, i);
            if i < len && bytes[i] == b'%' {
                i += 1;
            }
            push_token(out, s..i, TokenKind::Number);
            continue;
        }
        if b.is_ascii_alphabetic() || b == b'-' || b == b'_' {
            let s = i;
            while i < len && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'-' | b'_')) {
                i += 1;
            }
            let after = skip_spaces(bytes, i);
            let kind = if bytes.get(after) == Some(&b':') {
                TokenKind::Property
            } else if bytes.get(after) == Some(&b'(') {
                TokenKind::Function
            } else {
                TokenKind::Tag
            };
            push_token(out, s..i, kind);
            continue;
        }
        let next = next_char_end(code, i);
        push_token(out, i..next, TokenKind::Punctuation);
        i = next;
    }
}
