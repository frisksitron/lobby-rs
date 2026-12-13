//! Keyboard focus trap built directly on `gpui`: keeps `Tab` and `Shift+Tab` cycling within a
//! container's focusable descendants without adding an extra layout wrapper box.

use std::panic::Location;

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, FocusHandle, Global, GlobalElementId,
    InspectorElementId, InteractiveElement, Interactivity, IntoElement, KeyBinding, KeyDownEvent,
    LayoutId, ParentElement, Pixels, StatefulInteractiveElement, StyleRefinement, Styled, Window,
    actions,
};

/// Key context active inside any [`FocusTrap`], ensuring trap bindings win over global `Tab`.
pub const FOCUS_TRAP: &str = "FocusTrap";

/// Upper bound on focus steps when searching for the next focusable descendant in a trap.
const MAX_TAB_STEPS: usize = 512;

actions!(focus_trap, [TrapTab, TrapTabPrev]);

struct FocusTrapBindings;

impl Global for FocusTrapBindings {}

/// Registers the `FocusTrap` keybindings once per `App`. Called lazily on first paint as well.
pub fn init(cx: &mut App) {
    if cx.try_global::<FocusTrapBindings>().is_some() {
        return;
    }
    cx.set_global(FocusTrapBindings);
    cx.bind_keys([
        KeyBinding::new("tab", TrapTab, Some(FOCUS_TRAP)),
        KeyBinding::new("shift-tab", TrapTabPrev, Some(FOCUS_TRAP)),
    ]);
}

/// Extension method to wrap any interactive element in a [`FocusTrap`].
pub trait FocusTrapElement: Sized + InteractiveElement + IntoElement {
    fn focus_trap(self, id: impl Into<ElementId>, focus_handle: &FocusHandle) -> FocusTrap<Self> {
        // Attach the key context and handlers to `self`'s own dispatch node so siblings outside
        // the trap never inherit `"FocusTrap"` or have `Tab` hijacked into the trap.
        let next_focus = focus_handle.clone();
        let prev_focus = focus_handle.clone();
        let fallback_focus = focus_handle.clone();
        let inner = self
            .key_context(FOCUS_TRAP)
            .on_action(move |_: &TrapTab, window, cx| {
                if next_focus.contains_focused(window, cx) {
                    step_within_trap(&next_focus, false, window, cx);
                    cx.stop_propagation();
                }
            })
            .on_action(move |_: &TrapTabPrev, window, cx| {
                if prev_focus.contains_focused(window, cx) {
                    step_within_trap(&prev_focus, true, window, cx);
                    cx.stop_propagation();
                }
            })
            .on_key_down(move |ev: &KeyDownEvent, window, cx| {
                let mods = ev.keystroke.modifiers;
                if ev.keystroke.key == "tab"
                    && !mods.control
                    && !mods.alt
                    && !mods.platform
                    && fallback_focus.contains_focused(window, cx)
                {
                    step_within_trap(&fallback_focus, mods.shift, window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }
            });
        FocusTrap {
            id: id.into(),
            inner,
        }
    }
}

impl<E: InteractiveElement + IntoElement> FocusTrapElement for E {}

/// Wrapper preserving the wrapped element's layout and styling traits while trapping `Tab` /
/// `Shift+Tab` inside `focus_handle`'s focus subtree.
pub struct FocusTrap<E> {
    id: ElementId,
    inner: E,
}

impl<E: Styled> Styled for FocusTrap<E> {
    fn style(&mut self) -> &mut StyleRefinement {
        self.inner.style()
    }
}

impl<E: ParentElement> ParentElement for FocusTrap<E> {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.inner.extend(elements);
    }
}

impl<E: InteractiveElement> InteractiveElement for FocusTrap<E> {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.inner.interactivity()
    }
}

impl<E: StatefulInteractiveElement> StatefulInteractiveElement for FocusTrap<E> {}

impl<E: IntoElement> IntoElement for FocusTrap<E> {
    type Element = FocusTrapNode;

    fn into_element(self) -> Self::Element {
        FocusTrapNode {
            id: self.id,
            inner: self.inner.into_any_element(),
        }
    }
}

/// Zero-layout-overhead element node that establishes the tab group for its subtree.
pub struct FocusTrapNode {
    id: ElementId,
    inner: AnyElement,
}

fn is_inside_trap(container: &FocusHandle, handle: &FocusHandle, window: &Window) -> bool {
    handle == container || container.contains(handle, window)
}

/// Moves keyboard focus to the first tab stop inside `container`, falling back to `container`.
pub(crate) fn focus_first_in_trap(container: &FocusHandle, window: &mut Window, cx: &mut App) {
    step_within_trap(container, false, window, cx);
}

fn step_within_trap(container: &FocusHandle, backward: bool, window: &mut Window, cx: &mut App) {
    let start = window.focused(cx);
    let mut prev = start.clone();

    for _ in 0..MAX_TAB_STEPS {
        if backward {
            window.focus_prev(cx);
        } else {
            window.focus_next(cx);
        }
        let current = window.focused(cx);
        if let Some(handle) = &current
            && is_inside_trap(container, handle, window)
        {
            return;
        }
        if current == start || current == prev {
            break;
        }
        prev = current;
    }

    // No tab stop inside the container (or only the starting one): keep focus inside the trap.
    if let Some(handle) = start
        && is_inside_trap(container, &handle, window)
    {
        window.focus(&handle, cx);
    } else {
        window.focus(container, cx);
    }
}

