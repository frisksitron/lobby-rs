//! Self-owned [`RadioGroup`] and [`Radio`] controls directly on `gpui`.
//!
//! Implements WAI-ARIA radio-group behavior: a single roving tab stop across the group (the
//! checked radio, or the first enabled radio when none is checked), arrow-key / Home / End
//! navigation that moves focus and selects, Space / Enter activation, AccessKit
//! `Role::RadioGroup` / `Role::RadioButton` metadata (including `position_in_set` / `size_of_set`
//! and toggled state), and `.test_support()` snapshots.

use std::{cell::RefCell, panic::Location, rc::Rc};

use gpui::{
    A11ySubtreeBuilder, AnyElement, App, Axis, Bounds, ClickEvent, Div, Element, ElementId,
    FocusHandle, GlobalElementId, InspectorElementId, InteractiveElement, Interactivity,
    IntoElement, KeyDownEvent, LayoutId, MouseButton, ParentElement, Pixels, RenderOnce, Role,
    SharedString, Stateful, StatefulInteractiveElement, StyleRefinement, Styled, Toggled, Window,
    div, prelude::FluentBuilder as _,
};

use crate::ui::test_probe::{TestSupportExt as _, TestSupportMetaExt as _};

type ChangeHandler = Rc<dyn Fn(bool, &ClickEvent, &mut Window, &mut App)>;

struct RadioEntry {
    focus: FocusHandle,
    checked: bool,
    disabled: bool,
    on_change: Option<ChangeHandler>,
}

#[derive(Default)]
struct GroupState {
    items: Vec<RadioEntry>,
    active_tab_stop: Option<usize>,
}

thread_local! {
    static ACTIVE_GROUPS: RefCell<Vec<Rc<RefCell<GroupState>>>> = const { RefCell::new(Vec::new()) };
}

fn current_group() -> Option<Rc<RefCell<GroupState>>> {
    ACTIVE_GROUPS.with(|stack| stack.borrow().last().cloned())
}

fn push_group(state: Rc<RefCell<GroupState>>) {
    ACTIVE_GROUPS.with(|stack| stack.borrow_mut().push(state));
}

fn pop_group() {
    ACTIVE_GROUPS.with(|stack| {
        stack.borrow_mut().pop();
    });
}

/// Container coordinating single-tab-stop focus and arrow-key navigation across descendant
/// [`Radio`] controls.
#[derive(IntoElement)]
pub struct RadioGroup {
    id: ElementId,
    base: Stateful<Div>,
    axis: Axis,
    aria_label: Option<SharedString>,
}

impl RadioGroup {
    pub fn new(id: impl Into<ElementId>) -> Self {
        let id = id.into();
        Self {
            id: id.clone(),
            base: div().id(id),
            axis: Axis::Vertical,
            aria_label: None,
        }
    }

    pub fn axis(mut self, axis: Axis) -> Self {
        self.axis = axis;
        self
    }

    pub fn aria_label(mut self, label: impl Into<SharedString>) -> Self {
        self.aria_label = Some(label.into());
        self
    }

    pub fn accessibility_label(self, label: impl Into<SharedString>) -> Self {
        self.aria_label(label)
    }
}

impl Styled for RadioGroup {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl ParentElement for RadioGroup {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.base.extend(elements);
    }
}

impl InteractiveElement for RadioGroup {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

impl StatefulInteractiveElement for RadioGroup {}

impl RenderOnce for RadioGroup {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let state = Rc::new(RefCell::new(GroupState::default()));
        let nav_state = Rc::clone(&state);
        let _axis = self.axis;

        let inner = self
            .base
            .role(Role::RadioGroup)
            .when_some(self.aria_label, |el, label| el.aria_label(label))
            .on_key_down(move |ev: &KeyDownEvent, window, cx| {
                let mods = ev.keystroke.modifiers;
                if mods.control || mods.alt || mods.platform {
                    return;
                }
                let direction = match ev.keystroke.key.as_str() {
                    "right" | "down" => NavMove::Next,
                    "left" | "up" => NavMove::Prev,
                    "home" => NavMove::First,
                    "end" => NavMove::Last,
                    _ => return,
                };
                if let Some((focus, handler)) = pick_target(&nav_state.borrow(), direction, window)
                {
                    window.focus(&focus, cx);
                    if let Some(on_change) = handler {
                        on_change(true, &ClickEvent::default(), window, cx);
                    }
                    cx.stop_propagation();
                }
            });

