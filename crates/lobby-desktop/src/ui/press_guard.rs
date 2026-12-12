//! Window-scoped mouse button press guard. Tracks held buttons in the capture phase and clears
//! them on mouse-up, buttonless mouse-move, or window deactivation so drags never stick if focus
//! leaves mid-drag.

use std::{cell::Cell, rc::Rc};

use gpui::{
    App, Context, DispatchPhase, Entity, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, NavigationDirection, Render, Subscription, Window, canvas,
};
use rustc_hash::FxHashMap;

use super::root::{Root, RootPlugin};

type CancelCallback = Box<dyn FnOnce(&mut Window, &mut App)>;

/// Installs the press guard plugin for windows opened after `ui::init`.
pub(super) fn init(cx: &mut App) {
    Root::register_plugin::<HeldButtons>(cx, HeldButtons::new);
}

fn button_bit(button: MouseButton) -> u8 {
    match button {
        MouseButton::Left => 1 << 0,
        MouseButton::Right => 1 << 1,
        MouseButton::Middle => 1 << 2,
        MouseButton::Navigate(NavigationDirection::Back) => 1 << 3,
        MouseButton::Navigate(NavigationDirection::Forward) => 1 << 4,
    }
}

/// Tracks which mouse buttons are currently held in a window, clearing held state on release,
/// buttonless move, or window deactivation.
pub struct HeldButtons {
    mask: Rc<Cell<u8>>,
    cancels: FxHashMap<&'static str, CancelCallback>,
    _activation: Subscription,
}

impl HeldButtons {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                this.mask.set(0);
                let cancels = this.take_cancels();
                if !cancels.is_empty() {
                    window.defer(cx, move |window, cx| {
                        for cancel in cancels {
                            cancel(window, cx);
                        }
                    });
                }
            }
        });
        Self {
            mask: Rc::new(Cell::new(0)),
            cancels: FxHashMap::default(),
            _activation: activation,
        }
    }

    /// The press guard installed in `window`, if the window uses `Root`.
    pub fn of(window: &Window, cx: &App) -> Option<Entity<Self>> {
        window.root::<Root>()??.read(cx).plugin::<Self>()
    }

    pub fn is_held(&self, button: MouseButton) -> bool {
        self.mask.get() & button_bit(button) != 0
    }

    pub fn any_held(&self) -> bool {
        self.mask.get() != 0
    }

    /// Whether `button` is held in `window`, or `None` when the window has no press guard.
    pub fn is_button_held(button: MouseButton, window: &Window, cx: &App) -> Option<bool> {
        Self::of(window, cx).map(|guard| guard.read(cx).is_held(button))
    }

    /// Registers a one-shot callback run if a held drag is cancelled by window deactivation or a
    /// buttonless pointer move. Replaces any previous callback under `key`.
    pub fn on_cancel(
        key: &'static str,
        cancel: impl FnOnce(&mut Window, &mut App) + 'static,
        window: &Window,
        cx: &mut App,
    ) {
        if let Some(guard) = Self::of(window, cx) {
            guard.update(cx, |this, _| {
                this.cancels.insert(key, Box::new(cancel));
            });
        }
    }

    /// Removes a previously registered cancel callback (for example on normal mouse-up).
    pub fn clear_cancel(key: &'static str, window: &Window, cx: &mut App) {
        if let Some(guard) = Self::of(window, cx) {
            guard.update(cx, |this, _| {
                this.cancels.remove(key);
            });
        }
    }

    fn take_cancels(&mut self) -> Vec<CancelCallback> {
        self.cancels.drain().map(|(_, cb)| cb).collect()
    }
}

impl RootPlugin for HeldButtons {}

