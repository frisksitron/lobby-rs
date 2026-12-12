//! Window-scoped text selection and clipboard copy state for [`crate::ui::markdown`].

use std::ops::Range;

use gpui::{App, ClipboardItem, Global, SharedString, Window, WindowId};
use rustc_hash::FxHashMap;

use crate::ui::style::GlobalState;

/// Format produced by [`TextSelection::selected_text`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SelectionFormat {
    #[default]
    Plain,
    Markdown,
}

/// Logical document cursor inside a [`crate::ui::markdown::MarkdownView`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct DocPoint {
    pub block_ix: usize,
    pub byte_offset: usize,
}

/// Text representations for one selectable block inside a Markdown view.
#[derive(Debug, Clone)]
pub struct SelectableBlock {
    pub plain: String,
    pub markdown: String,
}

impl SelectableBlock {
    pub fn plain_only(text: impl Into<String>) -> Self {
        let s = text.into();
        Self {
            markdown: s.clone(),
            plain: s,
        }
    }
}

#[derive(Debug, Clone)]
struct ViewSelection {
    view_id: SharedString,
    format: SelectionFormat,
    anchor: DocPoint,
    head: DocPoint,
    dragging: bool,
    blocks: Vec<SelectableBlock>,
}

impl ViewSelection {
    fn ordered(&self) -> (DocPoint, DocPoint) {
        if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }

    fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    fn block_range(&self, block_ix: usize) -> Option<Range<usize>> {
        if self.is_empty() {
            return None;
        }
        let block = self.blocks.get(block_ix)?;
        let len = block.plain.len();
        let (start, end) = self.ordered();
        if block_ix < start.block_ix || block_ix > end.block_ix {
            return None;
        }
        let from = if block_ix == start.block_ix {
            clamp_char_boundary(&block.plain, start.byte_offset)
        } else {
            0
        };
        let to = if block_ix == end.block_ix {
            clamp_char_boundary(&block.plain, end.byte_offset)
        } else {
            len
        };
        (from < to).then_some(from..to)
    }

    fn extract_text(&self) -> String {
        if self.is_empty() {
            return String::new();
        }
        let (start, end) = self.ordered();
        let mut parts = Vec::new();
        for block_ix in start.block_ix..=end.block_ix {
            let Some(block) = self.blocks.get(block_ix) else {
                break;
            };
            let len = block.plain.len();
            let from = if block_ix == start.block_ix {
                clamp_char_boundary(&block.plain, start.byte_offset)
            } else {
                0
            };
            let to = if block_ix == end.block_ix {
                clamp_char_boundary(&block.plain, end.byte_offset)
            } else {
                len
            };
            if from > to {
                continue;
            }
            let slice = match self.format {
                SelectionFormat::Plain => &block.plain[from..to],
                SelectionFormat::Markdown if from == 0 && to == len => block.markdown.as_str(),
                SelectionFormat::Markdown => &block.plain[from..to],
            };
            parts.push(slice);
        }
        parts.join("\n\n")
    }
}

#[derive(Default)]
pub(crate) struct SelectionStore {
    by_window: FxHashMap<WindowId, ViewSelection>,
}

impl Global for SelectionStore {}

impl SelectionStore {
    fn window_id(window: &Window) -> WindowId {
        window.window_handle().window_id()
    }

    fn ensure(cx: &mut App) -> &mut Self {
        if cx.try_global::<Self>().is_none() {
            cx.set_global(Self::default());
        }
        cx.global_mut::<Self>()
    }

    pub(crate) fn start_drag(
        window: &Window,
        cx: &mut App,
        view_id: SharedString,
        format: SelectionFormat,
        point: DocPoint,
        blocks: Vec<SelectableBlock>,
        extend_shift: bool,
    ) {
        if GlobalState::take_suppress_text_selection(cx) {
            return;
        }
        let wid = Self::window_id(window);
        let store = Self::ensure(cx);
        if extend_shift
            && let Some(existing) = store.by_window.get_mut(&wid)
            && existing.view_id == view_id
        {
            existing.head = point;
            existing.dragging = true;
            existing.blocks = blocks;
            return;
        }
        store.by_window.insert(
            wid,
            ViewSelection {
                view_id,
                format,
                anchor: point,
                head: point,
                dragging: true,
                blocks,
            },
        );
    }

