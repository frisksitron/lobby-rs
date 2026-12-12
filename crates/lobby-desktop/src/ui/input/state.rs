//! Single-line (`InputState`) and multi-line (`TextareaState`) text input state implementing
//! GPUI's `EntityInputHandler`, idle-pausing caret blink, mouse selection, undo/redo, clipboard,
//! and atomic `InlineToken` editing.

use std::{marker::PhantomData, ops::Range, rc::Rc, time::Duration};

use gpui::{
    App, Bounds, ClipboardItem, Context, Edges, EntityInputHandler, EventEmitter, FocusHandle,
    Focusable, Hsla, Modifiers, Pixels, Point, Role, ScrollDelta, SharedString, Subscription, Task,
    UTF16Selection, Window, hsla, px,
};

use crate::ui::theme::{CursorBlink, Theme};

use super::{
    history::{EditKind, HistorySnapshot, UndoHistory},
    layout::TextLayout,
    text::{
        floor_char_boundary, line_col_of, line_end, line_range_at, line_start, next_grapheme,
        next_word, normalize_paste, offset_at_line_col, prev_grapheme, prev_word,
        utf8_range_to_utf16, utf8_to_utf16, utf16_len, utf16_range_to_utf8, word_range_at,
    },
    tokens::{
        InlineTokenError, InlineTokenSpan, InputContent, adjust_tokens_after_edit,
        expand_selection, snap_left, snap_nearest, snap_right, token_containing_interior,
        token_ending_at, token_starting_at,
    },
};

/// Default idle timeout after which a focused caret stops blinking so idle inputs wake 0 times.
pub const DEFAULT_BLINK_IDLE_TIMEOUT: Duration = Duration::from_secs(10);

/// Pixels scrolled per mouse wheel line notch in multi-line inputs.
const SCROLL_PIXELS_PER_LINE: f32 = 24.;

/// Extra pixels kept visible beside the caret during horizontal/vertical scroll clamping.
const CARET_SCROLL_MARGIN_PX: f32 = 4.;

/// Events emitted by [`InputState`] and [`TextareaState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputEvent {
    Change,
    PressEnter { secondary: bool },
    Focus,
    Blur,
}

/// Compile-time mode tag distinguishing single-line and multi-line text inputs.
pub trait InputModeKind: 'static {
    const MULTI_LINE: bool;
}

/// Marker for single-line text inputs ([`InputState`]).
pub struct SingleLine;

impl InputModeKind for SingleLine {
    const MULTI_LINE: bool = false;
}

/// Marker for multi-line text inputs ([`TextareaState`]).
pub struct MultiLine;

impl InputModeKind for MultiLine {
    const MULTI_LINE: bool = true;
}

/// Single-line text input state entity.
pub type InputState = InputBaseState<SingleLine>;

/// Multi-line text input state entity.
pub type TextareaState = InputBaseState<MultiLine>;

/// Colors used by the input canvas to paint text, placeholder, selection, and caret.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InputEditorStyle {
    pub foreground: Hsla,
    pub muted_foreground: Hsla,
    pub selection: Hsla,
    pub caret: Hsla,
}

impl Default for InputEditorStyle {
    fn default() -> Self {
        Self {
            foreground: hsla(0., 0., 0.95, 1.),
            muted_foreground: hsla(0., 0., 0.62, 1.),
            selection: hsla(217. / 360., 0.85, 0.6, 0.32),
            caret: hsla(0., 0., 0.95, 1.),
        }
    }
}

/// Accessibility metadata projected onto the input's AccessKit node.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InputAccessibility {
    pub role: Option<Role>,
    pub label: Option<SharedString>,
    pub placeholder: Option<SharedString>,
}

impl InputAccessibility {
    pub fn new(role: Option<Role>) -> Self {
        Self {
            role,
            label: None,
            placeholder: None,
        }
    }

    pub fn with_label(mut self, label: Option<SharedString>) -> Self {
        self.label = label;
        self
    }