impl Render for HeldButtons {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let down_mask = self.mask.clone();
        let up_mask = self.mask.clone();
        let move_mask = self.mask.clone();
        let guard = cx.weak_entity();
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let down_mask = down_mask.clone();
                window.on_mouse_event(move |event: &MouseDownEvent, phase, _, _| {
                    if phase == DispatchPhase::Capture {
                        down_mask.set(down_mask.get() | button_bit(event.button));
                    }
                });
                let up_mask = up_mask.clone();
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, _| {
                    if phase == DispatchPhase::Capture {
                        up_mask.set(up_mask.get() & !button_bit(event.button));
                    }
                });
                let move_mask = move_mask.clone();
                let guard = guard.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture
                        || event.pressed_button.is_some()
                        || move_mask.get() == 0
                    {
                        return;
                    }
                    move_mask.set(0);
                    let cancels = guard
                        .update(cx, |this, _| this.take_cancels())
                        .unwrap_or_default();
                    for cancel in cancels {
                        cancel(window, cx);
                    }
                });
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui::{
        AppContext as _, Context, IntoElement, Modifiers, MouseButton, NavigationDirection, Render,
        TestAppContext, VisualTestContext, Window, WindowHandle, div, point, px,
    };

    use super::{HeldButtons, button_bit};
    use crate::ui::{root::Root, theme::Theme};

    struct EmptyView;

    impl Render for EmptyView {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    fn open_guarded_window(cx: &mut TestAppContext) -> WindowHandle<Root> {
        cx.update(|cx| {
            Theme::init(cx);
            super::init(cx);
        });
        let handle = cx.add_window(|window, cx| {
            let view = cx.new(|_| EmptyView);
            Root::new(view, window, cx)
        });
        cx.update_window(handle.into(), |_, window, cx| {
            window.draw(cx).clear(cx);
        })
        .unwrap();
        handle
    }

    #[test]
    fn button_bits_are_distinct() {
        let buttons = [
            MouseButton::Left,
            MouseButton::Right,
            MouseButton::Middle,
            MouseButton::Navigate(NavigationDirection::Back),
            MouseButton::Navigate(NavigationDirection::Forward),
        ];
        let mut combined = 0u8;
        for b in buttons {
            let bit = button_bit(b);
            assert_ne!(bit, 0);
            assert_eq!(combined & bit, 0);
            combined |= bit;
        }
    }

    #[gpui::test]
    fn tracks_press_and_release_in_capture_phase(cx: &mut TestAppContext) {
        let window = open_guarded_window(cx);
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        let at = point(px(10.), px(10.));
        let check = |visual: &mut VisualTestContext, button: MouseButton| {
            visual.update(|window, cx| HeldButtons::is_button_held(button, window, cx))
        };

        assert_eq!(check(&mut visual, MouseButton::Left), Some(false));

        visual.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
        assert_eq!(check(&mut visual, MouseButton::Left), Some(true));
        assert_eq!(check(&mut visual, MouseButton::Right), Some(false));

        visual.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
        assert_eq!(check(&mut visual, MouseButton::Left), Some(true));
        assert_eq!(check(&mut visual, MouseButton::Right), Some(true));

        visual.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
        assert_eq!(check(&mut visual, MouseButton::Left), Some(false));
        assert_eq!(check(&mut visual, MouseButton::Right), Some(true));

        visual.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
        assert_eq!(check(&mut visual, MouseButton::Right), Some(false));
    }

    #[gpui::test]
    fn buttonless_move_clears_held_state_and_runs_cancel(cx: &mut TestAppContext) {
        let window = open_guarded_window(cx);
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        let cancelled = Rc::new(Cell::new(0usize));

        visual.simulate_mouse_down(
            point(px(10.), px(10.)),
            MouseButton::Left,
            Modifiers::default(),
        );
        let flag = cancelled.clone();
        visual.update(|window, cx| {
            HeldButtons::on_cancel(
                "test-drag",
                move |_, _| flag.set(flag.get() + 1),
                window,
                cx,
            );
        });

        // Moving with the button still pressed keeps it held and does not cancel.
        visual.simulate_mouse_move(
            point(px(20.), px(20.)),
            Some(MouseButton::Left),
            Modifiers::default(),
        );
        assert_eq!(cancelled.get(), 0);
        let still_held =
            visual.update(|window, cx| HeldButtons::is_button_held(MouseButton::Left, window, cx));
        assert_eq!(still_held, Some(true));

        // Moving with no button pressed means release happened outside the window.
        visual.simulate_mouse_move(point(px(25.), px(25.)), None, Modifiers::default());
        assert_eq!(cancelled.get(), 1);
        let held_after =
            visual.update(|window, cx| HeldButtons::is_button_held(MouseButton::Left, window, cx));
        assert_eq!(held_after, Some(false));
    }

    #[gpui::test]
    fn window_deactivation_clears_held_state_and_runs_cancel(cx: &mut TestAppContext) {
        let window = open_guarded_window(cx);
        let cancelled = Rc::new(Cell::new(0usize));

        {
            let mut visual = VisualTestContext::from_window(window.into(), cx);
            visual.update(|window, _| window.activate_window());
            visual.simulate_mouse_down(
                point(px(10.), px(10.)),
                MouseButton::Left,
                Modifiers::default(),
            );
            let flag = cancelled.clone();
            visual.update(|window, cx| {
                HeldButtons::on_cancel(
                    "test-drag",
                    move |_, _| flag.set(flag.get() + 1),
                    window,
                    cx,
                );
            });
        }

        // Opening and activating a second window deactivates the first.
        let other = cx.add_window(|_, _| EmptyView);
        cx.update_window(other.into(), |_, window, _| {
            window.activate_window();
        })
        .unwrap();
        cx.run_until_parked();

        assert_eq!(cancelled.get(), 1);
        let held_after = cx
            .update_window(window.into(), |_, window, cx| {
                HeldButtons::is_button_held(MouseButton::Left, window, cx)
            })
            .unwrap();
        assert_eq!(held_after, Some(false));
    }
}
