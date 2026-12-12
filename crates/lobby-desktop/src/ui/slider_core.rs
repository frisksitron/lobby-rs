//! Self-owned slider state machine and headless interactive primitives directly on `gpui`.
//!
//! Owns [`SliderValue`], [`SliderEvent`], [`SliderPercentage`], and [`SliderState`] (clamping,
//! step snapping, drag tracking, keyboard stepping), plus the headless [`SliderRoot`],
//! [`SliderTrack`], [`SliderIndicator`], and [`SliderThumb`] elements with AccessKit
//! `Role::Slider` metadata and `.test_support()` snapshots for `ui::slider` to style.

use gpui::{
    AnyElement, App, Bounds, Context, DispatchPhase, Div, Entity, EventEmitter, FocusHandle,
    InteractiveElement, Interactivity, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, RenderOnce, Role, SharedString,
    Stateful, StatefulInteractiveElement, StyleRefinement, Styled, Window, canvas, div,
    prelude::FluentBuilder as _,
};

use crate::ui::style::ElementExt as _;
use crate::ui::test_probe::{TestSupportExt as _, TestSupportMetaExt as _};

/// Value held by a [`SliderState`]: either one scalar or a `[start, end]` range.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SliderValue {
    Single(f32),
    Range(f32, f32),
}

impl Default for SliderValue {
    fn default() -> Self {
        Self::Single(0.)
    }
}

impl SliderValue {
    /// Start of the range, or the scalar value for [`SliderValue::Single`].
    pub const fn start(&self) -> f32 {
        match *self {
            Self::Single(v) => v,
            Self::Range(start, _) => start,
        }
    }

    /// End of the range, or the scalar value for [`SliderValue::Single`].
    pub const fn end(&self) -> f32 {
        match *self {
            Self::Single(v) => v,
            Self::Range(_, end) => end,
        }
    }
}

impl From<f32> for SliderValue {
    fn from(value: f32) -> Self {
        Self::Single(value)
    }
}

impl From<(f32, f32)> for SliderValue {
    fn from((start, end): (f32, f32)) -> Self {
        Self::Range(start, end)
    }
}

/// Normalized `0.0..=1.0` positions of a [`SliderState`]'s active span.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SliderPercentage {
    pub start: f32,
    pub end: f32,
}

/// Interactive events emitted by [`SliderState`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SliderEvent {
    Change(SliderValue),
    Release(SliderValue),
}

