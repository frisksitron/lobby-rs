//! Cursor movement, text selection, editing mutations, undo/redo, and pointer interaction
//! for [super::InputBaseState].

use std::ops::Range;

use gpui::{ClipboardItem, Context, Modifiers, Pixels, Point, ScrollDelta, Window, px};

use super::{
    history::{EditKind, HistorySnapshot},
    state::{
        DragMode, InputBaseState, InputContextMenuCapabilities, InputEvent, InputModeKind,
        SCROLL_PIXELS_PER_LINE,
    },
    text::{
        floor_char_boundary, line_col_of, line_end, line_range_at, line_start, next_grapheme,
        next_word, normalize_paste, offset_at_line_col, prev_grapheme, prev_word, word_range_at,
    },
    tokens::{
        adjust_tokens_after_edit, expand_selection, snap_left, snap_nearest, snap_right,
        token_containing_interior, token_ending_at, token_starting_at,
    },
};

impl<M: InputModeKind> InputBaseState<M> {
    pub(super) fn apply_replacement(
        &mut self,
        range: Range<usize>,
        replacement: &str,
        kind: EditKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let start = floor_char_boundary(&self.text, range.start.min(self.text.len()));
        let end = floor_char_boundary(&self.text, range.end.min(self.text.len()));
        let (start, end) = (start.min(end), start.max(end));
        let before = self.snapshot();

        self.text.replace_range(start..end, replacement);
        self.sync_value_cache();
        adjust_tokens_after_edit(&mut self.tokens, start..end, replacement.len());

        let new_pos = start + replacement.len();
        self.anchor = new_pos;
        self.head = new_pos;
        self.marked_range = None;
        self.composition_start_snapshot = None;
        self.clear_vertical_memory();

        let after = self.snapshot();
        let now = cx.background_executor().now();
        self.history.record(before, after, kind, now);
        self.scroll_caret_into_view();
        self.reset_blink(window, cx);
        window.notify_text_input_changed(&self.focus_handle);
        cx.emit(InputEvent::Change);
        cx.notify();
    }

