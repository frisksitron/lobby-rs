//! Single-line (`InputState`) and multi-line (`TextareaState`) text input state implementing
//! GPUI's `EntityInputHandler`, idle-pausing caret blink, mouse selection, undo/redo, clipboard,
//! and atomic `InlineToken` editing.

use std::{marker::PhantomData, ops::Range, rc::Rc, time::Duration};

use gpui::{
    App, Bounds, Context, Edges, EventEmitter, FocusHandle, Focusable, Hsla, Pixels, Point, Role,
    SharedString, Subscription, Task, Window, hsla, px,
};

use crate::ui::theme::{CursorBlink, Theme};

use super::{
    history::{EditKind, HistorySnapshot, UndoHistory},
    layout::TextLayout,
    text::{floor_char_boundary, normalize_paste},
    tokens::{InlineTokenError, InlineTokenSpan, InputContent, expand_selection},
};

/// Default idle timeout after which a focused caret stops blinking so idle inputs wake 0 times.
pub const DEFAULT_BLINK_IDLE_TIMEOUT: Duration = Duration::from_secs(10);

/// Pixels scrolled per mouse wheel line notch in multi-line inputs.
pub(super) const SCROLL_PIXELS_PER_LINE: f32 = 24.;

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
    pub(super) editable: bool,
    pub(super) copyable: bool,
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
pub(super) enum DragMode {
    #[default]
    Char,
    Word,
    Line,
}

/// Unified entity state backing both [`InputState`] and [`TextareaState`].
pub struct InputBaseState<M: InputModeKind> {
    pub(super) _mode: PhantomData<M>,
    pub(super) focus_handle: FocusHandle,
    /// Optional secondary focus handle (e.g., an open context menu) that keeps selection painted.
    pub(super) selection_focus: Option<FocusHandle>,
    pub(super) text: String,
    pub(super) value_cache: SharedString,
    pub(super) placeholder: SharedString,
    /// Byte offset where the current selection began.
    pub(super) anchor: usize,
    /// Byte offset of the active caret end of the selection.
    pub(super) head: usize,
    /// Active IME preedit range in UTF-8 byte offsets.
    pub(super) marked_range: Option<Range<usize>>,
    /// Saved snapshot before IME composition started so commit records one clean undo step.
    pub(super) composition_start_snapshot: Option<HistorySnapshot>,
    pub(super) tokens: Vec<InlineTokenSpan>,
    pub(super) history: UndoHistory,
    pub(super) masked: bool,
    pub(super) disabled: bool,
    pub(super) read_only: bool,
    pub(super) submit_on_enter: bool,
    pub(super) min_rows: usize,
    pub(super) max_rows: Option<usize>,
    pub(super) context_menu_enabled: bool,
    pub(super) context_menu_handler: Option<ContextMenuCallback>,
    pub(super) editor_style: InputEditorStyle,
    pub(super) editor_paddings: Edges<Pixels>,
    pub(super) accessibility: InputAccessibility,
    /// Preserved horizontal position for consecutive Up/Down moves.
    pub(super) preferred_x: Option<Pixels>,
    /// Preserved logical grapheme column when moving vertically before a layout exists.
    pub(super) preferred_col: Option<usize>,
    /// Non-negative content scroll offset.
    pub(super) scroll_offset: Point<Pixels>,
    /// Last painted layout geometry, shared with hit-testing and `range_to_bounds`.
    pub(super) layout: Option<TextLayout>,
    pub(super) dragging: bool,
    pub(super) drag_mode: DragMode,
    pub(super) drag_origin: Range<usize>,
    /// Caret blink policy override; falls back to `Theme::cursor_blink` or idle-pausing default.
    pub(super) cursor_blink: Option<CursorBlink>,
    pub(super) blink_visible: bool,
    pub(super) blink_paused_idle: bool,
    pub(super) blink_epoch: u64,
    pub(super) blink_task: Option<Task<()>>,
    pub(super) focused: bool,
    pub(super) window_active: bool,
    pub(super) _subscriptions: Vec<Subscription>,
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

    pub(super) fn snapshot(&self) -> HistorySnapshot {
        HistorySnapshot {
            text: self.text.clone(),
            anchor: self.anchor,
            head: self.head,
        }
    }

    pub(super) fn sync_value_cache(&mut self) {
        self.value_cache = SharedString::from(self.text.clone());
    }

    pub(super) fn clear_vertical_memory(&mut self) {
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
}