        RadioGroupNode {
            id: self.id,
            state,
            inner,
        }
        .test_support()
    }
}

#[derive(Clone, Copy)]
enum NavMove {
    Next,
    Prev,
    First,
    Last,
}

fn pick_target(
    group: &GroupState,
    direction: NavMove,
    window: &Window,
) -> Option<(FocusHandle, Option<ChangeHandler>)> {
    let enabled: Vec<usize> = group
        .items
        .iter()
        .enumerate()
        .filter(|(_, item)| !item.disabled)
        .map(|(ix, _)| ix)
        .collect();
    if enabled.is_empty() {
        return None;
    }

    let current = enabled
        .iter()
        .position(|&ix| group.items[ix].focus.is_focused(window))
        .or_else(|| enabled.iter().position(|&ix| group.items[ix].checked));

    let next_pos = match direction {
        NavMove::First => 0,
        NavMove::Last => enabled.len() - 1,
        NavMove::Next => match current {
            Some(pos) => (pos + 1) % enabled.len(),
            None => 0,
        },
        NavMove::Prev => match current {
            Some(pos) => (pos + enabled.len() - 1) % enabled.len(),
            None => enabled.len() - 1,
        },
    };

    let target = &group.items[enabled[next_pos]];
    let handler = (!target.checked)
        .then(|| target.on_change.clone())
        .flatten();
    Some((target.focus.clone(), handler))
}

struct RadioGroupNode {
    id: ElementId,
    state: Rc<RefCell<GroupState>>,
    inner: Stateful<Div>,
}

impl Element for RadioGroupNode {
    type RequestLayoutState = <Stateful<Div> as Element>::RequestLayoutState;
    type PrepaintState = <Stateful<Div> as Element>::PrepaintState;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        self.state.borrow_mut().items.clear();
        push_group(Rc::clone(&self.state));
        let result = self.inner.request_layout(id, inspector_id, window, cx);
        pop_group();

        let mut st = self.state.borrow_mut();
        st.active_tab_stop = st
            .items
            .iter()
            .position(|r| r.checked && !r.disabled)
            .or_else(|| st.items.iter().position(|r| !r.disabled));
        result
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        push_group(Rc::clone(&self.state));
        let result = self
            .inner
            .prepaint(id, inspector_id, bounds, request_layout, window, cx);
        pop_group();
        result
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.inner.paint(
            id,
            inspector_id,
            bounds,
            request_layout,
            prepaint,
            window,
            cx,
        );
    }

    fn a11y_role(&self) -> Option<Role> {
        self.inner.a11y_role()
    }

    fn write_a11y_info(&self, node: &mut gpui::accesskit::Node) {
        self.inner.write_a11y_info(node);
    }

    fn a11y_synthetic_children(
        &mut self,
        prepaint: &mut Self::PrepaintState,
        builder: &mut A11ySubtreeBuilder,
    ) {
        Element::a11y_synthetic_children(&mut self.inner, prepaint, builder);
    }
}

/// Individual radio option used inside a [`RadioGroup`].
#[derive(IntoElement)]
pub struct Radio {
    id: ElementId,
    base: Stateful<Div>,
    focus: Option<FocusHandle>,
    checked: bool,
    disabled: bool,
    accessibility_label: Option<SharedString>,
    position: Option<(usize, usize)>,
    on_change: Option<ChangeHandler>,
}