    pub fn with_placeholder(mut self, placeholder: Option<SharedString>) -> Self {
        self.placeholder = placeholder;
        self
    }
}

/// Capabilities reported to a right-click context menu handler.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputContextMenuCapabilities {
    editable: bool,
    copyable: bool,
}

impl InputContextMenuCapabilities {
    pub fn is_editable(self) -> bool {
        self.editable
    }

    pub fn is_copyable(self) -> bool {
        self.copyable
    }
}

/// Callback invoked when the user right-clicks an input with built-in context menus enabled.
pub type ContextMenuCallback =
    Rc<dyn Fn(InputContextMenuCapabilities, Point<Pixels>, &mut Window, &mut App)>;

/// Borrowed view of presentation metadata on [`InputBaseState`].
pub struct InputPresentation<'a> {
    placeholder: &'a SharedString,
    focus_handle: &'a FocusHandle,
}

impl<'a> InputPresentation<'a> {
    pub fn placeholder(&self) -> &'a SharedString {
        self.placeholder
    }

    pub fn focus_handle(&self) -> &'a FocusHandle {
        self.focus_handle
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum DragMode {
    #[default]
    Char,
    Word,
    Line,
}

/// Unified entity state backing both [`InputState`] and [`TextareaState`].
pub struct InputBaseState<M: InputModeKind> {
    _mode: PhantomData<M>,
    focus_handle: FocusHandle,
    /// Optional secondary focus handle (e.g., an open context menu) that keeps selection painted.
    selection_focus: Option<FocusHandle>,
    text: String,
    value_cache: SharedString,
    placeholder: SharedString,
    /// Byte offset where the current selection began.
    anchor: usize,
    /// Byte offset of the active caret end of the selection.
    head: usize,
    /// Active IME preedit range in UTF-8 byte offsets.
    marked_range: Option<Range<usize>>,
    /// Saved snapshot before IME composition started so commit records one clean undo step.
    composition_start_snapshot: Option<HistorySnapshot>,
    tokens: Vec<InlineTokenSpan>,
    history: UndoHistory,
    masked: bool,
    disabled: bool,
    read_only: bool,
    submit_on_enter: bool,
    min_rows: usize,
    max_rows: Option<usize>,
    context_menu_enabled: bool,
    context_menu_handler: Option<ContextMenuCallback>,
    editor_style: InputEditorStyle,
    editor_paddings: Edges<Pixels>,
    accessibility: InputAccessibility,
    /// Preserved horizontal position for consecutive Up/Down moves.
    preferred_x: Option<Pixels>,
    /// Preserved logical grapheme column when moving vertically before a layout exists.
    preferred_col: Option<usize>,
    /// Non-negative content scroll offset.
    scroll_offset: Point<Pixels>,
    /// Last painted layout geometry, shared with hit-testing and `range_to_bounds`.
    layout: Option<TextLayout>,
    dragging: bool,
    drag_mode: DragMode,
    drag_origin: Range<usize>,
    /// Caret blink policy override; falls back to `Theme::cursor_blink` or idle-pausing default.
    cursor_blink: Option<CursorBlink>,
    blink_visible: bool,
    blink_paused_idle: bool,
    blink_epoch: u64,
    blink_task: Option<Task<()>>,
    focused: bool,
    window_active: bool,
    _subscriptions: Vec<Subscription>,
}

impl<M: InputModeKind> EventEmitter<InputEvent> for InputBaseState<M> {}

