//! Self-owned single-line and multi-line text inputs built directly on `gpui::EntityInputHandler`
//! with scoped keybindings, grapheme/word navigation, mouse & drag selection, undo/redo pause
//! coalescing, OS IME marked-text composition, idle-pausing caret blink, and atomic `InlineToken`
//! chips.

mod element;
mod history;
mod layout;
mod state;
mod text;
mod tokens;

use gpui::{App, Global, KeyBinding, actions};

pub use element::{Input, InputBase, Textarea, TokenRenderer};
pub use history::DEFAULT_UNDO_GROUP_INTERVAL;
pub use state::{
    ContextMenuCallback, DEFAULT_BLINK_IDLE_TIMEOUT, InputAccessibility, InputBaseState,
    InputContextMenuCapabilities, InputEditorStyle, InputEvent, InputModeKind, InputPresentation,
    InputState, MultiLine, SingleLine, TextareaState,
};
pub use tokens::{
    InlineToken, InlineTokenContext, InlineTokenError, InlineTokenSpan, InputContent,
};

/// Scoped key context attached to every text input so editing shortcuts never collide with
/// app-wide shortcuts.
pub const TEXT_INPUT_CONTEXT: &str = "TextInput";

actions!(
    text_input,
    [
        Backspace,
        Delete,
        DeleteWordLeft,
        DeleteWordRight,
        Left,
        Right,
        Up,
        Down,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        WordLeft,
        WordRight,
        SelectWordLeft,
        SelectWordRight,
        Home,
        End,
        SelectHome,
        SelectEnd,
        MoveToStart,
        MoveToEnd,
        SelectAll,
        Copy,
        Cut,
        Paste,
        Undo,
        Redo,
        Enter,
        ShiftEnter,
        SecondaryEnter,
        Cancel,
    ]
);

/// Compatibility alias matching callers that intercept `Up` by its previous name.
pub type MoveUp = Up;

struct InputKeybindingsInstalled;

impl Global for InputKeybindingsInstalled {}