/// Entity holding range bounds, step, current value, and pointer drag state for a slider.
pub struct SliderState {
    min: f32,
    max: f32,
    step: f32,
    value: SliderValue,
    bounds: Bounds<Pixels>,
    dragging: bool,
    dragging_start: bool,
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
            value: SliderValue::Single(0.),
            bounds: Bounds::default(),
            dragging: false,
            dragging_start: false,
        }
    }

    pub fn min(mut self, min: f32) -> Self {
        self.min = min;
        self.value = self.normalize(self.value);
        self
    }

    pub fn max(mut self, max: f32) -> Self {
        self.max = max;
        self.value = self.normalize(self.value);
        self
    }

    pub fn step(mut self, step: f32) -> Self {
        self.step = step;
        self.value = self.normalize(self.value);
        self
    }

    pub fn default_value(mut self, value: impl Into<SliderValue>) -> Self {
        self.value = self.normalize(value.into());
        self
    }

    pub fn value(&self) -> SliderValue {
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

    /// Normalized `0.0..=1.0` span of the current value within `[min, max]`.
    pub fn percentage(&self) -> SliderPercentage {
        let span = self.max - self.min;
        if !span.is_finite() || span <= 0. {
            return SliderPercentage { start: 0., end: 0. };
        }
        let norm = |v: f32| ((v - self.min) / span).clamp(0., 1.);
        match self.value {
            SliderValue::Single(v) => SliderPercentage {
                start: 0.,
                end: norm(v),
            },
            SliderValue::Range(a, b) => SliderPercentage {
                start: norm(a),
                end: norm(b),
            },
        }
    }

    pub fn is_dragging(&self) -> bool {
        self.dragging
    }

    pub fn bounds(&self) -> Bounds<Pixels> {
        self.bounds
    }

    pub fn set_bounds(&mut self, bounds: Bounds<Pixels>) {
        self.bounds = bounds;
    }

    /// Programmatically updates the slider's value without emitting [`SliderEvent::Change`].
    pub fn set_value(
        &mut self,
        value: impl Into<SliderValue>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let next = self.normalize(value.into());
        if next != self.value {
            self.value = next;
            cx.notify();
        }
    }

    /// Steps either the start or end thumb by `delta` and emits [`SliderEvent::Change`] if the
    /// snapped value changed.
    pub fn step_thumb(
        &mut self,
        is_start: bool,
        delta: f32,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let next = match self.value {
            SliderValue::Single(v) => SliderValue::Single(self.clamp_and_snap(v + delta)),
            SliderValue::Range(a, b) => {
                if is_start {
                    let next_a = self.clamp_and_snap(a + delta).min(b);
                    SliderValue::Range(next_a, b)
                } else {
                    let next_b = self.clamp_and_snap(b + delta).max(a);
                    SliderValue::Range(a, next_b)
                }
            }
        };
        if next != self.value {
            self.value = next;
            cx.emit(SliderEvent::Change(self.value));
            cx.notify();
        }
    }

    /// Starts a pointer drag at `position`, immediately jumping the thumb to that point.
    pub fn begin_drag(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.dragging = true;
        if let SliderValue::Range(a, b) = self.value {
            let target = self.value_at_position(position);
            self.dragging_start = (target - a).abs() <= (target - b).abs();
        } else {
            self.dragging_start = false;
        }
        self.apply_position(position, cx);
    }

    /// Continues an active pointer drag at `position`.
    pub fn drag_to(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if !self.dragging {
            return;
        }
        self.apply_position(position, cx);
    }

    /// Finishes an active pointer drag and emits [`SliderEvent::Release`].
    pub fn end_drag(&mut self, cx: &mut Context<Self>) {
        if !self.dragging {
            return;
        }
        self.dragging = false;
        cx.emit(SliderEvent::Release(self.value));
        cx.notify();
    }

    fn apply_position(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let target = self.value_at_position(position);
        let next = match self.value {
            SliderValue::Single(_) => SliderValue::Single(target),
            SliderValue::Range(a, b) => {
                if self.dragging_start {
                    SliderValue::Range(target.min(b), b)
                } else {
                    SliderValue::Range(a, target.max(a))
                }
            }
        };
        if next != self.value {
            self.value = next;
            cx.emit(SliderEvent::Change(self.value));
            cx.notify();
        }
    }

    fn value_at_position(&self, position: Point<Pixels>) -> f32 {
        let width = f32::from(self.bounds.size.width);
        if width <= 0. {
            return self.value.end();
        }
        let ratio =
            ((f32::from(position.x) - f32::from(self.bounds.origin.x)) / width).clamp(0., 1.);
        let raw = self.min + (self.max - self.min) * ratio;
        self.clamp_and_snap(raw)
    }

    fn normalize(&self, value: SliderValue) -> SliderValue {
        match value {
            SliderValue::Single(v) => SliderValue::Single(self.clamp_and_snap(v)),
            SliderValue::Range(a, b) => {
                let a = self.clamp_and_snap(a);
                let b = self.clamp_and_snap(b);
                if a <= b {
                    SliderValue::Range(a, b)
                } else {
                    SliderValue::Range(b, a)
                }
            }
        }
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

fn key_delta(key: &str, state: &SliderState) -> Option<f32> {
    let step = state.accessibility_step();
    let range = state.max_value() - state.min_value();
    match key {
        "left" | "down" => Some(-step),
        "right" | "up" => Some(step),
        "pagedown" => Some(-step * 10.),
        "pageup" => Some(step * 10.),
        "home" => Some(-range),
        "end" => Some(range),
        _ => None,
    }
}

/// Headless slider root exposing AccessKit `Role::Slider`, `.test_support()`, and keyboard control.
#[derive(IntoElement)]
pub struct SliderRoot {
    state: Entity<SliderState>,
    base: Stateful<Div>,
    focus: Option<FocusHandle>,
    disabled: bool,
    accessibility_label: Option<SharedString>,
}

impl SliderRoot {
    pub fn new(state: &Entity<SliderState>) -> Self {
        let id = ("slider-root", state.entity_id());
        Self {
            state: state.clone(),
            base: div().id(id),
            focus: None,
            disabled: false,
            accessibility_label: None,
        }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.accessibility_label = Some(label.into());
        self
    }
}

impl Styled for SliderRoot {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl ParentElement for SliderRoot {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.base.extend(elements);
    }
}

impl InteractiveElement for SliderRoot {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }

    fn track_focus(mut self, focus_handle: &FocusHandle) -> Self {
        self.focus = Some(focus_handle.clone());
        self.base = self.base.track_focus(focus_handle);
        self
    }
}

impl StatefulInteractiveElement for SliderRoot {}

impl RenderOnce for SliderRoot {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let disabled = self.disabled;
        let state = self.state;
        let value_text = format_slider_value(state.read(cx).value().end());

        let state_keys = state.clone();
        self.base
            .role(Role::Slider)
            .when_some(self.accessibility_label, |el, label| el.aria_label(label))
            .aria_value(value_text)
            .when(!disabled, |el| {
                el.on_key_down(move |ev: &KeyDownEvent, window, cx| {
                    let mods = ev.keystroke.modifiers;
                    if mods.control || mods.alt || mods.platform {
                        return;
                    }
                    let Some(delta) = key_delta(ev.keystroke.key.as_str(), state_keys.read(cx))
                    else {
                        return;
                    };
                    state_keys.update(cx, |st, cx| st.step_thumb(false, delta, window, cx));
                    cx.stop_propagation();
                })
            })
            .test_support()
            .when_some(self.focus, |el, focus| el.test_focus(&focus))
            .test_disabled(disabled)
    }
}