impl Element for FocusTrapNode {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        (self.inner.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        window.with_tab_group(Some(0), |window| {
            self.inner.prepaint(window, cx);
        });
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        init(cx);
        self.inner.paint(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::test_probe::TestWindowExt as _;
    use gpui::{Context, Render, TestAppContext, VisualTestContext, div};

    struct TrapFixture {
        outside: FocusHandle,
        trap_root: FocusHandle,
        first: FocusHandle,
        second: FocusHandle,
    }

    impl Render for TrapFixture {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .child(div().id("outside").track_focus(&self.outside))
                .child(
                    div()
                        .id("dialog")
                        .track_focus(&self.trap_root)
                        .child(div().id("first").track_focus(&self.first))
                        .child(div().id("second").track_focus(&self.second))
                        .focus_trap("dialog-trap", &self.trap_root),
                )
        }
    }

    #[gpui::test]
    fn tab_and_shift_tab_wrap_inside_focus_trap(cx: &mut TestAppContext) {
        let window = cx.add_window(|_, cx| TrapFixture {
            outside: cx.focus_handle().tab_stop(true),
            trap_root: cx.focus_handle(),
            first: cx.focus_handle().tab_stop(true),
            second: cx.focus_handle().tab_stop(true),
        });
        let view = window.root(cx).unwrap();
        let mut visual = VisualTestContext::from_window(window.into(), cx);

        let (outside, trap_root, first, second) = view.read_with(&visual, |v, _| {
            (
                v.outside.clone(),
                v.trap_root.clone(),
                v.first.clone(),
                v.second.clone(),
            )
        });

        visual.update(|window, cx| {
            window.render_frame(cx);
            window.focus(&trap_root, cx);
            window.render_frame(cx);

            // Tab enters the first trapped control, advances to second, then wraps back to first.
            window.press("tab", cx);
            assert!(first.is_focused(window));
            assert!(!outside.is_focused(window));

            window.press("tab", cx);
            assert!(second.is_focused(window));

            window.press("tab", cx);
            assert!(first.is_focused(window));
            assert!(!outside.is_focused(window));

            // Shift+Tab wraps backwards from first to second without escaping to outside.
            window.press("shift-tab", cx);
            assert!(second.is_focused(window));
            assert!(!outside.is_focused(window));

            window.press("shift-tab", cx);
            assert!(first.is_focused(window));
        });
    }

    struct EmptyTrapFixture {
        outside: FocusHandle,
        trap_root: FocusHandle,
    }

    impl Render for EmptyTrapFixture {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .child(div().id("outside").track_focus(&self.outside))
                .child(
                    div()
                        .id("empty-dialog")
                        .track_focus(&self.trap_root)
                        .focus_trap("empty-trap", &self.trap_root),
                )
        }
    }

    #[gpui::test]
    fn empty_trap_keeps_focus_on_container(cx: &mut TestAppContext) {
        let window = cx.add_window(|_, cx| EmptyTrapFixture {
            outside: cx.focus_handle().tab_stop(true),
            trap_root: cx.focus_handle(),
        });
        let view = window.root(cx).unwrap();
        let mut visual = VisualTestContext::from_window(window.into(), cx);

        let (outside, trap_root) =
            view.read_with(&visual, |v, _| (v.outside.clone(), v.trap_root.clone()));

        visual.update(|window, cx| {
            window.render_frame(cx);
            window.focus(&trap_root, cx);
            window.render_frame(cx);

            window.press("tab", cx);
            assert!(trap_root.is_focused(window));
            assert!(!outside.is_focused(window));

            window.press("shift-tab", cx);
            assert!(trap_root.is_focused(window));
            assert!(!outside.is_focused(window));
        });
    }

    #[gpui::test]
    fn sibling_outside_trap_does_not_get_yanked_into_trap_on_tab(cx: &mut TestAppContext) {
        let window = cx.add_window(|_, cx| TrapFixture {
            outside: cx.focus_handle().tab_stop(true),
            trap_root: cx.focus_handle(),
            first: cx.focus_handle().tab_stop(true),
            second: cx.focus_handle().tab_stop(true),
        });
        let view = window.root(cx).unwrap();
        let mut visual = VisualTestContext::from_window(window.into(), cx);

        let (outside, first, second) = view.read_with(&visual, |v, _| {
            (v.outside.clone(), v.first.clone(), v.second.clone())
        });

        visual.update(|window, cx| {
            window.render_frame(cx);
            window.focus(&outside, cx);
            window.render_frame(cx);

            window.press("tab", cx);
            assert!(
                !first.is_focused(window) && !second.is_focused(window),
                "tabbing from a sibling outside the trap must not be hijacked into the trap"
            );
        });
    }
}