impl<M: InputModeKind> Focusable for InputBaseState<M> {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl<M: InputModeKind> InputBaseState<M> {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle().tab_stop(true);
        let window_active = window.is_window_active();
        let on_in = cx.on_focus_in(&focus_handle, window, |this, window, cx| {
            this.focused = true;
            this.window_active = window.is_window_active();
            this.reset_blink(window, cx);
            cx.emit(InputEvent::Focus);
            cx.notify();
        });
        let on_out = cx.on_focus_out(&focus_handle, window, |this, _, _window, cx| {
            this.focused = false;
            this.dragging = false;
            this.stop_blink();
            this.history.flush_group();
            cx.emit(InputEvent::Blur);
            cx.notify();
        });
        let on_active = cx.observe_window_activation(window, |this, window, cx| {
            this.window_active = window.is_window_active();
            if this.window_active && this.focused && !this.disabled {
                this.reset_blink(window, cx);
            } else {
                this.stop_blink();
            }
            cx.notify();
        });
        let role = if M::MULTI_LINE {
            Role::MultilineTextInput
        } else {
            Role::TextInput
        };
        Self {
            _mode: PhantomData,
            focus_handle,
            selection_focus: None,
            text: String::new(),
            value_cache: SharedString::default(),
            placeholder: SharedString::default(),
            anchor: 0,
            head: 0,
            marked_range: None,
            composition_start_snapshot: None,
            tokens: Vec::new(),
            history: UndoHistory::default(),
            masked: false,
            disabled: false,
            read_only: false,
            submit_on_enter: !M::MULTI_LINE,
            min_rows: 1,
            max_rows: if M::MULTI_LINE { Some(6) } else { Some(1) },
            context_menu_enabled: true,
            context_menu_handler: None,
            editor_style: InputEditorStyle::default(),
            editor_paddings: Edges::default(),
            accessibility: InputAccessibility::new(Some(role)),
            preferred_x: None,
            preferred_col: None,
            scroll_offset: Point::default(),
            layout: None,
            dragging: false,
            drag_mode: DragMode::Char,
            drag_origin: 0..0,
            cursor_blink: None,
            blink_visible: true,
            blink_paused_idle: false,
            blink_epoch: 0,
            blink_task: None,
            focused: false,
            window_active,
            _subscriptions: vec![on_in, on_out, on_active],
        }
    }