impl Radio {
    pub fn new(id: impl Into<ElementId>) -> Self {
        let id = id.into();
        Self {
            id: id.clone(),
            base: div().id(id),
            focus: None,
            checked: false,
            disabled: false,
            accessibility_label: None,
            position: None,
            on_change: None,
        }
    }

    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.accessibility_label = Some(label.into());
        self
    }

    /// Sets 1-based `(position_in_set, size_of_set)` for AccessKit screen readers.
    pub fn set_position(mut self, position: usize, size: usize) -> Self {
        self.position = Some((position, size));
        self
    }

    pub fn on_change(
        mut self,
        handler: impl Fn(bool, &ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

impl Styled for Radio {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl ParentElement for Radio {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.base.extend(elements);
    }
}

impl InteractiveElement for Radio {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }

    fn track_focus(mut self, focus_handle: &FocusHandle) -> Self {
        self.focus = Some(focus_handle.clone());
        self.base = self.base.track_focus(focus_handle);
        self
    }
}

impl StatefulInteractiveElement for Radio {}

impl RenderOnce for Radio {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let checked = self.checked;
        let disabled = self.disabled;
        let on_change = self.on_change;
        let on_click = on_change.clone();

        let focus = match self.focus {
            Some(existing) => existing,
            None => {
                let handle = window
                    .use_keyed_state((self.id.clone(), "radio-focus"), cx, |_, cx| {
                        cx.focus_handle()
                    })
                    .read(cx)
                    .clone();
                self.base = self.base.track_focus(&handle);
                handle
            }
        };

        let base = self
            .base
            .role(Role::RadioButton)
            .aria_toggled(if checked {
                Toggled::True
            } else {
                Toggled::False
            })
            .when_some(self.accessibility_label, |el, label| el.aria_label(label))
            .when(!disabled, |el| {
                el.on_mouse_down(MouseButton::Left, |_, _, _| {})
                    .on_click(move |ev, window, cx| {
                        if !checked && let Some(cb) = &on_click {
                            cb(true, ev, window, cx);
                        }
                    })
            });

        RadioNode {
            id: self.id,
            focus: focus.clone(),
            checked,
            disabled,
            position: self.position,
            on_change,
            group_index: None,
            inner: base,
        }
        .test_support()
        .test_focus(&focus)
        .test_disabled(disabled)
    }
}

struct RadioNode {
    id: ElementId,
    focus: FocusHandle,
    checked: bool,
    disabled: bool,
    position: Option<(usize, usize)>,
    on_change: Option<ChangeHandler>,
    group_index: Option<usize>,
    inner: Stateful<Div>,
}

