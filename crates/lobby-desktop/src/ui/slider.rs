//! Lobby's single-value slider: clamping, step snapping, pointer drag, keyboard stepping,
//! AccessKit `Role::Slider` metadata, bar, thumb, and animated focus ring.
//!
//! ```ignore
//! let volume = cx.new(|_| SliderState::new().min(0.).max(200.).step(1.).default_value(100.));
//! Slider::new(&volume).accessibility_label("Volume")
//! ```

use gpui::{
    App, Bounds, Context, DispatchPhase, ElementId, Entity, EventEmitter, InteractiveElement as _,
    IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement as _, Pixels, Point, Refineable as _, RenderOnce, Role, SharedString,
    StatefulInteractiveElement as _, StyleRefinement, Styled, Window, canvas, div,
    prelude::FluentBuilder as _, px, relative,
};

use super::{
    focus::RING_WIDTH,
    focus_visible, key,
    motion::{Spring, spring},
    style::ElementExt as _,
    test_probe::{TestSupportExt as _, TestSupportMetaExt as _},
    theme::ActiveTheme as _,
};
use crate::scale::u;

const THUMB: f32 = 16.;
const THUMB_RISE: f32 = 5.;
const BAR: f32 = 6.;
const GRIP: f32 = 24.;

/// Interactive events emitted by [`SliderState`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SliderEvent {
    Change(f32),
    Release(f32),
}

/// Entity holding range bounds, step, current value, and pointer drag state for a slider.
pub struct SliderState {
    min: f32,
    max: f32,
    step: f32,
    value: f32,
    bounds: Bounds<Pixels>,
    dragging: bool,
}

impl EventEmitter<SliderEvent> for SliderState {}

impl Default for SliderState {
    fn default() -> Self {
        Self::new()
    }
}

impl SliderState {
    pub fn new() -> Self {
        Self {
            min: 0.,
            max: 100.,
            step: 1.,
            value: 0.,
            bounds: Bounds::default(),
            dragging: false,
        }
    }

    pub fn min(mut self, min: f32) -> Self {
        self.min = min;
        self.value = self.clamp_and_snap(self.value);
        self
    }

    pub fn max(mut self, max: f32) -> Self {
        self.max = max;
        self.value = self.clamp_and_snap(self.value);
        self
    }

    pub fn step(mut self, step: f32) -> Self {
        self.step = step;
        self.value = self.clamp_and_snap(self.value);
        self
    }

    pub fn default_value(mut self, value: f32) -> Self {
        self.value = self.clamp_and_snap(value);
        self
    }

    pub fn value(&self) -> f32 {
        self.value
    }

    pub fn min_value(&self) -> f32 {
        self.min
    }

    pub fn max_value(&self) -> f32 {
        self.max
    }

    pub fn step_value(&self) -> f32 {
        self.step
    }

    /// Step increment used by keyboard arrows and assistive technologies.
    pub fn accessibility_step(&self) -> f32 {
        if self.step.is_finite() && self.step > 0. {
            self.step
        } else {
            let span = (self.max - self.min).abs();
            if span > 0. { span / 100. } else { 1. }
        }
    }

    /// Normalized `0.0..=1.0` position of the current value within `[min, max]`.
    pub fn percentage(&self) -> f32 {
        let span = self.max - self.min;
        if !span.is_finite() || span <= 0. {
            return 0.;
        }
        ((self.value - self.min) / span).clamp(0., 1.)
    }

    /// Programmatically updates the slider's value without emitting [`SliderEvent::Change`].
    pub fn set_value(&mut self, value: f32, _window: &mut Window, cx: &mut Context<Self>) {
        let next = self.clamp_and_snap(value);
        if next != self.value {
            self.value = next;
            cx.notify();
        }
    }

    fn step_by(&mut self, delta: f32, cx: &mut Context<Self>) {
        let next = self.clamp_and_snap(self.value + delta);
        if next != self.value {
            self.value = next;
            cx.emit(SliderEvent::Change(self.value));
            cx.notify();
        }
    }

    fn set_interactive(&mut self, raw: f32, cx: &mut Context<Self>) {
        let next = self.clamp_and_snap(raw);
        if next != self.value {
            self.value = next;
            cx.emit(SliderEvent::Change(self.value));
            cx.notify();
        }
    }

    fn begin_drag(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.dragging = true;
        let target = self.value_at_position(position);
        self.set_interactive(target, cx);
    }

    fn drag_to(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if !self.dragging {
            return;
        }
        let target = self.value_at_position(position);
        self.set_interactive(target, cx);
    }

