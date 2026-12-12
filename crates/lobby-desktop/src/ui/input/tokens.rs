//! Atomic inline tokens (`@mentions`, `:emote:` chips) embedded inside text input content.
//!
//! A token occupies a non-empty, non-overlapping UTF-8 byte span of the underlying text string.
//! Cursor movement jumps over token interiors, Backspace/Delete remove an adjacent token in one
//! keystroke, and selection expands to cover any partially-overlapping token.

use std::ops::Range;

use gpui::{Pixels, SharedString};
use thiserror::Error;

/// An atomic inline token rendered as a custom chip inside a text field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineToken {
    id: SharedString,
    label: SharedString,
}

impl InlineToken {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
        }
    }

    pub fn id(&self) -> &SharedString {
        &self.id
    }

    pub fn label(&self) -> &SharedString {
        &self.label
    }
}

/// One validated token span inside a text value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineTokenSpan {
    pub range: Range<usize>,
    pub token: InlineToken,
}

impl InlineTokenSpan {
    pub fn range(&self) -> Range<usize> {
        self.range.clone()
    }

    pub fn token(&self) -> &InlineToken {
        &self.token
    }
}

/// Context passed to a token renderer callback when painting an [`InlineTokenSpan`].
#[derive(Debug, Clone)]
pub struct InlineTokenContext {
    token: InlineToken,
    range: Range<usize>,
    selected: bool,
    disabled: bool,
    font_size: Pixels,
    line_height: Pixels,
}

impl InlineTokenContext {
    pub(crate) fn new(
        span: &InlineTokenSpan,
        selected: bool,
        disabled: bool,
        font_size: Pixels,
        line_height: Pixels,
    ) -> Self {
        Self {
            token: span.token.clone(),
            range: span.range.clone(),
            selected,
            disabled,
            font_size,
            line_height,
        }
    }

    pub fn token(&self) -> &InlineToken {
        &self.token
    }

    pub fn range(&self) -> Range<usize> {
        self.range.clone()
    }

    pub fn is_selected(&self) -> bool {
        self.selected
    }

    pub fn is_disabled(&self) -> bool {
        self.disabled
    }

    pub fn font_size(&self) -> Pixels {
        self.font_size
    }

    pub fn line_height(&self) -> Pixels {
        self.line_height
    }
}

/// Validation errors returned by [`InputContent::with_token`] and `set_tokens`.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum InlineTokenError {
    #[error("token range {range:?} is empty")]
    EmptyRange { range: Range<usize> },
    #[error("token range {range:?} is out of bounds for text of length {len}")]
    OutOfBounds { range: Range<usize>, len: usize },
    #[error("token range {range:?} is not aligned to UTF-8 character boundaries")]
    InvalidBoundary { range: Range<usize> },
    #[error("token range {range:?} contains a newline")]
    ContainsNewline { range: Range<usize> },
    #[error("token range {range:?} overlaps an existing token")]
    Overlapping { range: Range<usize> },
    #[error("token content text does not match the current editor value")]
    TextMismatch,
}

/// Validated text value paired with sorted, non-overlapping [`InlineTokenSpan`]s.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InputContent {
    text: SharedString,
    tokens: Vec<InlineTokenSpan>,
}

impl InputContent {
    pub fn new(text: impl Into<SharedString>) -> Self {
        Self {
            text: text.into(),
            tokens: Vec::new(),
        }
    }

    pub fn text(&self) -> &SharedString {
        &self.text
    }

    pub fn tokens(&self) -> &[InlineTokenSpan] {
        &self.tokens
    }

    /// Validates and attaches an atomic token at `range`, keeping spans sorted and disjoint.
    pub fn with_token(
        mut self,
        range: Range<usize>,
        token: InlineToken,
    ) -> Result<Self, InlineTokenError> {
        if range.start >= range.end {
            return Err(InlineTokenError::EmptyRange { range });
        }
        let len = self.text.len();
        if range.end > len {
            return Err(InlineTokenError::OutOfBounds { range, len });
        }
        if !self.text.is_char_boundary(range.start) || !self.text.is_char_boundary(range.end) {
            return Err(InlineTokenError::InvalidBoundary { range });
        }
        if self.text[range.clone()].contains('\n') {
            return Err(InlineTokenError::ContainsNewline { range });
        }
        let insert_at = self
            .tokens
            .partition_point(|existing| existing.range.start < range.start);
        if insert_at > 0 && self.tokens[insert_at - 1].range.end > range.start {
            return Err(InlineTokenError::Overlapping { range });
        }
        if insert_at < self.tokens.len() && range.end > self.tokens[insert_at].range.start {
            return Err(InlineTokenError::Overlapping { range });
        }
        self.tokens
            .insert(insert_at, InlineTokenSpan { range, token });
        Ok(self)
    }
}

/// Returns the token whose interior strictly contains `offset` (`start < offset < end`).
pub fn token_containing_interior(
    tokens: &[InlineTokenSpan],
    offset: usize,
) -> Option<&InlineTokenSpan> {
    let idx = tokens.partition_point(|t| t.range.end <= offset);
    tokens
        .get(idx)
        .filter(|t| t.range.start < offset && offset < t.range.end)
}

