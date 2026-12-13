//! One-time code (OTP) input state and element built directly on `gpui`.
//!
//! Supports configurable length (default 6), digit or alphanumeric filtering, auto-advance on
//! typing, Backspace/Delete, Left/Right navigation, clipboard paste stripping spaces and dashes,
//! AccessKit `Role::TextInput` metadata, and `.test_support()` snapshots.

use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, App, Context, ElementId, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, ParentElement,
    Refineable as _, RenderOnce, Role, SharedString, StatefulInteractiveElement as _,
    StyleRefinement, Styled, Subscription, Task, Window, div, prelude::FluentBuilder as _,
};

use crate::scale::{CONTROL_RADIUS, u};
use crate::ui::{
    test_probe::{TestSupportExt as _, TestSupportMetaExt as _},
    theme::Theme,
};

/// Default number of cells when constructed via [`OtpState::default_len`].
pub const DEFAULT_OTP_LEN: usize = 6;
/// Default cell size when [`OtpInput`] renders its own built-in cells.
const DEFAULT_CELL_SIZE: f32 = 40.;
const DEFAULT_CELL_GAP: f32 = 6.;
const CARET_HEIGHT: f32 = 18.;
const BLINK_INTERVAL: Duration = Duration::from_millis(530);
const BLINK_IDLE_PAUSE: Duration = Duration::from_secs(10);

/// Events emitted by [`OtpState`] in response to interactive input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OtpEvent {
    Change,
    Complete,
    Focus,
    Blur,
}

/// Which characters [`OtpState`] accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OtpFilter {
    #[default]
    Digits,
    Alphanumeric,
}

impl OtpFilter {
    fn accept(self, ch: char) -> Option<char> {
        match self {
            Self::Digits => normalize_digit(ch),
            Self::Alphanumeric => {
                if let Some(d) = normalize_digit(ch) {
                    Some(d)
                } else if ch.is_ascii_alphanumeric() {
                    Some(ch)
                } else {
                    None
                }
            }
        }
    }
}

fn normalize_digit(ch: char) -> Option<char> {
    if ch.is_ascii_digit() {
        return Some(ch);
    }
    let offset = (ch as u32).checked_sub('０' as u32)?;
    char::from_digit(offset, 10)
}

/// Entity owning an OTP field's characters, active cell cursor, focus handle, and caret blink.
pub struct OtpState {
    len: usize,
    filter: OtpFilter,
    chars: Vec<char>,
    value: SharedString,
    cursor: usize,
    focus_handle: FocusHandle,
    focused: bool,
    window_active: bool,
    blink_visible: bool,
    blink_task: Option<Task<()>>,
    _focus_subs: Vec<Subscription>,
}

impl EventEmitter<OtpEvent> for OtpState {}

impl Focusable for OtpState {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl OtpState {
    pub fn new(len: usize, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let len = len.max(1);
        let focus_handle = cx.focus_handle().tab_stop(true);
        let on_in = cx.on_focus_in(&focus_handle, window, |this, _, cx| {
            this.focused = true;
            this.reset_blink(cx);
            cx.emit(OtpEvent::Focus);
            cx.notify();
        });
        let on_out = cx.on_focus_out(&focus_handle, window, |this, _, _, cx| {
            this.focused = false;
            this.blink_task = None;
            this.blink_visible = false;
            cx.emit(OtpEvent::Blur);
            cx.notify();
        });
        let on_win = cx.observe_window_activation(window, |this, window, cx| {
            this.window_active = window.is_window_active();
            if this.window_active && this.focused {
                this.reset_blink(cx);
            } else {
                this.blink_task = None;
                this.blink_visible = this.focused;
            }
            cx.notify();
        });
        let window_active = window.is_window_active();
        Self {
            len,
            filter: OtpFilter::Digits,
            chars: Vec::with_capacity(len),
            value: SharedString::default(),
            cursor: 0,
            focus_handle,
            focused: false,
            window_active,
            blink_visible: true,
            blink_task: None,
            _focus_subs: vec![on_in, on_out, on_win],
        }
    }