    fn end_drag(&mut self, cx: &mut Context<Self>) {
        if !self.dragging {
            return;
        }
        self.dragging = false;
        cx.emit(SliderEvent::Release(self.value));
        cx.notify();
    }

    fn value_at_position(&self, position: Point<Pixels>) -> f32 {
        let width = f32::from(self.bounds.size.width);
        if width <= 0. {
            return self.value;
        }
        let ratio =
            ((f32::from(position.x) - f32::from(self.bounds.origin.x)) / width).clamp(0., 1.);
        self.clamp_and_snap(self.min + (self.max - self.min) * ratio)
    }

    fn clamp_and_snap(&self, raw: f32) -> f32 {
        let lo = self.min.min(self.max);
        let hi = self.min.max(self.max);
        if !raw.is_finite() {
            return lo;
        }
        let clamped = raw.clamp(lo, hi);
        if self.step.is_finite() && self.step > 0. {
            let steps = ((clamped - lo) / self.step).round();
            (lo + steps * self.step).clamp(lo, hi)
        } else {
            clamped
        }
    }
}

fn format_slider_value(value: f32) -> SharedString {
    if (value - value.round()).abs() < 1e-4 {
        format!("{}", value.round() as i64).into()
    } else {
        format!("{value:.2}").into()
    }
}

#[derive(Default)]
struct Touch {
    hovered: bool,
    pressed: bool,
}

#[derive(IntoElement)]
pub struct Slider {
    state: Entity<SliderState>,
    style: StyleRefinement,
    disabled: bool,
    accessibility_label: Option<SharedString>,
}

impl Slider {
    pub fn new(state: &Entity<SliderState>) -> Self {
        Self {
            state: state.clone(),
            style: StyleRefinement::default(),
            disabled: false,
            accessibility_label: None,
        }
    }

    /// A disabled slider takes no value and draws no thumb.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.accessibility_label = Some(label.into());
        self
    }
}

impl Styled for Slider {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for Slider {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let disabled = self.disabled;
        let entity_id = self.state.entity_id();
        let (end, value_text, dragging) = {
            let st = self.state.read(cx);
            (
                st.percentage(),
                format_slider_value(st.value()),
                st.dragging,
            )
        };
        let theme = cx.theme();
        let bar = theme.slider_bar;
        let thumb_face = theme.slider_thumb;
        let colours = super::contrast::colours(cx);
        let (clear, foreground, ring) = (theme.transparent, theme.foreground, colours.focus);
        let (track, pressed) = (colours.slider_track, colours.slider_pressed);
        let pill = theme.radius_full();
        let spring_control = Spring::from_response(theme.motion.spring_control.duration);

        let focus =
            focus_visible::keyed_focus_handle(("slider-focus", entity_id), !disabled, window, cx);
        let focused = focus_visible::is_handle_focus_visible(&focus, window, cx) && !disabled;
        let key: ElementId = ("slider-thumb-ring", entity_id).into();
        let touch = window.use_keyed_state((key.clone(), "touch"), cx, |_, _| Touch::default());
        let active = {
            let touch = touch.read(cx);
            focused || touch.hovered || touch.pressed
        };
        let grown = spring(
            (key, "ring"),
            if active { 1. } else { 0. },
            spring_control,
            window,
            cx,
        );
        let ring_width = px(RING_WIDTH) * grown; // px: the ring is an edge, as wide at every scale

        let set_pressed = |pressed: bool, touch: &Entity<Touch>, cx: &mut App| {
            touch.update(cx, |touch, cx| {
                if touch.pressed != pressed {
                    touch.pressed = pressed;
                    cx.notify();
                }
            });
        };
        let down = {
            let touch = touch.clone();
            move |_: &MouseDownEvent, _: &mut Window, cx: &mut App| set_pressed(true, &touch, cx)
        };
        let up = {
            let touch = touch.clone();
            move |_: &MouseUpEvent, _: &mut Window, cx: &mut App| set_pressed(false, &touch, cx)
        };
        let hover = {
            let touch = touch.clone();
            move |entered: &bool, _: &mut Window, cx: &mut App| {
                let entered = *entered;
                touch.update(cx, |touch, cx| {
                    if touch.hovered != entered {
                        touch.hovered = entered;
                        cx.notify();
                    }
                });
            }
        };