    fn move_cursor(
        &mut self,
        target: usize,
        extend: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = floor_char_boundary(&self.text, target.min(self.text.len()));
        if extend {
            let (anchor, head) = expand_selection(&self.tokens, self.anchor, target);
            self.anchor = anchor;
            self.head = head;
        } else {
            let pos = snap_nearest(&self.tokens, target);
            self.anchor = pos;
            self.head = pos;
        }
        self.scroll_caret_into_view();
        self.reset_blink(window, cx);
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    // --- Keyboard editing & navigation operations ---

    pub fn move_left(&mut self, extend: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_vertical_memory();
        if !extend && self.anchor != self.head {
            let target = self.selected_range().start;
            self.move_cursor(target, false, window, cx);
            return;
        }
        let next = if let Some(tok) = token_ending_at(&self.tokens, self.head) {
            tok.range.start
        } else {
            snap_left(&self.tokens, prev_grapheme(&self.text, self.head))
        };
        self.move_cursor(next, extend, window, cx);
    }

    pub fn move_right(&mut self, extend: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_vertical_memory();
        if !extend && self.anchor != self.head {
            let target = self.selected_range().end;
            self.move_cursor(target, false, window, cx);
            return;
        }
        let next = if let Some(tok) = token_starting_at(&self.tokens, self.head) {
            tok.range.end
        } else {
            snap_right(&self.tokens, next_grapheme(&self.text, self.head))
        };
        self.move_cursor(next, extend, window, cx);
    }

    pub fn move_word_left(&mut self, extend: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_vertical_memory();
        let next = if let Some(tok) = token_ending_at(&self.tokens, self.head) {
            tok.range.start
        } else {
            snap_left(&self.tokens, prev_word(&self.text, self.head))
        };
        self.move_cursor(next, extend, window, cx);
    }

    pub fn move_word_right(&mut self, extend: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_vertical_memory();
        let next = if let Some(tok) = token_starting_at(&self.tokens, self.head) {
            tok.range.end
        } else {
            snap_right(&self.tokens, next_word(&self.text, self.head))
        };
        self.move_cursor(next, extend, window, cx);
    }

    pub fn move_up(&mut self, extend: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !M::MULTI_LINE {
            self.clear_vertical_memory();
            self.move_cursor(0, extend, window, cx);
            return;
        }
        let target = if let Some(layout) = &self.layout
            && layout.text_len == self.text.len()
            && !layout.rows.is_empty()
        {
            let (next, pref_x) =
                layout.move_vertical(self.head, -1, self.preferred_x, &self.tokens);
            self.preferred_x = Some(pref_x);
            next
        } else {
            let (line, col) = line_col_of(&self.text, self.head);
            let target_col = self.preferred_col.unwrap_or(col);
            self.preferred_col = Some(target_col);
            if line == 0 {
                0
            } else {
                snap_nearest(
                    &self.tokens,
                    offset_at_line_col(&self.text, line - 1, target_col),
                )
            }
        };
        self.move_cursor(target, extend, window, cx);
    }

    pub fn move_down(&mut self, extend: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !M::MULTI_LINE {
            self.clear_vertical_memory();
            self.move_cursor(self.text.len(), extend, window, cx);
            return;
        }
        let target = if let Some(layout) = &self.layout
            && layout.text_len == self.text.len()
            && !layout.rows.is_empty()
        {
            let (next, pref_x) = layout.move_vertical(self.head, 1, self.preferred_x, &self.tokens);
            self.preferred_x = Some(pref_x);
            next
        } else {
            let (line, col) = line_col_of(&self.text, self.head);
            let target_col = self.preferred_col.unwrap_or(col);
            self.preferred_col = Some(target_col);
            snap_nearest(
                &self.tokens,
                offset_at_line_col(&self.text, line + 1, target_col),
            )
        };
        self.move_cursor(target, extend, window, cx);
    }

    pub fn move_home(&mut self, extend: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_vertical_memory();
        let target = if let Some(layout) = &self.layout
            && layout.text_len == self.text.len()
            && !layout.rows.is_empty()
        {
            let row = &layout.rows[layout.row_index_for_offset(self.head)];
            row.byte_range.start
        } else {
            line_start(&self.text, self.head)
        };
        self.move_cursor(target, extend, window, cx);
    }

    pub fn move_end(&mut self, extend: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_vertical_memory();
        let target = if let Some(layout) = &self.layout
            && layout.text_len == self.text.len()
            && !layout.rows.is_empty()
        {
            let row = &layout.rows[layout.row_index_for_offset(self.head)];
            row.byte_range.end
        } else {
            line_end(&self.text, self.head)
        };
        self.move_cursor(target, extend, window, cx);
    }

    pub fn move_to_start(&mut self, extend: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_vertical_memory();
        self.move_cursor(0, extend, window, cx);
    }

    pub fn move_to_end(&mut self, extend: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_vertical_memory();
        self.move_cursor(self.text.len(), extend, window, cx);
    }

    pub fn select_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_vertical_memory();
        self.anchor = 0;
        self.head = self.text.len();
        self.scroll_caret_into_view();
        self.reset_blink(window, cx);
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    pub fn backspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_editable() {
            return;
        }
        let range = if self.anchor != self.head {
            self.selected_range()
        } else if self.head == 0 {
            return;
        } else if let Some(tok) = token_ending_at(&self.tokens, self.head) {
            tok.range.clone()
        } else {
            let prev = snap_left(&self.tokens, prev_grapheme(&self.text, self.head));
            prev..self.head
        };
        self.apply_replacement(range, "", EditKind::Delete, window, cx);
    }