    pub fn default_len(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::new(DEFAULT_OTP_LEN, window, cx)
    }

    pub fn filter(mut self, filter: OtpFilter) -> Self {
        self.filter = filter;
        self
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.chars.is_empty()
    }

    pub fn value(&self) -> &str {
        self.value.as_ref()
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn cursor_visible(&self, cx: &App) -> bool {
        cx.reduce_motion() || self.blink_visible
    }

    pub fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
        self.reset_blink(cx);
    }

    /// Programmatically replaces the value without emitting interactive [`OtpEvent`]s.
    pub fn set_value(
        &mut self,
        value: impl Into<SharedString>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let raw = value.into();
        let filtered: Vec<char> = raw
            .chars()
            .filter_map(|c| self.filter.accept(c))
            .take(self.len)
            .collect();
        self.chars = filtered;
        self.sync_value();
        self.cursor = self.chars.len().min(self.len.saturating_sub(1));
        if self.focused {
            self.reset_blink(cx);
        }
        cx.notify();
    }

    /// Inserts or replaces a single character at the cursor, advancing to the next cell.
    /// Returns `true` when the code reaches full length.
    pub fn insert_char(&mut self, ch: char, _window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(accepted) = self.filter.accept(ch) else {
            return false;
        };
        if self.cursor < self.chars.len() {
            self.chars[self.cursor] = accepted;
        } else if self.chars.len() < self.len {
            self.chars.push(accepted);
        } else if let Some(last) = self.chars.last_mut() {
            *last = accepted;
        }
        self.cursor = (self.cursor + 1).min(self.len.saturating_sub(1));
        self.sync_value();
        self.reset_blink(cx);
        cx.emit(OtpEvent::Change);
        let complete = self.chars.len() == self.len;
        if complete {
            cx.emit(OtpEvent::Complete);
        }
        cx.notify();
        complete
    }

    /// Clears the active cell or steps back one cell and clears it.
    pub fn backspace(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> bool {
        let changed = if self.cursor < self.chars.len() {
            self.chars.remove(self.cursor);
            if self.cursor > 0 && self.cursor >= self.chars.len() {
                self.cursor = self.chars.len();
            }
            true
        } else if self.cursor > 0 && !self.chars.is_empty() {
            let remove_at = (self.cursor - 1).min(self.chars.len() - 1);
            self.chars.remove(remove_at);
            self.cursor = remove_at;
            true
        } else {
            false
        };
        if changed {
            self.sync_value();
            self.reset_blink(cx);
            cx.emit(OtpEvent::Change);
            cx.notify();
        }
        changed
    }

    /// Removes the character at the current cursor cell without moving backward.
    pub fn delete(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.cursor >= self.chars.len() {
            return false;
        }
        self.chars.remove(self.cursor);
        self.sync_value();
        self.reset_blink(cx);
        cx.emit(OtpEvent::Change);
        cx.notify();
        true
    }

    pub fn move_left(&mut self, cx: &mut Context<Self>) {
        if self.cursor > 0 {
            self.cursor -= 1;
            self.reset_blink(cx);
            cx.notify();
        }
    }

    pub fn move_right(&mut self, cx: &mut Context<Self>) {
        let limit = self.chars.len().min(self.len.saturating_sub(1));
        if self.cursor < limit {
            self.cursor += 1;
            self.reset_blink(cx);
            cx.notify();
        }
    }

    pub fn set_cursor(&mut self, index: usize, cx: &mut Context<Self>) {
        let limit = self.chars.len().min(self.len.saturating_sub(1));
        let next = index.min(limit);
        if self.cursor != next {
            self.cursor = next;
            self.reset_blink(cx);
            cx.notify();
        }
    }

    /// Pastes text into the OTP field, stripping spaces and dashes and filtering invalid chars.
    /// Returns `true` when the pasted code reaches full length.
    pub fn paste(&mut self, text: &str, _window: &mut Window, cx: &mut Context<Self>) -> bool {
        let filtered: Vec<char> = text
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '-')
            .filter_map(|c| self.filter.accept(c))
            .take(self.len)
            .collect();
        if filtered.is_empty() {
            return false;
        }
        self.chars = filtered;
        self.sync_value();
        self.cursor = self.chars.len().min(self.len.saturating_sub(1));
        self.reset_blink(cx);
        cx.emit(OtpEvent::Change);
        let complete = self.chars.len() == self.len;
        if complete {
            cx.emit(OtpEvent::Complete);
        }
        cx.notify();
        complete
    }