        let knob = key::knob(thumb_face.into(), window, cx);
        let state_thumb = self.state.clone();
        let thumb = div()
            .id(("slider-thumb", entity_id))
            .when(!disabled, |thumb| {
                thumb
                    .absolute()
                    .top(u(-THUMB_RISE))
                    .left(relative(end))
                    .ml(u(-THUMB / 2.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_shrink_0()
                    .rounded(pill)
                    .bg(bar.opacity(0.5))
                    .size(u(THUMB))
                    .p_px()
                    .cursor_pointer()
                    .on_hover(hover)
                    // The thumb stops a press to own the drag, so it is read on the way down.
                    .capture_any_mouse_down(down)
                    .capture_any_mouse_up(up.clone())
                    .on_mouse_up_out(MouseButton::Left, up)
                    .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, window, cx| {
                        window.prevent_default();
                        state_thumb.update(cx, |st, cx| st.begin_drag(ev.position, cx));
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .flex_none()
                            .absolute()
                            .top(-ring_width)
                            .left(-ring_width)
                            .right(-ring_width)
                            .bottom(-ring_width)
                            .rounded(pill)
                            .border(ring_width)
                            .border_color(ring.opacity(grown)),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .size_full()
                            .rounded(pill)
                            .bg(thumb_face)
                            .shadow(knob),
                    )
            });

        let state_bounds = self.state.clone();
        let state_down = self.state.clone();
        let state_drag = self.state.clone();
        let state_keys = self.state.clone();

        let drag_listener = (!disabled).then(|| {
            canvas(
                |_, _, _| {},
                move |_bounds, (), window, _cx| {
                    let st_move = state_drag.clone();
                    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _window, cx| {
                        if phase == DispatchPhase::Bubble {
                            st_move.update(cx, |st, cx| st.drag_to(ev.position, cx));
                        }
                    });
                    let st_up = state_drag.clone();
                    window.on_mouse_event(move |ev: &MouseUpEvent, phase, _window, cx| {
                        if phase == DispatchPhase::Bubble && ev.button == MouseButton::Left {
                            st_up.update(cx, |st, cx| st.end_drag(cx));
                        }
                    });
                },
            )
            .absolute()
            .inset_0()
        });

        let track_el = div()
            .id(("slider-track", entity_id))
            .relative()
            .flex()
            .items_center()
            .h(u(GRIP))
            .w_full()
            .flex_shrink_0()
            .on_prepaint(move |bounds, _, cx| {
                state_bounds.update(cx, |st, _| st.bounds = bounds);
            })
            .when(!disabled, |t| {
                t.cursor_pointer()
                    // A press moves the value without taking focus; the ring is for keyboard.
                    .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, window, cx| {
                        window.prevent_default();
                        state_down.update(cx, |st, cx| st.begin_drag(ev.position, cx));
                        cx.stop_propagation();
                    })
            })
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(u(BAR))
                    .bg(if dragging { pressed } else { track })
                    .rounded(pill)
                    .child(
                        div()
                            .absolute()
                            .h_full()
                            .left(relative(0.))
                            .right(relative(1. - end))
                            .bg(bar)
                            .rounded(pill),
                    )
                    .child(thumb),
            )
            .children(drag_listener);

        let mut base = div()
            .id(("slider", entity_id))
            .role(Role::Slider)
            .aria_value(value_text.clone())
            .when_some(self.accessibility_label, |d, label| d.aria_label(label))
            .when(!disabled, |d| {
                d.track_focus(&focus)
                    .on_key_down(move |ev: &KeyDownEvent, _, cx| {
                        let mods = ev.keystroke.modifiers;
                        if mods.control || mods.alt || mods.platform {
                            return;
                        }
                        let step = state_keys.read(cx).accessibility_step();
                        let page = step * 10.;
                        match ev.keystroke.key.as_str() {
                            "right" | "up" => {
                                state_keys.update(cx, |st, cx| st.step_by(step, cx));
                                cx.stop_propagation();
                            }
                            "left" | "down" => {
                                state_keys.update(cx, |st, cx| st.step_by(-step, cx));
                                cx.stop_propagation();
                            }
                            "pageup" => {
                                state_keys.update(cx, |st, cx| st.step_by(page, cx));
                                cx.stop_propagation();
                            }
                            "pagedown" => {
                                state_keys.update(cx, |st, cx| st.step_by(-page, cx));
                                cx.stop_propagation();
                            }
                            "home" => {
                                let min = state_keys.read(cx).min_value();
                                state_keys.update(cx, |st, cx| st.set_interactive(min, cx));
                                cx.stop_propagation();
                            }
                            "end" => {
                                let max = state_keys.read(cx).max_value();
                                state_keys.update(cx, |st, cx| st.set_interactive(max, cx));
                                cx.stop_propagation();
                            }
                            _ => {}
                        }
                    })
            })
            .flex()
            .flex_1()
            .items_center()
            .justify_center()
            .w_full()
            .bg(clear)
            .text_color(foreground)
            .child(track_el);
        base.style().refine(&self.style);
        base.test_support()
            .test_disabled(disabled)
            .test_value(value_text)
            .test_focus(&focus)
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use gpui::{
        AppContext as _, Context, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
        PlatformInput, Render, TestAppContext, Window, div, point, px,
    };