/// Returns the token ending exactly at `offset` (for atomic Backspace or Left step).
pub fn token_ending_at(tokens: &[InlineTokenSpan], offset: usize) -> Option<&InlineTokenSpan> {
    let idx = tokens.partition_point(|t| t.range.end < offset);
    tokens.get(idx).filter(|t| t.range.end == offset)
}

/// Returns the token starting exactly at `offset` (for atomic Delete or Right step).
pub fn token_starting_at(tokens: &[InlineTokenSpan], offset: usize) -> Option<&InlineTokenSpan> {
    let idx = tokens.partition_point(|t| t.range.start < offset);
    tokens.get(idx).filter(|t| t.range.start == offset)
}

/// Snaps an offset out of any token interior toward the left edge of that token.
pub fn snap_left(tokens: &[InlineTokenSpan], offset: usize) -> usize {
    token_containing_interior(tokens, offset).map_or(offset, |t| t.range.start)
}

/// Snaps an offset out of any token interior toward the right edge of that token.
pub fn snap_right(tokens: &[InlineTokenSpan], offset: usize) -> usize {
    token_containing_interior(tokens, offset).map_or(offset, |t| t.range.end)
}

/// Snaps an offset out of any token interior to whichever edge is closer in bytes.
pub fn snap_nearest(tokens: &[InlineTokenSpan], offset: usize) -> usize {
    match token_containing_interior(tokens, offset) {
        Some(t) => {
            if offset - t.range.start <= t.range.end - offset {
                t.range.start
            } else {
                t.range.end
            }
        }
        None => offset,
    }
}

/// Expands `(anchor, head)` so neither endpoint lands strictly inside a token.
pub fn expand_selection(tokens: &[InlineTokenSpan], anchor: usize, head: usize) -> (usize, usize) {
    if anchor == head {
        let snapped = snap_nearest(tokens, head);
        return (snapped, snapped);
    }
    if anchor < head {
        (snap_left(tokens, anchor), snap_right(tokens, head))
    } else {
        (snap_right(tokens, anchor), snap_left(tokens, head))
    }
}

/// Updates token spans after replacing `replaced` with `inserted_len` bytes.
/// Tokens untouched before `replaced.start` stay put; tokens overlapping `replaced` are dropped;
/// tokens after `replaced.end` are shifted by the length delta.
pub fn adjust_tokens_after_edit(
    tokens: &mut Vec<InlineTokenSpan>,
    replaced: Range<usize>,
    inserted_len: usize,
) {
    let old_len = replaced.end - replaced.start;
    tokens.retain_mut(|span| {
        if span.range.end <= replaced.start {
            true
        } else if span.range.start >= replaced.end {
            span.range.start = span.range.start - old_len + inserted_len;
            span.range.end = span.range.end - old_len + inserted_len;
            true
        } else {
            false
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_content() -> InputContent {
        InputContent::new("hi :pepega: there :kekw:")
            .with_token(3..11, InlineToken::new("1", ":pepega:"))
            .unwrap()
            .with_token(18..24, InlineToken::new("2", ":kekw:"))
            .unwrap()
    }

    #[test]
    fn validates_overlaps_bounds_and_boundaries() {
        let content = InputContent::new("a😀b");
        assert!(matches!(
            content.clone().with_token(1..2, InlineToken::new("x", "x")),
            Err(InlineTokenError::InvalidBoundary { .. })
        ));
        assert!(matches!(
            content.clone().with_token(2..2, InlineToken::new("x", "x")),
            Err(InlineTokenError::EmptyRange { .. })
        ));
        assert!(matches!(
            content
                .clone()
                .with_token(0..99, InlineToken::new("x", "x")),
            Err(InlineTokenError::OutOfBounds { .. })
        ));
        let ok = content
            .with_token(1..5, InlineToken::new("emoji", "😀"))
            .unwrap();
        assert!(matches!(
            ok.with_token(1..6, InlineToken::new("dup", "😀b")),
            Err(InlineTokenError::Overlapping { .. })
        ));
    }

    #[test]
    fn snapping_and_selection_expansion() {
        let content = sample_content();
        let tokens = content.tokens();
        assert_eq!(snap_left(tokens, 6), 3);
        assert_eq!(snap_right(tokens, 6), 11);
        assert_eq!(snap_nearest(tokens, 5), 3);
        assert_eq!(snap_nearest(tokens, 9), 11);
        assert_eq!(expand_selection(tokens, 1, 6), (1, 11));
        assert_eq!(expand_selection(tokens, 20, 6), (24, 3));
    }

    #[test]
    fn edit_adjustment_shifts_and_drops_touched_tokens() {
        let mut tokens = sample_content().tokens().to_vec();
        // Insert 2 bytes before first token.
        adjust_tokens_after_edit(&mut tokens, 0..0, 2);
        assert_eq!(tokens[0].range, 5..13);
        assert_eq!(tokens[1].range, 20..26);
        // Delete across first token drops it and shifts second token.
        adjust_tokens_after_edit(&mut tokens, 5..13, 0);
        assert_eq!(tokens.len(), 1);
        assert_eq!(tokens[0].range, 12..18);
    }
}