/// Interactive slider track handling pointer click-to-jump and window-wide drag tracking.
#[derive(IntoElement)]
pub struct SliderTrack {
    state: Entity<SliderState>,
    base: Stateful<Div>,
    disabled: bool,
}

impl SliderTrack {
    pub fn new(state: &Entity<SliderState>) -> Self {
        let id = ("slider-track", state.entity_id());
        Self {
            state: state.clone(),
            base: div().id(id),
            disabled: false,
        }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl Styled for SliderTrack {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl ParentElement for SliderTrack {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.base.extend(elements);
    }
}

impl InteractiveElement for SliderTrack {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

impl StatefulInteractiveElement for SliderTrack {}

impl RenderOnce for SliderTrack {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let disabled = self.disabled;
        let state_bounds = self.state.clone();
        let state_down = self.state.clone();
        let state_drag = self.state.clone();

        let drag_listener = (!disabled).then(move || {
            let move_state = state_drag.clone();
            let up_state = state_drag;
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    let move_state = move_state.clone();
                    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                        if phase != DispatchPhase::Bubble {
                            return;
                        }
                        if move_state.read(cx).is_dragging() {
                            if ev.pressed_button == Some(MouseButton::Left) {
                                move_state.update(cx, |st, cx| st.drag_to(ev.position, cx));
                            } else {
                                move_state.update(cx, |st, cx| st.end_drag(cx));
                            }
                        }
                    });
                    let up_state = up_state.clone();
                    window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx| {
                        if phase != DispatchPhase::Bubble || ev.button != MouseButton::Left {
                            return;
                        }
                        if up_state.read(cx).is_dragging() {
                            up_state.update(cx, |st, cx| st.end_drag(cx));
                        }
                    });
                },
            )
            .absolute()
            .inset_0()
        });

        self.base
            .relative()
            .on_prepaint(move |bounds, _, cx| {
                state_bounds.update(cx, |st, _| st.set_bounds(bounds));
            })
            .when(!disabled, |el| {
                el.on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, _, cx| {
                    state_down.update(cx, |st, cx| st.begin_drag(ev.position, cx));
                })
            })
            .children(drag_listener)
    }
}

/// Visual bar container inside [`SliderTrack`].
#[derive(IntoElement)]
pub struct SliderIndicator {
    base: Stateful<Div>,
}

impl SliderIndicator {
    pub fn new(state: &Entity<SliderState>) -> Self {
        Self {
            base: div().id(("slider-indicator", state.entity_id())),
        }
    }
}

impl Styled for SliderIndicator {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl ParentElement for SliderIndicator {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.base.extend(elements);
    }
}

impl InteractiveElement for SliderIndicator {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

impl StatefulInteractiveElement for SliderIndicator {}

impl RenderOnce for SliderIndicator {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        self.base
    }
}

/// Visual thumb handle inside [`SliderIndicator`].
#[derive(IntoElement)]
pub struct SliderThumb {
    state: Entity<SliderState>,
    base: Stateful<Div>,
    disabled: bool,
}