    use super::*;
    use crate::ui::{
        self,
        test_probe::{Probe, TestWindowExt as _},
    };

    #[test]
    fn clamping_and_step_snapping() {
        let s = SliderState::new()
            .min(0.)
            .max(200.)
            .step(5.)
            .default_value(103.);
        assert_eq!(s.value(), 105.);
        assert!((s.percentage() - 0.525).abs() < 1e-5);
        assert_eq!(s.min_value(), 0.);
        assert_eq!(s.max_value(), 200.);
        assert_eq!(s.step_value(), 5.);

        assert_eq!(
            SliderState::new()
                .min(10.)
                .max(100.)
                .default_value(500.)
                .value(),
            100.
        );
        assert_eq!(
            SliderState::new()
                .min(10.)
                .max(100.)
                .default_value(-50.)
                .value(),
            10.
        );
    }

    struct SliderFixture {
        state: Entity<SliderState>,
    }

    impl Render for SliderFixture {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div().size_full().p(px(20.)).child(
                Slider::new(&self.state)
                    .w(px(200.))
                    .accessibility_label("Master volume"),
            )
        }
    }

    #[gpui::test]
    fn slider_keyboard_and_pointer_drag_emit_change_and_release(cx: &mut TestAppContext) {
        cx.update(ui::init);
        let events = Rc::new(RefCell::new(Vec::new()));

        let (view, mut visual, probe) = Probe::render(cx, {
            let events = events.clone();
            move |_, cx| {
                let state = cx.new(|_| {
                    SliderState::new()
                        .min(0.)
                        .max(100.)
                        .step(10.)
                        .default_value(20.)
                });
                let log = events.clone();
                cx.subscribe(&state, move |_, _, ev: &SliderEvent, _| {
                    log.borrow_mut().push(*ev);
                })
                .detach();
                SliderFixture { state }
            }
        });

        let snap = probe.assert_role_label("Slider", "Master volume");
        assert_eq!(snap.value.as_deref(), Some("20"));

        let state = view.read_with(&visual, |v, _| v.state.clone());
        let track_bounds = state.read_with(&visual, |st, _| st.bounds);

        // Focus slider via Tab and step with keyboard keys.
        visual.update(|window, cx| {
            window.focus_next(cx);
            window.render_frame(cx);
            window.press("right", cx);
            window.press("up", cx);
            window.press("home", cx);
            window.press("end", cx);
        });
        assert_eq!(state.read_with(&visual, |st, _| st.value()), 100.);
        assert_eq!(
            *events.borrow(),
            vec![
                SliderEvent::Change(30.),
                SliderEvent::Change(40.),
                SliderEvent::Change(0.),
                SliderEvent::Change(100.),
            ]
        );

        // Pointer drag along the track emits Change during drag and Release on mouse up.
        events.borrow_mut().clear();
        let mid_y = track_bounds.center().y;
        let x_50 = track_bounds.origin.x + track_bounds.size.width * 0.5;
        let x_80 = track_bounds.origin.x + track_bounds.size.width * 0.8;
        visual.update(|window, cx| {
            let modifiers = window.modifiers();
            for ev in [
                PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Left,
                    position: point(x_50, mid_y),
                    modifiers,
                    click_count: 1,
                    first_mouse: false,
                }),
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: point(x_80, mid_y),
                    pressed_button: Some(MouseButton::Left),
                    modifiers,
                }),
                PlatformInput::MouseUp(MouseUpEvent {
                    button: MouseButton::Left,
                    position: point(x_80, mid_y),
                    modifiers,
                    click_count: 1,
                }),
            ] {
                window.dispatch_event(ev, cx);
                window.render_frame(cx);
            }
        });
        assert_eq!(state.read_with(&visual, |st, _| st.value()), 80.);
        assert_eq!(
            *events.borrow(),
            vec![
                SliderEvent::Change(50.),
                SliderEvent::Change(80.),
                SliderEvent::Release(80.),
            ]
        );

        // Programmatic set_value updates without emitting Change.
        events.borrow_mut().clear();
        visual.update(|window, cx| {
            state.update(cx, |st, cx| st.set_value(40., window, cx));
        });
        assert_eq!(state.read_with(&visual, |st, _| st.value()), 40.);
        assert!(events.borrow().is_empty());
    }
}
