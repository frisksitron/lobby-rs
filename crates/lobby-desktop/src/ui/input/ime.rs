//! OS IME EntityInputHandler bridge for [super::InputBaseState].

use std::ops::Range;

use gpui::{Bounds, Context, EntityInputHandler, Pixels, Point, UTF16Selection, Window};

use super::{
    history::EditKind,
    state::{InputBaseState, InputEvent, InputModeKind},
    text::{
        floor_char_boundary, normalize_paste, utf8_range_to_utf16, utf8_to_utf16, utf16_len,
        utf16_range_to_utf8,
    },
    tokens::{adjust_tokens_after_edit, expand_selection},
};

impl<M: InputModeKind> EntityInputHandler for InputBaseState<M> {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let byte_range = utf16_range_to_utf8(&self.text, range_utf16);
        adjusted_range.replace(utf8_range_to_utf16(&self.text, byte_range.clone()));
        Some(self.text[byte_range].to_owned())
    }

    fn selected_text_range(
        &mut self,
        ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        if self.disabled && !ignore_disabled_input {
            return None;
        }
        Some(UTF16Selection {
            range: utf8_range_to_utf16(&self.text, self.selected_range()),
            reversed: self.selection_reversed(),
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_range
            .clone()
            .map(|r| utf8_range_to_utf16(&self.text, r))
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.marked_range.take().is_some() {
            if let Some(before) = self.composition_start_snapshot.take() {
                let after = self.snapshot();
                let now = cx.background_executor().now();
                self.history.record(before, after, EditKind::Other, now);
            }
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_editable() {
            return;
        }
        let target = range_utf16
            .map(|r| utf16_range_to_utf8(&self.text, r))
            .or_else(|| self.marked_range.take())
            .unwrap_or_else(|| self.selected_range());

        let normalized = normalize_paste(new_text, M::MULTI_LINE);

        if let Some(before) = self.composition_start_snapshot.take() {
            let start = floor_char_boundary(&self.text, target.start.min(self.text.len()));
            let end = floor_char_boundary(&self.text, target.end.min(self.text.len()));
            self.text.replace_range(start..end, &normalized);
            self.sync_value_cache();
            adjust_tokens_after_edit(&mut self.tokens, start..end, normalized.len());
            let new_pos = start + normalized.len();
            self.anchor = new_pos;
            self.head = new_pos;
            self.marked_range = None;
            self.clear_vertical_memory();
            let after = self.snapshot();
            let now = cx.background_executor().now();
            self.history.record(before, after, EditKind::Other, now);
            self.scroll_caret_into_view();
            self.reset_blink(window, cx);
            window.notify_text_input_changed(&self.focus_handle);
            cx.emit(InputEvent::Change);
            cx.notify();
            return;
        }

        let kind = if normalized.is_empty() {
            EditKind::Delete
        } else {
            EditKind::Insert
        };
        self.apply_replacement(target, &normalized, kind, window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_editable() {
            return;
        }
        if self.composition_start_snapshot.is_none() {
            self.history.flush_group();
            self.composition_start_snapshot = Some(self.snapshot());
        }
        let target = range_utf16
            .map(|r| utf16_range_to_utf8(&self.text, r))
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| self.selected_range());
        let start = floor_char_boundary(&self.text, target.start.min(self.text.len()));
        let end = floor_char_boundary(&self.text, target.end.min(self.text.len()));
        let (start, end) = (start.min(end), start.max(end));

        let normalized = normalize_paste(new_text, M::MULTI_LINE);
        self.text.replace_range(start..end, &normalized);
        self.sync_value_cache();
        adjust_tokens_after_edit(&mut self.tokens, start..end, normalized.len());

        if normalized.is_empty() {
            self.marked_range = None;
        } else {
            self.marked_range = Some(start..start + normalized.len());
        }

        if let Some(rel_utf16) = new_selected_range_utf16 {
            let rel = utf16_range_to_utf8(&normalized, rel_utf16);
            self.anchor = start + rel.start;
            self.head = start + rel.end;
        } else {
            let pos = start + normalized.len();
            self.anchor = pos;
            self.head = pos;
        }
        self.clear_vertical_memory();
        self.scroll_caret_into_view();
        self.reset_blink(window, cx);
        window.notify_text_input_changed(&self.focus_handle);
        cx.emit(InputEvent::Change);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let byte_range = utf16_range_to_utf8(&self.text, range_utf16);
        self.range_to_bounds(&byte_range)
    }

    fn selection_bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        let Some(layout) = &self.layout else {
            return Vec::new();
        };
        let byte_range = utf16_range_to_utf8(&self.text, range_utf16);
        layout.selection_rects(&byte_range)
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let layout = self.layout.as_ref()?;
        let byte_offset = layout.offset_for_point(point, &self.tokens);
        Some(utf8_to_utf16(&self.text, byte_offset))
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let byte_range = utf16_range_to_utf8(&self.text, range_utf16);
        let (anchor, head) = expand_selection(&self.tokens, byte_range.start, byte_range.end);
        self.anchor = anchor;
        self.head = head;
        self.clear_vertical_memory();
        self.scroll_caret_into_view();
        self.reset_blink(window, cx);
        cx.notify();
    }

    fn text_length_utf16(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        Some(utf16_len(&self.text))
    }

    fn accepts_text_input(&self, _window: &mut Window, _cx: &mut Context<Self>) -> bool {
        self.is_editable()
    }
}