    fn sync_value(&mut self) {
        let s: String = self.chars.iter().collect();
        self.value = SharedString::from(s);
    }

    fn reset_blink(&mut self, cx: &mut Context<Self>) {
        self.blink_visible = true;
        if !self.focused || !self.window_active || cx.reduce_motion() {
            self.blink_task = None;
            return;
        }
        let started = cx.background_executor().now();
        self.blink_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BLINK_INTERVAL).await;
                let now = cx.background_executor().now();
                let idle = now.saturating_duration_since(started) >= BLINK_IDLE_PAUSE;
                let keep_going = this
                    .update(cx, |state, cx| {
                        if !state.focused || !state.window_active {
                            state.blink_task = None;
                            return false;
                        }
                        if idle {
                            state.blink_visible = true;
                            state.blink_task = None;
                            cx.notify();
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
}

type CompleteHandler = Rc<dyn Fn(SharedString, &mut Window, &mut App)>;

/// Keyboard, clipboard, and AccessKit host for an [`OtpState`].
///
/// Pass custom cell markup via `.child(...)` (as Lobby's Magic Code screen does) or leave children
/// empty to render default styled cells.
#[derive(IntoElement)]
pub struct OtpInput {
    id: ElementId,
    state: Entity<OtpState>,
    disabled: bool,
    accessibility_label: SharedString,
    on_complete: Option<CompleteHandler>,
    style: StyleRefinement,
    children: Vec<AnyElement>,
}

impl OtpInput {
    pub fn new(state: &Entity<OtpState>) -> Self {
        Self {
            id: ElementId::Name("otp-input".into()),
            state: state.clone(),
            disabled: false,
            accessibility_label: "One-time code".into(),
            on_complete: None,
            style: StyleRefinement::default(),
            children: Vec::new(),
        }
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = id.into();
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.accessibility_label = label.into();
        self
    }

    pub fn on_complete(
        mut self,
        handler: impl Fn(SharedString, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_complete = Some(Rc::new(handler));
        self
    }
}

impl Styled for OtpInput {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl ParentElement for OtpInput {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for OtpInput {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state_ref = self.state.read(cx);
        let focus = state_ref.focus_handle(cx);
        let value: SharedString = state_ref.value.clone();
        let len = state_ref.len();
        let cursor = state_ref.cursor();
        let blink = state_ref.cursor_visible(cx);
        let chars: Vec<char> = state_ref.chars.clone();
        let focused = focus.is_focused(window) && !self.disabled;
        let disabled = self.disabled;

        let content: Vec<AnyElement> = if self.children.is_empty() {
            let theme = cx.try_global::<Theme>().cloned().unwrap_or_default();
            let cell_bg = if disabled {
                theme.disabled_surface
            } else {
                theme.input_background()
            };
            let border_rest = theme.input;
            let border_focus = theme.ring;
            let fg = if disabled {
                theme.disabled_foreground
            } else {
                theme.foreground
            };
            let cell_radius = u(CONTROL_RADIUS);
            let cells = (0..len).map(|ix| {
                let ch = chars.get(ix).copied();
                let is_active = focused && ix == cursor;
                let state_click = self.state.clone();
                div()
                    .id(("otp-cell", ix))
                    .size(u(DEFAULT_CELL_SIZE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(cell_radius)
                    .border_1()
                    .border_color(if is_active { border_focus } else { border_rest })
                    .bg(cell_bg)
                    .text_color(fg)
                    .text_xl()
                    .font_weight(FontWeight::MEDIUM)
                    .when(!disabled, |d| {
                        d.on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            state_click.update(cx, |st, cx| {
                                st.focus(window, cx);
                                st.set_cursor(ix, cx);
                            });
                        })
                    })
                    .map(|d| match ch {
                        Some(c) => d.child(c.to_string()),
                        None => d.when(is_active && blink, |d| {
                            d.child(
                                div()
                                    .h(u(CARET_HEIGHT))
                                    .w_0()
                                    .border_l_2()
                                    .border_color(border_focus),
                            )
                        }),
                    })
                    .into_any_element()
            });
            vec![
                div()
                    .flex()
                    .items_center()
                    .gap(u(DEFAULT_CELL_GAP))
                    .children(cells)
                    .into_any_element(),
            ]
        } else {
            self.children
        };

        let state_keys = self.state.clone();
        let on_complete = self.on_complete;
        let mut root = div()
            .id(self.id)
            .test_support()
            .test_focus(&focus)
            .test_disabled(disabled)
            .role(Role::TextInput)
            .aria_label(self.accessibility_label)
            .aria_value(value)
            .track_focus(&focus)
            .tab_stop(!disabled)
            .when(!disabled, |d| {
                d.on_key_down(move |ev: &KeyDownEvent, window, cx| {
                    let ks = &ev.keystroke;
                    let mods = ks.modifiers;
                    if ks.key == "v" && mods.secondary(cx) {
                        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                            let completed =
                                state_keys.update(cx, |st, cx| st.paste(&text, window, cx));
                            if completed && let Some(cb) = &on_complete {
                                let code = state_keys.read(cx).value.clone();
                                cb(code, window, cx);
                            }
                            window.prevent_default();
                            cx.stop_propagation();
                        }
                        return;
                    }
                    if mods.control || mods.alt || mods.platform {
                        return;
                    }
                    match ks.key.as_str() {
                        "backspace" => {
                            state_keys.update(cx, |st, cx| {
                                st.backspace(window, cx);
                            });
                            cx.stop_propagation();
                        }
                        "delete" => {
                            state_keys.update(cx, |st, cx| {
                                st.delete(window, cx);
                            });
                            cx.stop_propagation();
                        }
                        "left" => {
                            state_keys.update(cx, |st, cx| st.move_left(cx));
                            cx.stop_propagation();
                        }
                        "right" => {
                            state_keys.update(cx, |st, cx| st.move_right(cx));
                            cx.stop_propagation();
                        }
                        _ => {
                            let ch = ks
                                .key_char
                                .as_deref()
                                .and_then(|s| {
                                    let mut it = s.chars();
                                    it.next().filter(|_| it.next().is_none())
                                })
                                .or_else(|| {
                                    let mut it = ks.key.chars();
                                    it.next().filter(|_| it.next().is_none())
                                });
                            if let Some(c) = ch {
                                let completed =
                                    state_keys.update(cx, |st, cx| st.insert_char(c, window, cx));
                                if completed && let Some(cb) = &on_complete {
                                    let code = state_keys.read(cx).value.clone();
                                    cb(code, window, cx);
                                }
                                cx.stop_propagation();
                            }
                        }
                    }
                })
            })
            .children(content);
        root.style().refine(&self.style);
        root
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::test_probe::{Probe, TestWindowExt as _};
    use gpui::{AppContext as _, ClipboardItem, Render, TestAppContext};
    use std::cell::RefCell;

    struct OtpFixture {
        state: Entity<OtpState>,
        events: Rc<RefCell<Vec<OtpEvent>>>,
        completed: Rc<RefCell<Vec<SharedString>>>,
        _sub: Subscription,
    }

    impl Render for OtpFixture {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let completed = self.completed.clone();
            div().size_full().child(
                OtpInput::new(&self.state)
                    .id("magic-code")
                    .accessibility_label("Magic Code")
                    .on_complete(move |code, _, _| {
                        completed.borrow_mut().push(code);
                    }),
            )
        }
    }

    fn open_fixture(cx: &mut TestAppContext) -> (Entity<OtpFixture>, gpui::VisualTestContext) {
        let (view, visual, _) = Probe::render(cx, |window, cx| {
            let state = cx.new(|cx| OtpState::default_len(window, cx));
            let events = Rc::new(RefCell::new(Vec::new()));
            let events_sub = events.clone();
            let sub = cx.subscribe(&state, move |_, _, ev: &OtpEvent, _| {
                events_sub.borrow_mut().push(*ev);
            });
            OtpFixture {
                state,
                events,
                completed: Rc::new(RefCell::new(Vec::new())),
                _sub: sub,
            }
        });
        (view, visual)
    }

    #[gpui::test]
    fn typing_backspace_navigation_and_completion(cx: &mut TestAppContext) {
        let (view, mut visual) = open_fixture(cx);
        let state = view.read_with(&visual, |v, _| v.state.clone());

        visual.update(|window, cx| {
            state.update(cx, |st, cx| st.focus(window, cx));
            window.render_frame(cx);
            window.input("12x3", cx);
        });
        assert_eq!(state.read_with(&visual, |s, _| s.value().to_owned()), "123");
        assert_eq!(state.read_with(&visual, |s, _| s.cursor()), 3);

        // Backspace steps back and clears the last digit.
        visual.update(|window, cx| {
            window.press("backspace", cx);
        });
        assert_eq!(state.read_with(&visual, |s, _| s.value().to_owned()), "12");
        assert_eq!(state.read_with(&visual, |s, _| s.cursor()), 2);

        // Left arrow moves to index 1 and typing replaces cell 1.
        visual.update(|window, cx| {
            window.press("left", cx);
            window.input("9", cx);
            window.press("right", cx);
            window.input("3456", cx);
        });
        assert_eq!(
            state.read_with(&visual, |s, _| s.value().to_owned()),
            "193456"
        );

        let completed = view.read_with(&visual, |v, _| v.completed.borrow().clone());
        assert_eq!(completed, vec![SharedString::from("193456")]);

        let events = view.read_with(&visual, |v, _| v.events.borrow().clone());
        assert!(events.contains(&OtpEvent::Complete));

        // Verify AccessKit role, label, and value via Probe.
        let probe = Probe::capture(&mut visual);
        let node = probe.assert_role_label("TextInput", "Magic Code");
        assert_eq!(node.value.as_deref(), Some("193456"));
        let snap = probe.snapshot("magic-code").expect("otp snapshot");
        assert_eq!(snap.role(), Some(Role::TextInput));
        assert_eq!(snap.value(), Some("193456"));
    }

    #[gpui::test]
    fn paste_strips_dashes_and_spaces_and_completes(cx: &mut TestAppContext) {
        let (view, mut visual) = open_fixture(cx);
        let state = view.read_with(&visual, |v, _| v.state.clone());

        visual.update(|window, cx| {
            state.update(cx, |st, cx| st.focus(window, cx));
            cx.write_to_clipboard(ClipboardItem::new_string("123-456".into()));
            window.render_frame(cx);
            #[cfg(target_os = "macos")]
            window.press("cmd-v", cx);
            #[cfg(not(target_os = "macos"))]
            window.press("ctrl-v", cx);
        });

        assert_eq!(
            state.read_with(&visual, |s, _| s.value().to_owned()),
            "123456"
        );
        let completed = view.read_with(&visual, |v, _| v.completed.borrow().clone());
        assert_eq!(completed, vec![SharedString::from("123456")]);
    }
}
