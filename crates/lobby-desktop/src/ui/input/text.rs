//! Pure UTF-8 / UTF-16 offset conversion, grapheme and word boundary navigation, line arithmetic,
//! paste normalization, and password masking helpers.

use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation as _;

/// Bullet character rendered for each grapheme in masked (password) inputs.
pub const MASK_CHAR: char = '•';

/// Converts a UTF-8 byte offset in `text` to a UTF-16 code unit offset.
/// Clamps to `text.len()` and rounds down to a valid UTF-8 char boundary if needed.
pub fn utf8_to_utf16(text: &str, byte_offset: usize) -> usize {
    let clamped = floor_char_boundary(text, byte_offset.min(text.len()));
    text[..clamped].encode_utf16().count()
}

/// Converts a UTF-16 code unit offset in `text` to a valid UTF-8 byte offset.
/// Clamps out-of-range offsets to `text.len()`. If an offset falls in the middle of a surrogate
/// pair, it resolves to the start of that Unicode scalar value.
pub fn utf16_to_utf8(text: &str, utf16_offset: usize) -> usize {
    let mut utf16_seen = 0usize;
    for (byte_idx, ch) in text.char_indices() {
        if utf16_seen >= utf16_offset {
            return byte_idx;
        }
        let units = ch.len_utf16();
        if utf16_seen + units > utf16_offset {
            return byte_idx;
        }
        utf16_seen += units;
    }
    text.len()
}

/// Total length of `text` in UTF-16 code units.
pub fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// Converts a UTF-8 byte range to a UTF-16 code unit range.
pub fn utf8_range_to_utf16(text: &str, range: Range<usize>) -> Range<usize> {
    let start = utf8_to_utf16(text, range.start);
    let end = utf8_to_utf16(text, range.end);
    start.min(end)..start.max(end)
}

/// Converts a UTF-16 code unit range to a valid UTF-8 byte range.
pub fn utf16_range_to_utf8(text: &str, range: Range<usize>) -> Range<usize> {
    let start = utf16_to_utf8(text, range.start);
    let end = utf16_to_utf8(text, range.end);
    start.min(end)..start.max(end)
}

