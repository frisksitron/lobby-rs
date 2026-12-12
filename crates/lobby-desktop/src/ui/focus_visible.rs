//! Window-scoped `:focus-visible` tracking and keyed focus handles directly on `gpui`.
//!
//! Keyboard navigation (`Tab`, arrow keys, `Enter`, `Space`, `Escape`) turns `:focus-visible` on
//! for that window. Moving the pointer leaves it on so hovering a focused button never makes the
//! keyboard ring flicker; only an actual pointer press (`MouseDownEvent`) turns it off.

use gpui::{
    AnyWindowHandle, App, DispatchPhase, ElementId, FocusHandle, Global, IntoElement, KeyDownEvent,
    MouseDownEvent, Styled as _, Subscription, Window, canvas,
};
use rustc_hash::FxHashMap;

/// Per-window `:focus-visible` state stored as a GPUI [`Global`].
#[derive(Default)]
pub struct FocusVisible {
    windows: FxHashMap<AnyWindowHandle, bool>,
    _keystrokes: Option<Subscription>,
}

impl Global for FocusVisible {}

impl FocusVisible {
    /// Installs the global `:focus-visible` tracker and app-wide keystroke observer if not already
    /// registered.
    pub fn init(cx: &mut App) {
        if cx.try_global::<Self>().is_some() {
            return;
        }
        let keystrokes = cx.intercept_keystrokes(|event, window, cx| {
            if is_navigation_key(event.keystroke.key.as_str()) {
                record_keyboard(window, cx);
            }
        });
        cx.set_global(Self {
            windows: FxHashMap::default(),
            _keystrokes: Some(keystrokes),
        });
    }

    pub fn is_active(&self, window: &Window) -> bool {
        self.windows
            .get(&window.window_handle())
            .copied()
            .unwrap_or(false)
    }

    /// Updates `window`'s state and returns `true` when the value changed.
    pub fn set_active(&mut self, window: &Window, active: bool) -> bool {
        let entry = self.windows.entry(window.window_handle()).or_insert(false);
        if *entry == active {
            return false;
        }
        *entry = active;
        true
    }

    /// Drops the entry for a closed window.
    pub fn remove_window(&mut self, window: &Window) {
        self.windows.remove(&window.window_handle());
    }