    pub fn placeholder(mut self, placeholder: impl Into<SharedString>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    pub fn default_value(mut self, value: impl Into<SharedString>) -> Self {
        let raw = value.into();
        let normalized = normalize_paste(raw.as_ref(), M::MULTI_LINE);
        let len = normalized.len();
        self.text = normalized;
        self.value_cache = SharedString::from(self.text.clone());
        self.anchor = len;
        self.head = len;
        self
    }

    pub fn masked(mut self, masked: bool) -> Self {
        self.masked = masked;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    /// Configures row bounds for multi-line auto-growth.
    pub fn auto_grow(mut self, min_rows: usize, max_rows: usize) -> Self {
        let min = min_rows.max(1);
        self.min_rows = min;
        self.max_rows = Some(max_rows.max(min));
        self
    }

    /// Controls whether plain Enter submits (`PressEnter`) instead of inserting a newline.
    pub fn submit_on_enter(mut self, submit: bool) -> Self {
        self.submit_on_enter = submit;
        self
    }

    pub fn undo_group_interval(mut self, interval: Duration) -> Self {
        self.history.set_group_interval(interval);
        self
    }

    pub fn cursor_blink(mut self, policy: CursorBlink) -> Self {
        self.cursor_blink = Some(policy);
        self
    }

    pub fn context_menu(mut self, enabled: bool) -> Self {
        self.context_menu_enabled = enabled;
        self
    }

    pub fn accessibility(mut self, accessibility: InputAccessibility) -> Self {
        self.accessibility = accessibility;
        self
    }

    pub fn editor_style(mut self, style: InputEditorStyle) -> Self {
        self.editor_style = style;
        self
    }

    pub fn is_multi_line(&self) -> bool {
        M::MULTI_LINE
    }

    pub fn value(&self) -> SharedString {
        self.value_cache.clone()
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn placeholder_text(&self) -> &SharedString {
        &self.placeholder
    }

    pub fn presentation(&self) -> InputPresentation<'_> {
        InputPresentation {
            placeholder: &self.placeholder,
            focus_handle: &self.focus_handle,
        }
    }

    pub fn cursor(&self) -> usize {
        self.head
    }

    pub fn selected_range(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    pub fn selection_reversed(&self) -> bool {
        self.head < self.anchor
    }

    pub fn selected_value(&self) -> &str {
        &self.text[self.selected_range()]
    }

    pub fn is_composing(&self) -> bool {
        self.marked_range.is_some()
    }

    pub fn marked_range(&self) -> Option<Range<usize>> {
        self.marked_range.clone()
    }

    pub fn is_masked(&self) -> bool {
        self.masked
    }

    pub fn set_masked(&mut self, masked: bool, cx: &mut Context<Self>) {
        if self.masked != masked {
            self.masked = masked;
            cx.notify();
        }
    }

    pub fn is_disabled(&self) -> bool {
        self.disabled
    }

    pub fn set_disabled(&mut self, disabled: bool, cx: &mut Context<Self>) {
        if self.disabled != disabled {
            self.disabled = disabled;
            if disabled {
                self.dragging = false;
                self.stop_blink();
            }
            cx.notify();
        }
    }

    pub fn is_editable(&self) -> bool {
        !self.disabled && !self.read_only
    }

    pub fn tokens(&self) -> &[InlineTokenSpan] {
        &self.tokens
    }

    pub fn can_undo(&self) -> bool {
        self.history.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    pub fn min_rows(&self) -> usize {
        self.min_rows
    }

    pub fn max_rows(&self) -> Option<usize> {
        self.max_rows
    }

    pub fn scroll_offset(&self) -> Point<Pixels> {
        self.scroll_offset
    }

    pub fn editor_style_ref(&self) -> InputEditorStyle {
        self.editor_style
    }

    pub fn editor_paddings(&self) -> Edges<Pixels> {
        self.editor_paddings
    }

    pub fn accessibility_ref(&self) -> &InputAccessibility {
        &self.accessibility
    }

    pub fn set_editor_style(&mut self, style: InputEditorStyle) {
        self.editor_style = style;
    }

    pub fn set_editor_paddings(&mut self, paddings: Edges<Pixels>) {
        self.editor_paddings = paddings;
    }

    pub fn set_accessibility(&mut self, accessibility: InputAccessibility) {
        self.accessibility = accessibility;
    }

    pub fn on_context_menu(&mut self, handler: ContextMenuCallback) {
        self.context_menu_handler = Some(handler);
    }

    pub fn set_selection_focus(&mut self, handle: Option<FocusHandle>, cx: &mut Context<Self>) {
        self.selection_focus = handle;
        cx.notify();
    }

    pub fn has_selection_focus(&self, window: &Window, _cx: &App) -> bool {
        if self.disabled {
            return false;
        }
        self.focus_handle.is_focused(window)
            || self
                .selection_focus
                .as_ref()
                .is_some_and(|h| h.is_focused(window))
    }

    pub fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.disabled {
            return;
        }
        window.focus(&self.focus_handle, cx);
        self.focused = true;
        self.window_active = window.is_window_active();
        self.reset_blink(window, cx);
        cx.notify();
    }

    pub fn set_placeholder(
        &mut self,
        placeholder: impl Into<SharedString>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let next = placeholder.into();
        if self.placeholder != next {
            self.placeholder = next;
            cx.notify();
        }
    }

    /// Programmatically replaces the field value without emitting [`InputEvent::Change`].
    pub fn set_value(
        &mut self,
        value: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let raw = value.into();
        let next = normalize_paste(raw.as_ref(), M::MULTI_LINE);
        self.marked_range = None;
        self.composition_start_snapshot = None;
        self.tokens.clear();
        self.history.flush_group();
        if self.text != next {
            let before = self.snapshot();
            self.text = next;
            self.sync_value_cache();
            let end = self.text.len();
            self.anchor = end;
            self.head = end;
            let after = self.snapshot();
            let now = cx.background_executor().now();
            self.history.record(before, after, EditKind::Other, now);
            self.clear_vertical_memory();
            self.scroll_caret_into_view();
            window.notify_text_input_changed(&self.focus_handle);
        }
        if self.focused && !self.disabled {
            self.reset_blink(window, cx);
        }
        cx.notify();
    }

    /// Sets the active selection range (in UTF-8 bytes), clamping to valid boundaries and snapping
    /// outside atomic token interiors.
    pub fn set_selected_range(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        let start = floor_char_boundary(&self.text, range.start.min(self.text.len()));
        let end = floor_char_boundary(&self.text, range.end.min(self.text.len()));
        let (anchor, head) = expand_selection(&self.tokens, start, end);
        if self.anchor != anchor || self.head != head {
            self.anchor = anchor;
            self.head = head;
            self.clear_vertical_memory();
            self.scroll_caret_into_view();
            cx.notify();
        }
    }

    /// Replaces the field's atomic inline tokens, validating that `content` matches current text.
    pub fn set_tokens(
        &mut self,
        content: InputContent,
        cx: &mut Context<Self>,
    ) -> Result<(), InlineTokenError> {
        if content.text().as_ref() != self.text.as_str() {
            return Err(InlineTokenError::TextMismatch);
        }
        let next = content.tokens().to_vec();
        if self.tokens == next {
            return Ok(());
        }
        self.tokens = next;
        let (anchor, head) = expand_selection(&self.tokens, self.anchor, self.head);
        self.anchor = anchor;
        self.head = head;
        cx.notify();
        Ok(())
    }

    /// Inserts text at the current selection as a user edit (emits [`InputEvent::Change`]).
    pub fn insert(&mut self, text: impl AsRef<str>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_editable() {
            return;
        }
        let normalized = normalize_paste(text.as_ref(), M::MULTI_LINE);
        let range = self.selected_range();
        self.apply_replacement(range, &normalized, EditKind::Other, window, cx);
    }

    /// Returns the window-space bounding rectangle of UTF-8 byte `range` from the last layout.
    pub fn range_to_bounds(&self, range: &Range<usize>) -> Option<Bounds<Pixels>> {
        self.layout.as_ref()?.range_to_bounds(range)
    }

    /// Whether the caret should currently paint on screen.
    pub fn is_caret_visible(&self, window: &Window, cx: &App) -> bool {
        if self.disabled || !self.focus_handle.is_focused(window) || !window.is_window_active() {
            return false;
        }
        if cx.reduce_motion() || self.effective_blink_policy(cx).is_steady() {
            return true;
        }
        self.blink_visible
    }

    /// True while a background blink timer task is actively running.
    pub fn is_blink_task_running(&self) -> bool {
        self.blink_task.is_some()
    }

    /// True once the blink timer stopped cleanly after reaching `idle_timeout`.
    pub fn is_blink_paused_idle(&self) -> bool {
        self.blink_paused_idle
    }

    fn effective_blink_policy(&self, cx: &App) -> CursorBlink {
        if let Some(policy) = self.cursor_blink {
            return policy;
        }
        let mut policy = cx
            .try_global::<Theme>()
            .map(|t| t.cursor_blink)
            .unwrap_or_default();
        if !policy.is_steady() && policy.idle_timeout.is_none() {
            policy.idle_timeout = Some(DEFAULT_BLINK_IDLE_TIMEOUT);
        }
        policy
    }

    fn stop_blink(&mut self) {
        self.blink_epoch = self.blink_epoch.wrapping_add(1);
        self.blink_task = None;
        self.blink_paused_idle = false;
        self.blink_visible = true;
    }

    pub(crate) fn reset_blink(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.blink_epoch = self.blink_epoch.wrapping_add(1);
        self.blink_visible = true;
        self.blink_paused_idle = false;

        let focused = self.focus_handle.is_focused(window) || self.focused;
        if self.disabled || !focused || !window.is_window_active() || cx.reduce_motion() {
            self.blink_task = None;
            return;
        }
        let policy = self.effective_blink_policy(cx);
        if policy.is_steady() || policy.interval.is_zero() {
            self.blink_task = None;
            return;
        }

        let epoch = self.blink_epoch;
        let interval = policy.interval;
        let idle_timeout = policy.idle_timeout;
        let started_at = cx.background_executor().now();
        self.blink_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(interval).await;
                let now = cx.background_executor().now();
                let idle_reached = idle_timeout
                    .is_some_and(|limit| now.saturating_duration_since(started_at) >= limit);
                let keep_going = this
                    .update(cx, |state, cx| {
                        if state.blink_epoch != epoch || state.disabled || !state.focused {
                            return false;
                        }
                        if idle_reached {
                            let was_hidden = !state.blink_visible;
                            state.blink_visible = true;
                            state.blink_paused_idle = true;
                            state.blink_task = None;
                            if was_hidden {
                                cx.notify();
                            }
                            return false;
                        }
                        state.blink_visible = !state.blink_visible;
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        }));
    }

    fn snapshot(&self) -> HistorySnapshot {
        HistorySnapshot {
            text: self.text.clone(),
            anchor: self.anchor,
            head: self.head,
        }
    }

    fn sync_value_cache(&mut self) {
        self.value_cache = SharedString::from(self.text.clone());
    }

    fn clear_vertical_memory(&mut self) {
        self.preferred_x = None;
        self.preferred_col = None;
    }

    pub(crate) fn set_layout(&mut self, mut layout: TextLayout) {
        let max_x = (layout.content_size.width - layout.viewport_size.width).max(Pixels::ZERO);
        let max_y = (layout.content_size.height - layout.viewport_size.height).max(Pixels::ZERO);
        self.scroll_offset.x = self.scroll_offset.x.clamp(Pixels::ZERO, max_x);
        self.scroll_offset.y = self.scroll_offset.y.clamp(Pixels::ZERO, max_y);
        layout.scroll_offset = self.scroll_offset;
        self.layout = Some(layout);
    }

    pub(crate) fn scroll_caret_into_view(&mut self) {
        let Some(layout) = self.layout.as_mut() else {
            return;
        };
        if layout.text_len != self.text.len() || layout.viewport_size.width <= Pixels::ZERO {
            return;
        }
        let margin = px(CARET_SCROLL_MARGIN_PX); // px: caret visibility margin
        let row_idx = layout.row_index_for_offset(self.head);
        let Some(row) = layout.rows.get(row_idx) else {
            return;
        };
        let caret_x = layout.x_for_offset_in_row(row, self.head);
        let view_w = layout.viewport_size.width;
        let view_h = layout.viewport_size.height;

        if !M::MULTI_LINE {
            if caret_x < self.scroll_offset.x + margin {
                self.scroll_offset.x = (caret_x - margin).max(px(0.)); // px: non-negative scroll
            } else if caret_x + margin > self.scroll_offset.x + view_w {
                self.scroll_offset.x = (caret_x + margin - view_w).max(px(0.)); // px: scroll
            }
            let max_x = (layout.content_size.width + margin - view_w).max(px(0.)); // px: max scroll
            self.scroll_offset.x = self.scroll_offset.x.clamp(px(0.), max_x); // px: scroll clamp
        } else {
            self.scroll_offset.x = px(0.); // px: wrapped text scrolls vertically only
            let caret_top = row.y;
            let caret_bottom = row.y + row.height;
            if caret_top < self.scroll_offset.y {
                self.scroll_offset.y = caret_top.max(px(0.)); // px: non-negative scroll
            } else if caret_bottom > self.scroll_offset.y + view_h {
                self.scroll_offset.y = (caret_bottom - view_h).max(px(0.)); // px: scroll
            }
            let max_y = (layout.content_size.height - view_h).max(px(0.)); // px: max scroll
            self.scroll_offset.y = self.scroll_offset.y.clamp(px(0.), max_y); // px: scroll clamp
        }
        layout.scroll_offset = self.scroll_offset;
    }

    fn apply_replacement(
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