/// Registers all text-input keybindings scoped to [`TEXT_INPUT_CONTEXT`]. Idempotent.
pub fn init(cx: &mut App) {
    if cx.try_global::<InputKeybindingsInstalled>().is_some() {
        return;
    }
    cx.set_global(InputKeybindingsInstalled);

    let ctx = Some(TEXT_INPUT_CONTEXT);
    let mut bindings = vec![
        KeyBinding::new("backspace", Backspace, ctx),
        KeyBinding::new("shift-backspace", Backspace, ctx),
        KeyBinding::new("delete", Delete, ctx),
        KeyBinding::new("left", Left, ctx),
        KeyBinding::new("right", Right, ctx),
        KeyBinding::new("up", Up, ctx),
        KeyBinding::new("down", Down, ctx),
        KeyBinding::new("shift-left", SelectLeft, ctx),
        KeyBinding::new("shift-right", SelectRight, ctx),
        KeyBinding::new("shift-up", SelectUp, ctx),
        KeyBinding::new("shift-down", SelectDown, ctx),
        KeyBinding::new("home", Home, ctx),
        KeyBinding::new("end", End, ctx),
        KeyBinding::new("shift-home", SelectHome, ctx),
        KeyBinding::new("shift-end", SelectEnd, ctx),
        KeyBinding::new("enter", Enter, ctx),
        KeyBinding::new("shift-enter", ShiftEnter, ctx),
    ];

    #[cfg(target_os = "macos")]
    bindings.extend([
        KeyBinding::new("alt-left", WordLeft, ctx),
        KeyBinding::new("alt-right", WordRight, ctx),
        KeyBinding::new("alt-shift-left", SelectWordLeft, ctx),
        KeyBinding::new("alt-shift-right", SelectWordRight, ctx),
        KeyBinding::new("cmd-left", Home, ctx),
        KeyBinding::new("cmd-right", End, ctx),
        KeyBinding::new("cmd-shift-left", SelectHome, ctx),
        KeyBinding::new("cmd-shift-right", SelectEnd, ctx),
        KeyBinding::new("cmd-up", MoveToStart, ctx),
        KeyBinding::new("cmd-down", MoveToEnd, ctx),
        KeyBinding::new("alt-backspace", DeleteWordLeft, ctx),
        KeyBinding::new("alt-delete", DeleteWordRight, ctx),
        KeyBinding::new("cmd-a", SelectAll, ctx),
        KeyBinding::new("cmd-c", Copy, ctx),
        KeyBinding::new("cmd-x", Cut, ctx),
        KeyBinding::new("cmd-v", Paste, ctx),
        KeyBinding::new("cmd-z", Undo, ctx),
        KeyBinding::new("cmd-shift-z", Redo, ctx),
        KeyBinding::new("cmd-enter", SecondaryEnter, ctx),
    ]);

    #[cfg(not(target_os = "macos"))]
    bindings.extend([
        KeyBinding::new("ctrl-left", WordLeft, ctx),
        KeyBinding::new("ctrl-right", WordRight, ctx),
        KeyBinding::new("ctrl-shift-left", SelectWordLeft, ctx),
        KeyBinding::new("ctrl-shift-right", SelectWordRight, ctx),
        KeyBinding::new("alt-left", WordLeft, ctx),
        KeyBinding::new("alt-right", WordRight, ctx),
        KeyBinding::new("alt-shift-left", SelectWordLeft, ctx),
        KeyBinding::new("alt-shift-right", SelectWordRight, ctx),
        KeyBinding::new("ctrl-home", MoveToStart, ctx),
        KeyBinding::new("ctrl-end", MoveToEnd, ctx),
        KeyBinding::new("ctrl-backspace", DeleteWordLeft, ctx),
        KeyBinding::new("ctrl-delete", DeleteWordRight, ctx),
        KeyBinding::new("ctrl-a", SelectAll, ctx),
        KeyBinding::new("ctrl-c", Copy, ctx),
        KeyBinding::new("ctrl-x", Cut, ctx),
        KeyBinding::new("ctrl-v", Paste, ctx),
        KeyBinding::new("ctrl-z", Undo, ctx),
        KeyBinding::new("ctrl-shift-z", Redo, ctx),
        KeyBinding::new("ctrl-y", Redo, ctx),
        KeyBinding::new("ctrl-enter", SecondaryEnter, ctx),
    ]);

    cx.bind_keys(bindings);
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc, time::Duration};

    use gpui::{
        AppContext as _, ClipboardItem, Context, Entity, EntityInputHandler as _, IntoElement,
        Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _,
        PlatformInput, Render, Role, SharedString, Styled as _, Subscription, TestAppContext,
        VisualTestContext, Window, div, point, px,
    };

    use crate::ui::{
        test_probe::{Probe, TestWindowExt as _},
        theme::CursorBlink,
    };

    use super::*;

    struct SingleFixture {
        state: Entity<InputState>,
        events: Rc<RefCell<Vec<InputEvent>>>,
        _sub: Subscription,
    }

    impl Render for SingleFixture {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div().size_full().p(px(12.)).child(
                Input::new(&self.state)
                    .id("single-field")
                    .accessibility_label("Email")
                    .w(px(260.))
                    .h(px(32.)),
            )
        }
    }

    struct MultiFixture {
        state: Entity<TextareaState>,
        events: Rc<RefCell<Vec<InputEvent>>>,
        _sub: Subscription,
    }

    impl Render for MultiFixture {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div().size_full().p(px(12.)).child(
                Textarea::new(&self.state)
                    .id("multi-field")
                    .accessibility_label("Message")
                    .w(px(300.))
                    .token(|ctx, _, _| {
                        div()
                            .w(px(22.))
                            .h(px(20.))
                            .child(ctx.token().label().clone())
                    }),
            )
        }
    }

    fn open_single(
        cx: &mut TestAppContext,
        configure: impl FnOnce(InputState) -> InputState + 'static,
    ) -> (Entity<SingleFixture>, VisualTestContext) {
        cx.update(init);
        let (view, visual, _) = Probe::render(cx, |window, cx| {
            let state = cx.new(|cx| configure(InputState::new(window, cx)));
            let events = Rc::new(RefCell::new(Vec::new()));
            let ev_sink = events.clone();
            let sub = cx.subscribe(&state, move |_, _, ev: &InputEvent, _| {
                ev_sink.borrow_mut().push(*ev);
            });
            SingleFixture {
                state,
                events,
                _sub: sub,
            }
        });
        (view, visual)
    }

    fn open_multi(
        cx: &mut TestAppContext,
        configure: impl FnOnce(TextareaState) -> TextareaState + 'static,
    ) -> (Entity<MultiFixture>, VisualTestContext) {
        cx.update(init);
        let (view, visual, _) = Probe::render(cx, |window, cx| {
            let state = cx.new(|cx| configure(TextareaState::new(window, cx)));
            let events = Rc::new(RefCell::new(Vec::new()));
            let ev_sink = events.clone();
            let sub = cx.subscribe(&state, move |_, _, ev: &InputEvent, _| {
                ev_sink.borrow_mut().push(*ev);
            });
            MultiFixture {
                state,
                events,
                _sub: sub,
            }
        });
        (view, visual)
    }

    #[gpui::test]
    fn typing_grapheme_word_nav_and_home_end(cx: &mut TestAppContext) {
        let (view, mut visual) = open_single(cx, |s| s.placeholder("Enter text"));
        let state = view.read_with(&visual, |v, _| v.state.clone());

        visual.update(|window, cx| {
            window.click("single-field", cx);
            window.input("hello 世界 😀!", cx);
        });
        assert_eq!(
            state.read_with(&visual, |s, _| s.value()),
            SharedString::from("hello 世界 😀!")
        );

        // Grapheme left steps across `!` then whole 4-byte emoji in one press.
        visual.update(|window, cx| {
            window.press("left", cx);
            window.press("left", cx);
        });
        let expected_before_emoji = "hello 世界 ".len();
        assert_eq!(
            state.read_with(&visual, |s, _| s.cursor()),
            expected_before_emoji
        );

        // Word-left skips back to start of CJK word, then start of "hello".
        let word_left = if cfg!(target_os = "macos") {
            "alt-left"
        } else {
            "ctrl-left"
        };
        visual.update(|window, cx| {
            window.press(word_left, cx);
        });
        assert_eq!(state.read_with(&visual, |s, _| s.cursor()), "hello ".len());

        // Home and End jump to line boundaries; Shift+Home selects to start.
        visual.update(|window, cx| {
            window.press("end", cx);
        });
        assert_eq!(
            state.read_with(&visual, |s, _| s.cursor()),
            "hello 世界 😀!".len()
        );
        visual.update(|window, cx| {
            window.press("shift-home", cx);
        });
        assert_eq!(
            state.read_with(&visual, |s, _| s.selected_value().to_owned()),
            "hello 世界 😀!"
        );
    }

    #[gpui::test]
    fn multiline_up_down_preserves_preferred_column(cx: &mut TestAppContext) {
        let (view, mut visual) = open_multi(cx, |s| {
            s.auto_grow(1, 6)
                .default_value("abcdefghij\nxy\n0123456789")
        });
        let state = view.read_with(&visual, |v, _| v.state.clone());

        visual.update(|window, cx| {
            state.update(cx, |s, cx| {
                s.focus(window, cx);
                s.set_selected_range(7..7, cx);
            });
            window.render_frame(cx);
            // Down to short line "xy" clamps to end of "xy".
            window.press("down", cx);
        });
        assert_eq!(
            state.read_with(&visual, |s, _| s.cursor()),
            "abcdefghij\nxy".len()
        );

        // Down again restores column ~7 on "0123456789".
        visual.update(|window, cx| {
            window.press("down", cx);
        });
        let line3_start = "abcdefghij\nxy\n".len();
        let caret = state.read_with(&visual, |s, _| s.cursor());
        assert!(
            (line3_start + 5..=line3_start + 9).contains(&caret),
            "expected caret near col 7 on line 3, got offset {caret} (line3 starts at {line3_start})"
        );
    }

    #[gpui::test]
    fn mouse_click_double_click_triple_click_and_drag_selection(cx: &mut TestAppContext) {
        let (view, mut visual) = open_multi(cx, |s| {
            s.auto_grow(1, 6)
                .default_value("alpha beta gamma\nsecond line")
        });
        let state = view.read_with(&visual, |v, _| v.state.clone());

        visual.update(|window, cx| {
            window.render_frame(cx);
        });

        // Locate "beta" bounds from the real layout.
        let beta_start = "alpha ".len();
        let beta_end = "alpha beta".len();
        let beta_bounds = state
            .read_with(&visual, |s, _| s.range_to_bounds(&(beta_start..beta_end)))
            .expect("beta bounds");
        let alpha_start_bounds = state
            .read_with(&visual, |s, _| s.range_to_bounds(&(0..1)))
            .expect("alpha start bounds");

        // Double-click inside "beta" selects the whole word.
        let beta_mid = beta_bounds.center();
        visual.update(|window, cx| {
            window.dispatch_event(
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: beta_mid,
                    pressed_button: None,
                    modifiers: Modifiers::default(),
                }),
                cx,
            );
            window.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Left,
                    position: beta_mid,
                    modifiers: Modifiers::default(),
                    click_count: 2,
                    first_mouse: false,
                }),
                cx,
            );
            window.dispatch_event(
                PlatformInput::MouseUp(MouseUpEvent {
                    button: MouseButton::Left,
                    position: beta_mid,
                    modifiers: Modifiers::default(),
                    click_count: 2,
                }),
                cx,
            );
            window.render_frame(cx);
        });
        assert_eq!(
            state.read_with(&visual, |s, _| s.selected_value().to_owned()),
            "beta"
        );

        // Triple-click selects the entire first line including newline.
        visual.update(|window, cx| {
            window.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Left,
                    position: beta_mid,
                    modifiers: Modifiers::default(),
                    click_count: 3,
                    first_mouse: false,
                }),
                cx,
            );
            window.dispatch_event(
                PlatformInput::MouseUp(MouseUpEvent {
                    button: MouseButton::Left,
                    position: beta_mid,
                    modifiers: Modifiers::default(),
                    click_count: 3,
                }),
                cx,
            );
            window.render_frame(cx);
        });
        assert_eq!(
            state.read_with(&visual, |s, _| s.selected_value().to_owned()),
            "alpha beta gamma\n"
        );

        // Drag from start of "alpha" to right edge of "beta" selects "alpha beta".
        let drag_start = point(alpha_start_bounds.left(), alpha_start_bounds.center().y);
        let drag_end = point(beta_bounds.right(), beta_bounds.center().y);
        visual.update(|window, cx| {
            window.dispatch_event(
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: drag_start,
                    pressed_button: None,
                    modifiers: Modifiers::default(),
                }),
                cx,
            );
            window.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Left,
                    position: drag_start,
                    modifiers: Modifiers::default(),
                    click_count: 1,
                    first_mouse: false,
                }),
                cx,
            );
            window.dispatch_event(
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: drag_end,
                    pressed_button: Some(MouseButton::Left),
                    modifiers: Modifiers::default(),
                }),
                cx,
            );
            window.dispatch_event(
                PlatformInput::MouseUp(MouseUpEvent {
                    button: MouseButton::Left,
                    position: drag_end,
                    modifiers: Modifiers::default(),
                    click_count: 1,
                }),
                cx,
            );
            window.render_frame(cx);
        });
        assert_eq!(
            state.read_with(&visual, |s, _| s.selected_value().to_owned()),
            "alpha beta"
        );
    }

    #[gpui::test]
    fn undo_redo_coalesces_typing_and_splits_on_pause(cx: &mut TestAppContext) {
        let (view, mut visual) =
            open_single(cx, |s| s.undo_group_interval(Duration::from_millis(500)));
        let state = view.read_with(&visual, |v, _| v.state.clone());

        visual.update(|window, cx| {
            window.click("single-field", cx);
            window.input("hi", cx);
        });
        assert_eq!(state.read_with(&visual, |s, _| s.value()), "hi");

        // Advance past the 500 ms pause threshold so the next typing starts a new undo group.
        cx.executor().advance_clock(Duration::from_millis(650));

        visual.update(|window, cx| {
            window.input(" there", cx);
        });
        assert_eq!(state.read_with(&visual, |s, _| s.value()), "hi there");

        let undo_key = if cfg!(target_os = "macos") {
            "cmd-z"
        } else {
            "ctrl-z"
        };
        let redo_key = if cfg!(target_os = "macos") {
            "cmd-shift-z"
        } else {
            "ctrl-shift-z"
        };

        visual.update(|window, cx| window.press(undo_key, cx));
        assert_eq!(state.read_with(&visual, |s, _| s.value()), "hi");

        visual.update(|window, cx| window.press(undo_key, cx));
        assert_eq!(state.read_with(&visual, |s, _| s.value()), "");

        visual.update(|window, cx| window.press(redo_key, cx));
        assert_eq!(state.read_with(&visual, |s, _| s.value()), "hi");

        visual.update(|window, cx| window.press(redo_key, cx));
        assert_eq!(state.read_with(&visual, |s, _| s.value()), "hi there");
    }

    #[gpui::test]
    fn ime_marked_text_composition_and_commit(cx: &mut TestAppContext) {
        let (view, mut visual) = open_single(cx, |s| s.default_value("a😀"));
        let state = view.read_with(&visual, |v, _| v.state.clone());

        visual.update(|window, cx| {
            state.update(cx, |s, cx| {
                s.focus(window, cx);
                // Begin IME preedit at end ("a😀" is 3 UTF-16 code units).
                s.replace_and_mark_text_in_range(None, "にほん", None, window, cx);
                assert!(s.is_composing());
                assert_eq!(s.marked_text_range(window, cx), Some(3..6));
                assert_eq!(s.value(), "a😀にほん");

                // Commit replaces the marked range with kanji.
                s.replace_text_in_range(None, "日本", window, cx);
                assert!(!s.is_composing());
                assert_eq!(s.marked_text_range(window, cx), None);
                assert_eq!(s.value(), "a😀日本");

                // Second composition cancelled via `unmark_text` keeps text and clears mark.
                s.replace_and_mark_text_in_range(None, "ご", Some(0..1), window, cx);
                assert!(s.is_composing());
                assert_eq!(s.marked_text_range(window, cx), Some(5..6));
                s.unmark_text(window, cx);
                assert!(!s.is_composing());
                assert_eq!(s.value(), "a😀日本ご");
            });
        });

        // Undo reverts the composed chunk cleanly as one step.
        visual.update(|window, cx| {
            state.update(cx, |s, cx| s.undo(window, cx));
        });
        assert_eq!(state.read_with(&visual, |s, _| s.value()), "a😀日本");
    }

    #[gpui::test]
    fn atomic_inline_token_jump_backspace_and_copy(cx: &mut TestAppContext) {
        let (view, mut visual) =
            open_multi(cx, |s| s.auto_grow(1, 6).default_value("hi :pepega: yo"));
        let state = view.read_with(&visual, |v, _| v.state.clone());

        visual.update(|window, cx| {
            state.update(cx, |s, cx| {
                let content = InputContent::new("hi :pepega: yo")
                    .with_token(3..11, InlineToken::new("id1", ":pepega:"))
                    .unwrap();
                s.set_tokens(content, cx).unwrap();
                s.focus(window, cx);
                s.set_selected_range(3..3, cx);
            });
            window.render_frame(cx);
        });

        // Right arrow jumps atomically across `:pepega:` (3 -> 11).
        visual.update(|window, cx| window.press("right", cx));
        assert_eq!(state.read_with(&visual, |s, _| s.cursor()), 11);

        // Left arrow jumps atomically back across `:pepega:` (11 -> 3).
        visual.update(|window, cx| window.press("left", cx));
        assert_eq!(state.read_with(&visual, |s, _| s.cursor()), 3);

        // Shift+Right selects the entire token, and Copy serializes its raw text `:pepega:`.
        let copy_key = if cfg!(target_os = "macos") {
            "cmd-c"
        } else {
            "ctrl-c"
        };
        visual.update(|window, cx| {
            window.press("shift-right", cx);
            window.press(copy_key, cx);
        });
        assert_eq!(state.read_with(&visual, |s, _| s.selected_range()), 3..11);
        let copied = visual.update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text()));
        assert_eq!(copied.as_deref(), Some(":pepega:"));

        // Place caret at token end (11) and press Backspace once -> deletes entire `:pepega:`.
        visual.update(|window, cx| {
            state.update(cx, |s, cx| s.set_selected_range(11..11, cx));
            window.press("backspace", cx);
        });
        assert_eq!(state.read_with(&visual, |s, _| s.value()), "hi  yo");
        assert!(state.read_with(&visual, |s, _| s.tokens().is_empty()));
    }

    #[gpui::test]
    fn caret_blink_pauses_after_idle_timeout_and_stops_when_unfocused(cx: &mut TestAppContext) {
        let policy = CursorBlink::default()
            .with_interval(Duration::from_millis(200))
            .with_idle_timeout(Duration::from_millis(500));
        let (view, mut visual) = open_single(cx, move |s| s.cursor_blink(policy));
        let state = view.read_with(&visual, |v, _| v.state.clone());

        // Unfocused & inactive: no blink task running, caret not visible.
        assert!(!state.read_with(&visual, |s, _| s.is_blink_task_running()));
        assert!(!visual.update(|window, cx| state.read(cx).is_caret_visible(window, cx)));

        // Focus while window is inactive still keeps blink stopped.
        visual.update(|window, cx| {
            state.update(cx, |s, cx| s.focus(window, cx));
            window.render_frame(cx);
        });
        assert!(!state.read_with(&visual, |s, _| s.is_blink_task_running()));

        // Activating the window delivers activation asynchronously on the test platform and
        // starts the blink loop with caret initially visible.
        visual.update(|window, _| {
            window.activate_window();
        });
        cx.executor().run_until_parked();
        assert!(state.read_with(&visual, |s, _| s.is_blink_task_running()));
        assert!(visual.update(|window, cx| state.read(cx).is_caret_visible(window, cx)));

        // After one interval (200 ms), caret toggles hidden.
        cx.executor().advance_clock(Duration::from_millis(210));
        cx.executor().run_until_parked();
        assert!(!visual.update(|window, cx| state.read(cx).is_caret_visible(window, cx)));

        // Past idle_timeout (500 ms total), caret rests visible and the timer task terminates
        // (zero idle wakeups).
        cx.executor().advance_clock(Duration::from_millis(400));
        cx.executor().run_until_parked();
        assert!(state.read_with(&visual, |s, _| s.is_blink_paused_idle()));
        assert!(!state.read_with(&visual, |s, _| s.is_blink_task_running()));
        assert!(visual.update(|window, cx| state.read(cx).is_caret_visible(window, cx)));

        // Blurring stops blinking and hides the caret.
        visual.update(|window, cx| window.blur(cx));
        assert!(!state.read_with(&visual, |s, _| s.is_blink_task_running()));
        assert!(!visual.update(|window, cx| state.read(cx).is_caret_visible(window, cx)));
    }

    #[gpui::test]
    fn accesskit_probe_exposes_role_label_and_value_and_masks_passwords(cx: &mut TestAppContext) {
        let (view, mut visual) = open_single(cx, |s| s.placeholder("you@example.com"));
        let state = view.read_with(&visual, |v, _| v.state.clone());

        visual.update(|window, cx| {
            window.click("single-field", cx);
            window.input("alice@lobby.chat", cx);
        });

        let probe = Probe::capture(&mut visual);
        let node = probe.assert_role_label("TextInput", "Email");
        assert_eq!(node.value.as_deref(), Some("alice@lobby.chat"));
        let snap = probe.snapshot("single-field").expect("input snapshot");
        assert_eq!(snap.role(), Some(Role::TextInput));
        assert_eq!(snap.label(), Some("Email"));
        assert_eq!(snap.value(), Some("alice@lobby.chat"));

        // Masked mode hides secret text from AccessKit value and blocks Copy.
        visual.update(|window, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string("sentinel".into()));
            state.update(cx, |s, cx| {
                s.set_masked(true, cx);
                s.select_all(window, cx);
                s.copy(cx);
            });
        });
        let clip = visual.update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text()));
        assert_eq!(clip.as_deref(), Some("sentinel"));
        let probe = Probe::capture(&mut visual);
        let node = probe.assert_role_label("TextInput", "Email");
        assert_eq!(node.value.as_deref(), Some("••••••••••••••••"));
    }

    #[gpui::test]
    fn single_and_multiline_paste_and_enter_events(cx: &mut TestAppContext) {
        let (single_view, mut single_vis) = open_single(cx, |s| s);
        let single_state = single_view.read_with(&single_vis, |v, _| v.state.clone());
        let paste_key = if cfg!(target_os = "macos") {
            "cmd-v"
        } else {
            "ctrl-v"
        };

        single_vis.update(|window, cx| {
            window.click("single-field", cx);
            cx.write_to_clipboard(ClipboardItem::new_string("line1\r\nline2\n".into()));
            window.press(paste_key, cx);
            window.press("enter", cx);
        });
        assert_eq!(
            single_state.read_with(&single_vis, |s, _| s.value()),
            "line1line2"
        );
        let events = single_view.read_with(&single_vis, |v, _| v.events.borrow().clone());
        assert!(events.contains(&InputEvent::PressEnter { secondary: false }));

        // Multi-line composer with submit_on_enter: Shift+Enter inserts newline, Enter submits.
        let (multi_view, mut multi_vis) = open_multi(cx, |s| s.submit_on_enter(true));
        let multi_state = multi_view.read_with(&multi_vis, |v, _| v.state.clone());

        multi_vis.update(|window, cx| {
            window.click("multi-field", cx);
            cx.write_to_clipboard(ClipboardItem::new_string("a\r\nb".into()));
            window.press(paste_key, cx);
            window.press("shift-enter", cx);
            window.input("c", cx);
            window.press("enter", cx);
        });
        assert_eq!(
            multi_state.read_with(&multi_vis, |s, _| s.value()),
            "a\nb\nc"
        );
        let multi_events = multi_view.read_with(&multi_vis, |v, _| v.events.borrow().clone());
        assert!(multi_events.contains(&InputEvent::PressEnter { secondary: false }));
    }
}