/// Rounds `index` down to the nearest UTF-8 character boundary at or before `index`.
pub fn floor_char_boundary(text: &str, index: usize) -> usize {
    let mut i = index.min(text.len());
    while i > 0 && !text.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// Returns the byte offset of the previous extended grapheme cluster before `offset`.
pub fn prev_grapheme(text: &str, offset: usize) -> usize {
    let offset = floor_char_boundary(text, offset);
    if offset == 0 {
        return 0;
    }
    text[..offset]
        .grapheme_indices(true)
        .next_back()
        .map_or(0, |(idx, _)| idx)
}

/// Returns the byte offset of the next extended grapheme cluster after `offset`.
pub fn next_grapheme(text: &str, offset: usize) -> usize {
    let offset = floor_char_boundary(text, offset);
    if offset >= text.len() {
        return text.len();
    }
    text[offset..]
        .grapheme_indices(true)
        .nth(1)
        .map_or(text.len(), |(rel, _)| offset + rel)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CharClass {
    Whitespace,
    Word,
    Punctuation,
}

fn classify_grapheme(g: &str) -> CharClass {
    let Some(first) = g.chars().next() else {
        return CharClass::Whitespace;
    };
    if first == '\n' || first == '\r' || first.is_whitespace() {
        CharClass::Whitespace
    } else if first.is_alphanumeric() || first == '_' {
        CharClass::Word
    } else {
        CharClass::Punctuation
    }
}

/// Moves backward by one word boundary (Ctrl+Left / Alt+Left).
/// Stops at newline boundaries, skips trailing spaces on the current line, then jumps over a
/// contiguous word or punctuation run.
pub fn prev_word(text: &str, offset: usize) -> usize {
    let offset = floor_char_boundary(text, offset);
    if offset == 0 {
        return 0;
    }
    let graphemes: Vec<(usize, &str)> = text[..offset].grapheme_indices(true).collect();
    let mut i = graphemes.len();
    if i == 0 {
        return 0;
    }
    // Cross a single newline directly if sitting right after one.
    if graphemes[i - 1].1 == "\n" || graphemes[i - 1].1 == "\r\n" {
        return graphemes[i - 1].0;
    }
    // Skip horizontal whitespace before the word.
    while i > 0
        && graphemes[i - 1].1 != "\n"
        && graphemes[i - 1].1 != "\r\n"
        && classify_grapheme(graphemes[i - 1].1) == CharClass::Whitespace
    {
        i -= 1;
    }
    if i == 0 {
        return 0;
    }
    if graphemes[i - 1].1 == "\n" || graphemes[i - 1].1 == "\r\n" {
        return graphemes[i].0;
    }
    let target = classify_grapheme(graphemes[i - 1].1);
    while i > 0 && classify_grapheme(graphemes[i - 1].1) == target {
        i -= 1;
    }
    graphemes[i].0
}

/// Moves forward by one word boundary (Ctrl+Right / Alt+Right).
pub fn next_word(text: &str, offset: usize) -> usize {
    let offset = floor_char_boundary(text, offset);
    if offset >= text.len() {
        return text.len();
    }
    let graphemes: Vec<(usize, &str)> = text[offset..]
        .grapheme_indices(true)
        .map(|(rel, g)| (offset + rel, g))
        .collect();
    let len = graphemes.len();
    if len == 0 {
        return text.len();
    }
    let mut i = 0;
    if graphemes[0].1 == "\n" || graphemes[0].1 == "\r\n" {
        return graphemes.get(1).map_or(text.len(), |(idx, _)| *idx);
    }
    let first_class = classify_grapheme(graphemes[0].1);
    if first_class == CharClass::Whitespace {
        while i < len
            && graphemes[i].1 != "\n"
            && graphemes[i].1 != "\r\n"
            && classify_grapheme(graphemes[i].1) == CharClass::Whitespace
        {
            i += 1;
        }
        if i < len && graphemes[i].1 != "\n" && graphemes[i].1 != "\r\n" {
            let target = classify_grapheme(graphemes[i].1);
            while i < len && classify_grapheme(graphemes[i].1) == target {
                i += 1;
            }
        }
    } else {
        while i < len && classify_grapheme(graphemes[i].1) == first_class {
            i += 1;
        }
    }
    graphemes.get(i).map_or(text.len(), |(idx, _)| *idx)
}

/// Selects the word, punctuation run, or whitespace run containing `offset` (double-click).
pub fn word_range_at(text: &str, offset: usize) -> Range<usize> {
    if text.is_empty() {
        return 0..0;
    }
    let offset = floor_char_boundary(text, offset);
    let graphemes: Vec<(usize, &str)> = text.grapheme_indices(true).collect();
    if graphemes.is_empty() {
        return 0..0;
    }
    let idx = match graphemes.binary_search_by_key(&offset, |(pos, _)| *pos) {
        Ok(i) => {
            if i == graphemes.len()
                || (i > 0
                    && classify_grapheme(graphemes[i].1) != CharClass::Word
                    && classify_grapheme(graphemes[i - 1].1) == CharClass::Word)
            {
                i - 1
            } else {
                i
            }
        }
        Err(i) => i.saturating_sub(1),
    };
    let (pos, g) = graphemes[idx];
    if g == "\n" || g == "\r\n" {
        return pos..pos;
    }
    let class = classify_grapheme(g);
    let mut start_i = idx;
    while start_i > 0
        && graphemes[start_i - 1].1 != "\n"
        && graphemes[start_i - 1].1 != "\r\n"
        && classify_grapheme(graphemes[start_i - 1].1) == class
    {
        start_i -= 1;
    }
    let mut end_i = idx + 1;
    while end_i < graphemes.len()
        && graphemes[end_i].1 != "\n"
        && graphemes[end_i].1 != "\r\n"
        && classify_grapheme(graphemes[end_i].1) == class
    {
        end_i += 1;
    }
    let start = graphemes[start_i].0;
    let end = graphemes.get(end_i).map_or(text.len(), |(p, _)| *p);
    start..end
}

/// Start byte offset of the logical line containing `offset`.
pub fn line_start(text: &str, offset: usize) -> usize {
    let offset = floor_char_boundary(text, offset);
    text[..offset].rfind('\n').map_or(0, |nl| nl + 1)
}

/// End byte offset (before `'\n'`) of the logical line containing `offset`.
pub fn line_end(text: &str, offset: usize) -> usize {
    let offset = floor_char_boundary(text, offset);
    text[offset..]
        .find('\n')
        .map_or(text.len(), |nl| offset + nl)
}

/// Range of the logical line containing `offset`, including a trailing `'\n'` if present
/// (used for triple-click paragraph selection).
pub fn line_range_at(text: &str, offset: usize) -> Range<usize> {
    let start = line_start(text, offset);
    let mut end = line_end(text, offset);
    if text.as_bytes().get(end) == Some(&b'\n') {
        end += 1;
    }
    start..end
}

/// Returns `(line_index, grapheme_column)` of `offset` in `text`.
pub fn line_col_of(text: &str, offset: usize) -> (usize, usize) {
    let offset = floor_char_boundary(text, offset);
    let prefix = &text[..offset];
    let line = prefix.bytes().filter(|&b| b == b'\n').count();
    let start = line_start(text, offset);
    let col = text[start..offset].graphemes(true).count();
    (line, col)
}

/// Returns the byte offset for `(target_line, target_grapheme_col)`, clamped to valid lines and
/// line length.
pub fn offset_at_line_col(text: &str, target_line: usize, target_col: usize) -> usize {
    let mut line_start_byte = 0usize;
    let mut current_line = 0usize;
    for (idx, b) in text.bytes().enumerate() {
        if current_line == target_line {
            break;
        }
        if b == b'\n' {
            current_line += 1;
            line_start_byte = idx + 1;
        }
    }
    if current_line < target_line {
        return text.len();
    }
    let end = line_end(text, line_start_byte);
    let slice = &text[line_start_byte..end];
    slice
        .grapheme_indices(true)
        .nth(target_col)
        .map_or(end, |(rel, _)| line_start_byte + rel)
}

/// Normalizes pasted text: converts `\r\n` and `\r` to `\n` in multi-line mode, or strips all
/// line breaks in single-line mode.
pub fn normalize_paste(text: &str, multi_line: bool) -> String {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    if multi_line {
        normalized
    } else {
        normalized.replace('\n', "")
    }
}

/// Builds a masked bullet string for `text` alongside a table mapping each grapheme's start byte
/// in `text` (`map[k]`) to its bullet index `k` (each bullet is `MASK_CHAR.len_utf8()` bytes).
pub fn build_masked(text: &str) -> (String, Vec<usize>) {
    let mut orig_offsets = Vec::new();
    let mut out = String::new();
    for (byte_idx, _) in text.grapheme_indices(true) {
        orig_offsets.push(byte_idx);
        out.push(MASK_CHAR);
    }
    orig_offsets.push(text.len());
    (out, orig_offsets)
}

/// Maps a local byte offset inside an unmasked slice to the corresponding byte offset in its
/// masked bullet string.
pub fn orig_to_masked_offset(orig_offsets: &[usize], orig_local: usize) -> usize {
    let bullet_len = MASK_CHAR.len_utf8();
    let idx = match orig_offsets.binary_search(&orig_local) {
        Ok(i) => i,
        Err(i) => i.min(orig_offsets.len().saturating_sub(1)),
    };
    idx * bullet_len
}

/// Maps a byte offset inside a masked bullet string back to the corresponding byte offset in the
/// original unmasked slice.
pub fn masked_to_orig_offset(orig_offsets: &[usize], masked_local: usize) -> usize {
    let bullet_len = MASK_CHAR.len_utf8();
    let idx = (masked_local / bullet_len).min(orig_offsets.len().saturating_sub(1));
    orig_offsets[idx]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_utf16_roundtrip_ascii_cjk_emoji_combining() {
        // ASCII + combining acute + CJK + 4-byte emoji + ZWJ family emoji.
        let s = "a\u{0301}中😀👨\u{200d}👩\u{200d}👧z";
        let mut expected_utf16 = 0usize;
        for (byte_idx, ch) in s.char_indices() {
            assert_eq!(utf8_to_utf16(s, byte_idx), expected_utf16);
            assert_eq!(utf16_to_utf8(s, expected_utf16), byte_idx);
            if ch.len_utf16() == 2 {
                // Mid-surrogate resolves cleanly to the scalar start.
                assert_eq!(utf16_to_utf8(s, expected_utf16 + 1), byte_idx);
            }
            expected_utf16 += ch.len_utf16();
        }
        assert_eq!(utf16_len(s), expected_utf16);
        assert_eq!(utf8_to_utf16(s, s.len()), expected_utf16);
        assert_eq!(utf16_to_utf8(s, expected_utf16), s.len());
        // Out-of-bounds clamps safely.
        assert_eq!(utf8_to_utf16(s, s.len() + 99), expected_utf16);
        assert_eq!(utf16_to_utf8(s, expected_utf16 + 99), s.len());
    }

    #[test]
    fn grapheme_navigation_handles_combining_and_zwj() {
        let s = "e\u{0301}👨‍👩‍👧x";
        let g1 = next_grapheme(s, 0);
        assert_eq!(&s[..g1], "e\u{0301}");
        let g2 = next_grapheme(s, g1);
        assert_eq!(&s[g1..g2], "👨‍👩‍👧");
        let g3 = next_grapheme(s, g2);
        assert_eq!(&s[g2..g3], "x");
        assert_eq!(g3, s.len());

        assert_eq!(prev_grapheme(s, g3), g2);
        assert_eq!(prev_grapheme(s, g2), g1);
        assert_eq!(prev_grapheme(s, g1), 0);
        assert_eq!(prev_grapheme(s, 0), 0);
    }

    #[test]
    fn word_navigation_and_selection() {
        let s = "hello,   world_2!";
        assert_eq!(next_word(s, 0), 5); // "hello"
        assert_eq!(next_word(s, 5), 6); // ","
        assert_eq!(next_word(s, 6), 16); // "   world_2"
        assert_eq!(next_word(s, 16), 17); // "!"

        assert_eq!(prev_word(s, 17), 16);
        assert_eq!(prev_word(s, 16), 9);
        assert_eq!(prev_word(s, 9), 5);
        assert_eq!(prev_word(s, 5), 0);

        assert_eq!(word_range_at(s, 2), 0..5);
        assert_eq!(word_range_at(s, 11), 9..16);
    }

    #[test]
    fn line_and_column_arithmetic() {
        let s = "abc\n日本語\nxy";
        assert_eq!(line_col_of(s, 0), (0, 0));
        assert_eq!(line_col_of(s, 2), (0, 2));
        assert_eq!(line_col_of(s, 4), (1, 0));
        assert_eq!(line_col_of(s, 4 + "日".len()), (1, 1));
        assert_eq!(offset_at_line_col(s, 1, 2), 4 + "日本".len());
        assert_eq!(offset_at_line_col(s, 2, 10), s.len());
        assert_eq!(line_range_at(s, 5), 4..(4 + "日本語\n".len()));
    }

    #[test]
    fn paste_normalization() {
        assert_eq!(normalize_paste("a\r\nb\rc\n", true), "a\nb\nc\n");
        assert_eq!(normalize_paste("a\r\nb\rc\n", false), "abc");
    }

    #[test]
    fn masked_offset_mapping_roundtrips() {
        let raw = "a😀中";
        let (masked, map) = build_masked(raw);
        assert_eq!(masked, "•••");
        for (i, (orig, _)) in raw.grapheme_indices(true).enumerate() {
            let m = orig_to_masked_offset(&map, orig);
            assert_eq!(m, i * MASK_CHAR.len_utf8());
            assert_eq!(masked_to_orig_offset(&map, m), orig);
        }
        assert_eq!(masked_to_orig_offset(&map, masked.len()), raw.len());
    }
}