impl SliderThumb {
    pub fn new(state: &Entity<SliderState>) -> Self {
        Self {
            state: state.clone(),
            base: div().id(("slider-thumb", state.entity_id())),
            disabled: false,
        }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl Styled for SliderThumb {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl ParentElement for SliderThumb {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.base.extend(elements);
    }
}

impl InteractiveElement for SliderThumb {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

impl StatefulInteractiveElement for SliderThumb {}

impl RenderOnce for SliderThumb {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let disabled = self.disabled;
        let state = self.state;
        self.base.when(!disabled, |el| {
            el.on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, _, cx| {
                state.update(cx, |st, cx| st.begin_drag(ev.position, cx));
                cx.stop_propagation();
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use gpui::{
        AppContext as _, Context, FocusHandle, IntoElement, Modifiers, MouseButton, Render,
        TestAppContext, VisualTestContext, div, point, px,
    };

    use super::*;
    use crate::ui::test_probe::{Probe, TestWindowExt as _};

    struct SliderFixture {
        state: Entity<SliderState>,
        focus: FocusHandle,
        _sub: gpui::Subscription,
    }

    impl Render for SliderFixture {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().p(px(20.)).child(
                SliderRoot::new(&self.state)
                    .accessibility_label("Volume")
                    .track_focus(&self.focus)
                    .w(px(200.))
                    .h(px(24.))
                    .flex()
                    .items_center()
                    .child(
                        SliderTrack::new(&self.state)
                            .w_full()
                            .h(px(24.))
                            .child(SliderIndicator::new(&self.state).w_full().h(px(6.))),
                    ),
            )
        }
    }

    #[test]
    fn slider_state_clamps_snaps_and_computes_percentage() {
        let s = SliderState::new()
            .min(0.)
            .max(200.)
            .step(5.)
            .default_value(103.);
        assert_eq!(s.value().start(), 105.);
        assert_eq!(s.value().end(), 105.);
        assert!((s.percentage().end - 0.525).abs() < 1e-5);
        assert_eq!(s.min_value(), 0.);
        assert_eq!(s.max_value(), 200.);
        assert_eq!(s.accessibility_step(), 5.);

        let clamped_hi = SliderState::new()
            .min(0.)
            .max(100.)
            .step(1.)
            .default_value(500.);
        assert_eq!(clamped_hi.value().end(), 100.);

        let clamped_lo = SliderState::new()
            .min(10.)
            .max(100.)
            .step(1.)
            .default_value(-50.);
        assert_eq!(clamped_lo.value().end(), 10.);
    }

    #[gpui::test]
    fn slider_pointer_drag_keyboard_steps_and_accesskit_role(cx: &mut TestAppContext) {
        let events = Rc::new(RefCell::new(Vec::new()));
        let recorded = Rc::clone(&events);

        let win = cx.add_window(move |_, cx| {
            let state = cx.new(|_| {
                SliderState::new()
                    .min(0.)
                    .max(100.)
                    .step(10.)
                    .default_value(20.)
            });
            let log = Rc::clone(&recorded);
            let sub = cx.subscribe(&state, move |_, _, ev: &SliderEvent, _| {
                log.borrow_mut().push(*ev);
            });
            SliderFixture {
                state,
                focus: cx.focus_handle().tab_stop(true),
                _sub: sub,
            }
        });
        let view = win.root(cx).unwrap();
        let mut visual = VisualTestContext::from_window(win.into(), cx);

        let probe = Probe::capture(&mut visual);
        let node = probe.assert_role_label("Slider", "Volume");
        assert_eq!(node.value.as_deref(), Some("20"));

        // Keyboard arrow keys step by `step` and emit Change events.
        let focus = view.read_with(&visual, |v, _| v.focus.clone());
        visual.update(|window, cx| {
            window.focus(&focus, cx);
            window.press("right", cx);
            window.press("right", cx);
            window.press("home", cx);
            window.press("end", cx);
        });
        let value = view.read_with(&visual, |v, cx| v.state.read(cx).value().end());
        assert_eq!(value, 100.);
        assert_eq!(
            *events.borrow(),
            vec![
                SliderEvent::Change(SliderValue::Single(30.)),
                SliderEvent::Change(SliderValue::Single(40.)),
                SliderEvent::Change(SliderValue::Single(0.)),
                SliderEvent::Change(SliderValue::Single(100.)),
            ]
        );

        // Pointer press at midpoint of 200px track (origin.x = 20 -> midpoint = 120) sets 50,
        // drag to 75% (origin.x + 150 = 170) sets 80 (75 snaps to 80), release emits Release.
        events.borrow_mut().clear();
        visual.simulate_mouse_down(
            point(px(120.), px(32.)),
            MouseButton::Left,
            Modifiers::default(),
        );
        visual.simulate_mouse_move(
            point(px(170.), px(32.)),
            Some(MouseButton::Left),
            Modifiers::default(),
        );
        visual.simulate_mouse_up(
            point(px(170.), px(32.)),
            MouseButton::Left,
            Modifiers::default(),
        );
        let value = view.read_with(&visual, |v, cx| v.state.read(cx).value().end());
        assert_eq!(value, 80.);
        assert_eq!(
            *events.borrow(),
            vec![
                SliderEvent::Change(SliderValue::Single(50.)),
                SliderEvent::Change(SliderValue::Single(80.)),
                SliderEvent::Release(SliderValue::Single(80.)),
            ]
        );

        // Programmatic set_value updates without emitting Change.
        events.borrow_mut().clear();
        let state = view.read_with(&visual, |v, _| v.state.clone());
        visual.update(|window, cx| {
            state.update(cx, |st, cx| st.set_value(42., window, cx));
        });
        assert_eq!(state.read_with(&visual, |st, _| st.value().end()), 40.);
        assert!(events.borrow().is_empty());
    }
}