    /// Installs capture-phase pointer-press tracking on the current window and ensures keyboard
    /// navigation observation is registered. Pointer moves never clear `:focus-visible`.
    pub fn tracker() -> impl IntoElement {
        canvas(
            |_, _, cx| FocusVisible::init(cx),
            |_, _, window, _| {
                window.on_mouse_event(|_: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        record_pointer(window, cx);
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }
}

/// Handles a [`KeyDownEvent`] directly, enabling `:focus-visible` for navigation keys.
pub fn on_key_down(event: &KeyDownEvent, window: &mut Window, cx: &mut App) {
    if is_navigation_key(event.keystroke.key.as_str()) {
        record_keyboard(window, cx);
    }
}

/// Handles a [`MouseDownEvent`] directly, clearing `:focus-visible` for `window`.
pub fn on_mouse_down(_event: &MouseDownEvent, window: &mut Window, cx: &mut App) {
    record_pointer(window, cx);
}

/// Whether `key` (GPUI's lowercase keystroke name) is a keyboard navigation or activation key that
/// reveals `:focus-visible` rings.
pub fn is_navigation_key(key: &str) -> bool {
    matches!(
        key,
        "tab"
            | "up"
            | "down"
            | "left"
            | "right"
            | "enter"
            | "space"
            | "escape"
            | "home"
            | "end"
            | "pageup"
            | "pagedown"
    )
}

/// Whether keyboard focus rings should be visible in `window`.
pub fn is_focus_visible(window: &Window, cx: &App) -> bool {
    cx.try_global::<FocusVisible>()
        .is_some_and(|tracker| tracker.is_active(window))
}

/// Records keyboard navigation in `window`, turning `:focus-visible` on and requesting a repaint
/// if the mode changed.
pub fn record_keyboard(window: &mut Window, cx: &mut App) {
    FocusVisible::init(cx);
    if cx.global_mut::<FocusVisible>().set_active(window, true) {
        window.refresh();
    }
}

/// Records a pointer press in `window`, turning `:focus-visible` off and requesting a repaint if
/// the mode changed.
pub fn record_pointer(window: &mut Window, cx: &mut App) {
    FocusVisible::init(cx);
    if cx.global_mut::<FocusVisible>().set_active(window, false) {
        window.refresh();
    }
}

/// Whether `handle` is focused in `window` and `:focus-visible` is active.
pub fn is_handle_focus_visible(handle: &FocusHandle, window: &Window, cx: &App) -> bool {
    handle.is_focused(window) && is_focus_visible(window, cx)
}

/// Returns a stable per-control [`FocusHandle`] stored in GPUI's keyed element state.
pub fn keyed_focus_handle(
    id: impl Into<ElementId>,
    tab_stop: bool,
    window: &mut Window,
    cx: &mut App,
) -> FocusHandle {
    window
        .use_keyed_state(id, cx, |_, cx| cx.focus_handle().tab_stop(tab_stop))
        .read(cx)
        .clone()
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use gpui::{
        Context, InteractiveElement as _, Modifiers, MouseButton, ParentElement as _, Render,
        TestAppContext, VisualTestContext, div, point, px,
    };

    use super::*;

    struct TrackedView {
        handles: Rc<RefCell<Vec<FocusHandle>>>,
    }

    impl Render for TrackedView {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let handle = keyed_focus_handle("demo-control", true, window, cx);
            self.handles.borrow_mut().push(handle.clone());
            div().track_focus(&handle).child(FocusVisible::tracker())
        }
    }

    fn draw(visual: &mut VisualTestContext) {
        visual.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
    }

    #[gpui::test]
    fn mouse_move_preserves_focus_visible_while_mouse_down_clears_it(cx: &mut TestAppContext) {
        let handles = Rc::new(RefCell::new(Vec::new()));
        let seen = Rc::clone(&handles);
        let (_, visual) = cx.add_window_view(move |_, _| TrackedView { handles: seen });
        draw(visual);

        assert!(!visual.update(|window, cx| is_focus_visible(window, cx)));

        // Non-navigation typing does not activate :focus-visible on its own.
        visual.simulate_keystrokes("a");
        assert!(!visual.update(|window, cx| is_focus_visible(window, cx)));

        // Keyboard navigation turns :focus-visible on.
        for key in ["tab", "down", "enter", "space", "escape"] {
            visual.update(record_pointer);
            assert!(!visual.update(|window, cx| is_focus_visible(window, cx)));

            visual.simulate_keystrokes(key);
            assert!(
                visual.update(|window, cx| is_focus_visible(window, cx)),
                "expected `{key}` to turn :focus-visible on"
            );

            // Moving the pointer across the window must keep :focus-visible active.
            visual.simulate_mouse_move(point(px(24.), px(24.)), None, Modifiers::default());
            visual.simulate_mouse_move(point(px(64.), px(48.)), None, Modifiers::default());
            assert!(
                visual.update(|window, cx| is_focus_visible(window, cx)),
                "mouse move cleared :focus-visible after `{key}`"
            );

            // An actual pointer press clears :focus-visible.
            visual.simulate_mouse_down(
                point(px(64.), px(48.)),
                MouseButton::Left,
                Modifiers::default(),
            );
            assert!(
                !visual.update(|window, cx| is_focus_visible(window, cx)),
                "mouse down failed to clear :focus-visible"
            );
        }
    }

    #[gpui::test]
    fn keyed_focus_handle_stays_stable_and_tracks_window_scope(cx: &mut TestAppContext) {
        let handles_a = Rc::new(RefCell::new(Vec::new()));
        let handles_b = Rc::new(RefCell::new(Vec::new()));
        let seen_a = Rc::clone(&handles_a);
        let seen_b = Rc::clone(&handles_b);

        let win_a = cx.add_window(|_, _| TrackedView { handles: seen_a });
        let win_b = cx.add_window(|_, _| TrackedView { handles: seen_b });

        let mut visual_a = VisualTestContext::from_window(win_a.into(), cx);
        let mut visual_b = VisualTestContext::from_window(win_b.into(), cx);
        draw(&mut visual_a);
        draw(&mut visual_a);
        draw(&mut visual_b);

        let list = handles_a.borrow();
        assert!(list.len() >= 2);
        assert_eq!(list[0], list[1], "keyed_focus_handle must reuse its handle");
        let handle_a = list[0].clone();
        drop(list);

        // Recording keyboard focus in window A does not affect window B.
        visual_a.update(|window, cx| {
            window.focus(&handle_a, cx);
            record_keyboard(window, cx);
            assert!(is_handle_focus_visible(&handle_a, window, cx));
        });
        assert!(!visual_b.update(|window, cx| is_focus_visible(window, cx)));
    }
}