    pub(crate) fn select_range(
        window: &Window,
        cx: &mut App,
        view_id: SharedString,
        format: SelectionFormat,
        anchor: DocPoint,
        head: DocPoint,
        blocks: Vec<SelectableBlock>,
    ) {
        let wid = Self::window_id(window);
        let store = Self::ensure(cx);
        store.by_window.insert(
            wid,
            ViewSelection {
                view_id,
                format,
                anchor,
                head,
                dragging: false,
                blocks,
            },
        );
    }

    pub(crate) fn update_drag(
        window: &Window,
        cx: &mut App,
        view_id: &SharedString,
        point: DocPoint,
    ) -> bool {
        if !cx.has_global::<Self>() {
            return false;
        }
        let wid = Self::window_id(window);
        let store = cx.global_mut::<Self>();
        let Some(sel) = store.by_window.get_mut(&wid) else {
            return false;
        };
        if !sel.dragging || sel.view_id != *view_id {
            return false;
        }
        if sel.head != point {
            sel.head = point;
            return true;
        }
        false
    }

    pub(crate) fn end_drag(window: &Window, cx: &mut App) -> bool {
        if !cx.has_global::<Self>() {
            return false;
        }
        let wid = Self::window_id(window);
        let store = cx.global_mut::<Self>();
        let Some(sel) = store.by_window.get_mut(&wid) else {
            return false;
        };
        let was = sel.dragging;
        sel.dragging = false;
        if sel.is_empty() {
            store.by_window.remove(&wid);
        }
        was
    }

    pub(crate) fn clear_for_view(window: &Window, cx: &mut App, view_id: &SharedString) -> bool {
        if !cx.has_global::<Self>() {
            return false;
        }
        let wid = Self::window_id(window);
        let store = cx.global_mut::<Self>();
        if store
            .by_window
            .get(&wid)
            .is_some_and(|sel| sel.view_id == *view_id)
        {
            store.by_window.remove(&wid);
            return true;
        }
        false
    }

    pub(crate) fn is_dragging(window: &Window, cx: &App, view_id: &SharedString) -> bool {
        let wid = Self::window_id(window);
        cx.try_global::<Self>()
            .and_then(|s| s.by_window.get(&wid))
            .is_some_and(|sel| sel.dragging && sel.view_id == *view_id)
    }

    pub(crate) fn has_view_selection(window: &Window, cx: &App, view_id: &SharedString) -> bool {
        let wid = Self::window_id(window);
        cx.try_global::<Self>()
            .and_then(|s| s.by_window.get(&wid))
            .is_some_and(|sel| !sel.is_empty() && sel.view_id == *view_id)
    }

    pub(crate) fn block_selection(
        window: &Window,
        cx: &App,
        view_id: &SharedString,
        block_ix: usize,
    ) -> Option<Range<usize>> {
        let wid = Self::window_id(window);
        let sel = cx.try_global::<Self>()?.by_window.get(&wid)?;
        if sel.view_id != *view_id {
            return None;
        }
        sel.block_range(block_ix)
    }

    pub(crate) fn refresh_blocks(
        window: &Window,
        cx: &mut App,
        view_id: &SharedString,
        blocks: &[SelectableBlock],
    ) {
        if !cx.has_global::<Self>() {
            return;
        }
        let wid = Self::window_id(window);
        let store = cx.global_mut::<Self>();
        if let Some(sel) = store.by_window.get_mut(&wid)
            && sel.view_id == *view_id
        {
            sel.blocks = blocks.to_vec();
        }
    }
}

/// Public query and clipboard helpers for active Markdown text selections.
pub struct TextSelection;