impl Element for RadioNode {
    type RequestLayoutState = <Stateful<Div> as Element>::RequestLayoutState;
    type PrepaintState = <Stateful<Div> as Element>::PrepaintState;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        if let Some(group) = current_group() {
            let mut st = group.borrow_mut();
            let index = st.items.len();
            st.items.push(RadioEntry {
                focus: self.focus.clone(),
                checked: self.checked,
                disabled: self.disabled,
                on_change: self.on_change.clone(),
            });
            self.group_index = Some(index);
        }
        self.inner.request_layout(id, inspector_id, window, cx)
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let is_tab_stop = if self.disabled {
            false
        } else if let (Some(group), Some(index)) = (current_group(), self.group_index) {
            group.borrow().active_tab_stop == Some(index)
        } else {
            true
        };
        let inner = std::mem::replace(&mut self.inner, div().id("__radio_swap"));
        let handle = self.focus.clone().tab_stop(is_tab_stop);
        self.inner = inner.track_focus(&handle).tab_stop(is_tab_stop);
        self.inner
            .prepaint(id, inspector_id, bounds, request_layout, window, cx)
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.inner.paint(
            id,
            inspector_id,
            bounds,
            request_layout,
            prepaint,
            window,
            cx,
        );
    }

    fn a11y_role(&self) -> Option<Role> {
        self.inner.a11y_role()
    }

    fn write_a11y_info(&self, node: &mut gpui::accesskit::Node) {
        self.inner.write_a11y_info(node);
        if let Some((pos, size)) = self.position {
            node.set_position_in_set(pos);
            node.set_size_of_set(size);
        }
        if self.disabled {
            node.set_disabled();
        }
    }

    fn a11y_synthetic_children(
        &mut self,
        prepaint: &mut Self::PrepaintState,
        builder: &mut A11ySubtreeBuilder,
    ) {
        Element::a11y_synthetic_children(&mut self.inner, prepaint, builder);
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Context, Render, TestAppContext, VisualTestContext, div, px};

    use super::*;
    use crate::ui::test_probe::{Probe, TestWindowExt as _};

    struct RadioFixture {
        selected: usize,
        before: FocusHandle,
        after: FocusHandle,
        radios: [FocusHandle; 3],
    }

    impl Render for RadioFixture {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let labels = ["Voice activity", "Push to talk", "Muted"];
            let ids = ["opt-0", "opt-1", "opt-2"];
            let this = cx.entity();
            let items = (0..3).map(|ix| {
                let this = this.clone();
                Radio::new(ids[ix])
                    .checked(self.selected == ix)
                    .set_position(ix + 1, 3)
                    .accessibility_label(labels[ix])
                    .track_focus(&self.radios[ix])
                    .w(px(100.))
                    .h(px(32.))
                    .on_change(move |is_checked, _, _, cx| {
                        if is_checked {
                            this.update(cx, |this, cx| {
                                this.selected = ix;
                                cx.notify();
                            });
                        }
                    })
                    .child(labels[ix])
            });

            div()
                .size_full()
                .flex()
                .flex_col()
                .child(div().id("before").track_focus(&self.before).h(px(20.)))
                .child(
                    RadioGroup::new("input-mode")
                        .axis(Axis::Horizontal)
                        .aria_label("Input mode")
                        .flex()
                        .flex_row()
                        .children(items),
                )
                .child(div().id("after").track_focus(&self.after).h(px(20.)))
        }
    }

    #[gpui::test]
    fn radio_group_single_tab_stop_arrow_keys_and_accesskit_roles(cx: &mut TestAppContext) {
        let win = cx.add_window(|_, cx| RadioFixture {
            selected: 1,
            before: cx.focus_handle().tab_stop(true),
            after: cx.focus_handle().tab_stop(true),
            radios: [cx.focus_handle(), cx.focus_handle(), cx.focus_handle()],
        });
        let view = win.root(cx).unwrap();
        let mut visual = VisualTestContext::from_window(win.into(), cx);

        let probe = Probe::capture(&mut visual);
        probe.assert_role_label("RadioGroup", "Input mode");
        let opt0 = probe.assert_role_label("RadioButton", "Voice activity");
        assert_eq!(opt0.toggled.as_deref(), Some("False"));
        let opt1 = probe.assert_role_label("RadioButton", "Push to talk");
        assert_eq!(opt1.toggled.as_deref(), Some("True"));
        let opt2 = probe.assert_role_label("RadioButton", "Muted");
        assert_eq!(opt2.toggled.as_deref(), Some("False"));

        let (before, after, radios) = view.read_with(&visual, |v, _| {
            (v.before.clone(), v.after.clone(), v.radios.clone())
        });

        // Single tab stop: focus_next from `before` lands on the checked radio (#1), next
        // focus_next skips radio #2 and lands directly on `after`.
        visual.update(|window, cx| {
            window.focus(&before, cx);
            window.focus_next(cx);
            assert!(radios[1].is_focused(window));

            window.focus_next(cx);
            assert!(after.is_focused(window));
        });

        // Arrow keys move focus and change selection with wrap-around.
        visual.update(|window, cx| {
            window.focus(&radios[1], cx);
            window.press("right", cx);
            assert!(radios[2].is_focused(window));
        });
        assert_eq!(view.read_with(&visual, |v, _| v.selected), 2);

        visual.update(|window, cx| {
            window.press("right", cx);
            assert!(radios[0].is_focused(window));
        });
        assert_eq!(view.read_with(&visual, |v, _| v.selected), 0);

        visual.update(|window, cx| {
            window.press("left", cx);
            assert!(radios[2].is_focused(window));
        });
        assert_eq!(view.read_with(&visual, |v, _| v.selected), 2);

        // Clicking an unchecked radio selects it.
        visual.update(|window, cx| {
            window.click("opt-0", cx);
        });
        assert_eq!(view.read_with(&visual, |v, _| v.selected), 0);
    }
}