    pub fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_editable() {
            return;
        }
        let range = if self.anchor != self.head {
            self.selected_range()
        } else if self.head >= self.text.len() {
            return;
        } else if let Some(tok) = token_starting_at(&self.tokens, self.head) {
            tok.range.clone()
        } else {
            let next = snap_right(&self.tokens, next_grapheme(&self.text, self.head));
            self.head..next
        };
        self.apply_replacement(range, "", EditKind::Delete, window, cx);
    }

    pub fn delete_word_left(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_editable() {
            return;
        }
        let range = if self.anchor != self.head {
            self.selected_range()
        } else if self.head == 0 {
            return;
        } else if let Some(tok) = token_ending_at(&self.tokens, self.head) {
            tok.range.clone()
        } else {
            let prev = snap_left(&self.tokens, prev_word(&self.text, self.head));
            prev..self.head
        };
        self.apply_replacement(range, "", EditKind::Delete, window, cx);
    }

    pub fn delete_word_right(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_editable() {
            return;
        }
        let range = if self.anchor != self.head {
            self.selected_range()
        } else if self.head >= self.text.len() {
            return;
        } else if let Some(tok) = token_starting_at(&self.tokens, self.head) {
            tok.range.clone()
        } else {
            let next = snap_right(&self.tokens, next_word(&self.text, self.head));
            self.head..next
        };
        self.apply_replacement(range, "", EditKind::Delete, window, cx);
    }

    pub fn copy(&mut self, cx: &mut Context<Self>) {
        if self.masked {
            return;
        }
        let selected = self.selected_value();
        if !selected.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(selected.to_owned()));
        }
    }

    pub fn cut(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_editable() || self.masked {
            return;
        }
        let range = self.selected_range();
        if range.is_empty() {
            return;
        }
        let selected = self.text[range.clone()].to_owned();
        cx.write_to_clipboard(ClipboardItem::new_string(selected));
        self.apply_replacement(range, "", EditKind::Other, window, cx);
    }

    pub fn paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_editable() {
            return;
        }
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return;
        };
        let normalized = normalize_paste(&text, M::MULTI_LINE);
        let range = self.selected_range();
        self.apply_replacement(range, &normalized, EditKind::Other, window, cx);
    }

    pub fn undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_editable() {
            return;
        }
        let Some(snap) = self.history.undo() else {
            return;
        };
        self.restore_snapshot(snap, window, cx);
    }

    pub fn redo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_editable() {
            return;
        }
        let Some(snap) = self.history.redo() else {
            return;
        };
        self.restore_snapshot(snap, window, cx);
    }

    fn restore_snapshot(
        &mut self,
        snap: HistorySnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.text = snap.text;
        self.sync_value_cache();
        self.tokens.clear();
        self.marked_range = None;
        self.composition_start_snapshot = None;
        self.anchor = floor_char_boundary(&self.text, snap.anchor.min(self.text.len()));
        self.head = floor_char_boundary(&self.text, snap.head.min(self.text.len()));
        self.clear_vertical_memory();
        self.scroll_caret_into_view();
        self.reset_blink(window, cx);
        window.notify_text_input_changed(&self.focus_handle);
        cx.emit(InputEvent::Change);
        cx.notify();
    }

    pub fn enter(&mut self, secondary: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.disabled {
            return;
        }
        if M::MULTI_LINE {
            let should_submit = if self.submit_on_enter {
                !secondary
            } else {
                secondary
            };
            if should_submit {
                cx.emit(InputEvent::PressEnter { secondary });
            } else if self.is_editable() {
                let range = self.selected_range();
                self.history.flush_group();
                self.apply_replacement(range, "\n", EditKind::Other, window, cx);
            }
        } else {
            cx.emit(InputEvent::PressEnter { secondary });
        }
    }

    pub fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.marked_range.take().is_some() {
            self.composition_start_snapshot = None;
            cx.notify();
            return true;
        }
        if self.anchor != self.head {
            self.anchor = self.head;
            self.reset_blink(window, cx);
            window.notify_text_selection_changed(&self.focus_handle);
            cx.notify();
            return true;
        }
        false
    }

    // --- Mouse & scroll interactions ---

    pub(crate) fn on_mouse_down(
        &mut self,
        position: Point<Pixels>,
        click_count: usize,
        modifiers: Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.disabled {
            return;
        }
        window.focus(&self.focus_handle, cx);
        self.focused = true;
        self.window_active = window.is_window_active();
        self.clear_vertical_memory();
        self.history.flush_group();

        let offset = self
            .layout
            .as_ref()
            .map_or(self.head, |l| l.offset_for_point(position, &self.tokens));

        match click_count {
            0 | 1 => {
                self.drag_mode = DragMode::Char;
                if modifiers.shift {
                    let (a, h) = expand_selection(&self.tokens, self.anchor, offset);
                    self.anchor = a;
                    self.head = h;
                    self.drag_origin = self.anchor..self.anchor;
                } else {
                    let pos = snap_nearest(&self.tokens, offset);
                    self.anchor = pos;
                    self.head = pos;
                    self.drag_origin = pos..pos;
                }
            }
            2 => {
                self.drag_mode = DragMode::Word;
                let range = self.word_or_token_range_at(offset, position);
                self.anchor = range.start;
                self.head = range.end;
                self.drag_origin = range;
            }
            _ => {
                self.drag_mode = DragMode::Line;
                let raw = line_range_at(&self.text, offset);
                let (a, h) = expand_selection(&self.tokens, raw.start, raw.end);
                self.anchor = a;
                self.head = h;
                self.drag_origin = a..h;
            }
        }
        self.dragging = true;
        self.scroll_caret_into_view();
        self.reset_blink(window, cx);
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn word_or_token_range_at(&self, offset: usize, position: Point<Pixels>) -> Range<usize> {
        // Check if the click landed directly on an inline token chip.
        if let Some(layout) = &self.layout {
            let local_x = position.x - layout.content_origin.x + layout.scroll_offset.x;
            let local_y = position.y - layout.content_origin.y + layout.scroll_offset.y;
            if let Some(row) = layout
                .rows
                .iter()
                .find(|r| local_y >= r.y && local_y < r.y + r.height)
            {
                for item in &row.items {
                    if let super::layout::RowItem::Token {
                        byte_range,
                        x,
                        width,
                        ..
                    } = item
                        && local_x >= *x
                        && local_x <= *x + *width
                    {
                        return byte_range.clone();
                    }
                }
            }
        }
        if let Some(tok) = token_containing_interior(&self.tokens, offset) {
            return tok.range.clone();
        }
        let raw = word_range_at(&self.text, offset);
        let (a, h) = expand_selection(&self.tokens, raw.start, raw.end);
        a..h
    }

    pub(crate) fn on_mouse_move(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.dragging || self.disabled {
            return;
        }
        // Auto-scroll when pointer drags past viewport edges.
        if let Some(layout) = self.layout.as_mut() {
            let left = layout.content_origin.x;
            let right = left + layout.viewport_size.width;
            let top = layout.content_origin.y;
            let bottom = top + layout.viewport_size.height;
            if !M::MULTI_LINE {
                if position.x < left {
                    self.scroll_offset.x =
                        (self.scroll_offset.x - (left - position.x)).max(Pixels::ZERO);
                } else if position.x > right {
                    let max_x =
                        (layout.content_size.width - layout.viewport_size.width).max(Pixels::ZERO);
                    self.scroll_offset.x = (self.scroll_offset.x + (position.x - right)).min(max_x);
                }
            } else if position.y < top {
                self.scroll_offset.y =
                    (self.scroll_offset.y - (top - position.y)).max(Pixels::ZERO);
            } else if position.y > bottom {
                let max_y =
                    (layout.content_size.height - layout.viewport_size.height).max(Pixels::ZERO);
                self.scroll_offset.y = (self.scroll_offset.y + (position.y - bottom)).min(max_y);
            }
            layout.scroll_offset = self.scroll_offset;
        }

        let offset = self
            .layout
            .as_ref()
            .map_or(self.head, |l| l.offset_for_point(position, &self.tokens));

        match self.drag_mode {
            DragMode::Char => {
                let (a, h) = expand_selection(&self.tokens, self.anchor, offset);
                self.anchor = a;
                self.head = h;
            }
            DragMode::Word => {
                let target = self.word_or_token_range_at(offset, position);
                if target.start < self.drag_origin.start {
                    self.anchor = self.drag_origin.end;
                    self.head = target.start;
                } else {
                    self.anchor = self.drag_origin.start;
                    self.head = target.end.max(self.drag_origin.end);
                }
            }
            DragMode::Line => {
                let target = line_range_at(&self.text, offset);
                let (ts, te) = expand_selection(&self.tokens, target.start, target.end);
                if ts < self.drag_origin.start {
                    self.anchor = self.drag_origin.end;
                    self.head = ts;
                } else {
                    self.anchor = self.drag_origin.start;
                    self.head = te.max(self.drag_origin.end);
                }
            }
        }
        self.reset_blink(window, cx);
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    pub(crate) fn on_mouse_up(&mut self, cx: &mut Context<Self>) {
        if self.dragging {
            self.dragging = false;
            cx.notify();
        }
    }

    pub(crate) fn on_right_click(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.context_menu_enabled {
            return;
        }
        let Some(handler) = self.context_menu_handler.clone() else {
            return;
        };
        let caps = InputContextMenuCapabilities {
            editable: self.is_editable(),
            copyable: !self.masked && !self.selected_range().is_empty(),
        };
        handler(caps, position, window, cx);
    }

    pub(crate) fn on_scroll(&mut self, delta: ScrollDelta, cx: &mut Context<Self>) -> bool {
        if !M::MULTI_LINE {
            return false;
        }
        let Some(layout) = self.layout.as_mut() else {
            return false;
        };
        let max_y = (layout.content_size.height - layout.viewport_size.height).max(Pixels::ZERO);
        let min_overflow = px(0.5); // px: sub-pixel overflow threshold
        if max_y <= min_overflow {
            return false;
        }
        let dy = match delta {
            ScrollDelta::Lines(d) => px(d.y * SCROLL_PIXELS_PER_LINE), // px: wheel notch step
            ScrollDelta::Pixels(d) => d.y,
        };
        let next_y = (self.scroll_offset.y - dy).clamp(Pixels::ZERO, max_y);
        let eps = px(0.01); // px: scroll change epsilon
        if (next_y - self.scroll_offset.y).abs() <= eps {
            return false;
        }
        self.scroll_offset.y = next_y;
        layout.scroll_offset = self.scroll_offset;
        cx.notify();
        true
    }
}