impl TextSelection {
    /// Returns the currently selected text in `window`, or an empty string if nothing is selected.
    pub fn selected_text(window: &Window, cx: &App) -> String {
        let wid = SelectionStore::window_id(window);
        cx.try_global::<SelectionStore>()
            .and_then(|store| store.by_window.get(&wid))
            .map(ViewSelection::extract_text)
            .unwrap_or_default()
    }

    /// Returns whether `window` currently has a non-empty text selection.
    pub fn has_selection(window: &Window, cx: &App) -> bool {
        let wid = SelectionStore::window_id(window);
        cx.try_global::<SelectionStore>()
            .and_then(|store| store.by_window.get(&wid))
            .is_some_and(|sel| !sel.is_empty())
    }

    /// Clears the active text selection in `window`.
    pub fn clear(window: &Window, cx: &mut App) {
        if !cx.has_global::<SelectionStore>() {
            return;
        }
        let wid = SelectionStore::window_id(window);
        cx.global_mut::<SelectionStore>().by_window.remove(&wid);
    }

    /// Copies the active selection in `window` to the system clipboard. Returns `true` if text was
    /// copied.
    pub fn copy_selected(window: &Window, cx: &mut App) -> bool {
        let text = Self::selected_text(window, cx);
        if text.is_empty() {
            return false;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        true
    }
}

/// Clamps `offset` to `0..=s.len()` on a valid UTF-8 character boundary.
pub(crate) fn clamp_char_boundary(s: &str, offset: usize) -> usize {
    let mut i = offset.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// Expands `byte_offset` to the enclosing word boundaries for double-click selection.
pub(crate) fn word_range_at(s: &str, byte_offset: usize) -> Range<usize> {
    if s.is_empty() {
        return 0..0;
    }
    let idx = clamp_char_boundary(s, byte_offset).min(s.len());
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let target_is_word = s[idx..]
        .chars()
        .next()
        .or_else(|| s[..idx].chars().next_back())
        .is_some_and(is_word);

    let mut start = idx;
    for (pos, ch) in s[..idx].char_indices().rev() {
        if is_word(ch) == target_is_word {
            start = pos;
        } else {
            break;
        }
    }
    let mut end = idx;
    for (rel, ch) in s[idx..].char_indices() {
        if is_word(ch) == target_is_word {
            end = idx + rel + ch.len_utf8();
        } else {
            break;
        }
    }
    start..end
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_range_expands_around_cursor_and_unicode() {
        let s = "hello café_42 world!";
        assert_eq!(&s[word_range_at(s, 1)], "hello");
        assert_eq!(&s[word_range_at(s, 8)], "café_42");
        assert_eq!(&s[word_range_at(s, 5)], " ");
    }

    #[test]
    fn multi_block_selection_extracts_plain_and_markdown_cleanly() {
        let blocks = vec![
            SelectableBlock {
                plain: "Hello bold world".into(),
                markdown: "Hello **bold** world".into(),
            },
            SelectableBlock {
                plain: "Second line".into(),
                markdown: "Second *line*".into(),
            },
        ];
        // Reverse drag from block 1 byte 6 back to block 0 byte 6.
        let sel = ViewSelection {
            view_id: "msg-1".into(),
            format: SelectionFormat::Plain,
            anchor: DocPoint {
                block_ix: 1,
                byte_offset: 6,
            },
            head: DocPoint {
                block_ix: 0,
                byte_offset: 6,
            },
            dragging: false,
            blocks: blocks.clone(),
        };
        assert_eq!(sel.block_range(0), Some(6..16));
        assert_eq!(sel.block_range(1), Some(0..6));
        assert_eq!(sel.extract_text(), "bold world\n\nSecond");

        // Full-block selection in Markdown format preserves Markdown syntax.
        let full = ViewSelection {
            view_id: "msg-1".into(),
            format: SelectionFormat::Markdown,
            anchor: DocPoint {
                block_ix: 0,
                byte_offset: 0,
            },
            head: DocPoint {
                block_ix: 1,
                byte_offset: blocks[1].plain.len(),
            },
            dragging: false,
            blocks,
        };
        assert_eq!(full.extract_text(), "Hello **bold** world\n\nSecond *line*");
    }
}
