//! Automation test probe and headless AccessKit verifier built directly on `gpui`.
//!
//! Under `automation` or `test`, [`TestSupportExt::test_support`] wraps an element to capture its
//! path, bounds, visibility, focus, disabled state, and accessibility metadata into a per-window
//! frame store. In shipped release builds, [`TestSupportExt::test_support`] is a zero-cost
//! identity pass-through.

#[cfg(any(feature = "automation", test))]
use std::cell::RefCell;
#[cfg(any(feature = "automation", test))]
use std::collections::HashMap;
#[cfg(any(feature = "automation", test))]
use std::panic::Location;
#[cfg(any(feature = "automation", test))]
use std::rc::{Rc, Weak};

#[cfg(any(feature = "automation", test))]
use gpui::{
    A11ySubtreeBuilder, App, Bounds, Element, ElementId, FocusHandle, GlobalElementId,
    InspectorElementId, InteractiveElement, Interactivity, KeyUpEvent, Keystroke, LayoutId,
    Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels,
    PlatformInput, Role, SharedString, StatefulInteractiveElement, StyleRefinement, Styled, Window,
};

#[cfg(not(any(feature = "automation", test)))]
use gpui::{FocusHandle, SharedString};

#[cfg(any(feature = "automation", test))]
/// Snapshot of a `.test_support()` element captured during a window frame.
#[derive(Debug, Clone, PartialEq)]
pub struct ElementSnapshot {
    path: Vec<ElementId>,
    bounds: Bounds<Pixels>,
    visible: bool,
    disabled: bool,
    focused: Option<bool>,
    label: Option<SharedString>,
    value: Option<SharedString>,
    role: Option<Role>,
}

#[cfg(any(feature = "automation", test))]
impl ElementSnapshot {
    pub fn path(&self) -> &[ElementId] {
        &self.path
    }

    pub fn bounds(&self) -> Bounds<Pixels> {
        self.bounds
    }

    pub fn visible(&self) -> bool {
        self.visible
    }

    pub fn disabled(&self) -> bool {
        self.disabled
    }

    pub fn focused(&self) -> Option<bool> {
        self.focused
    }

    pub fn label(&self) -> Option<&str> {
        self.label.as_deref()
    }

    pub fn value(&self) -> Option<&str> {
        self.value.as_deref()
    }

    pub fn role(&self) -> Option<Role> {
        self.role
    }
}

/// Pairs the `WindowTextSystem` pointer with `WindowId`: two `TestAppContext`s on one thread
/// both start at `WindowId(0)`, while two windows in one `App` can share a text system.
#[cfg(any(feature = "automation", test))]
type WindowKey = (usize, gpui::WindowId);

#[cfg(any(feature = "automation", test))]
struct SnapshotData {
    path: Vec<ElementId>,
    bounds: Bounds<Pixels>,
    visible: bool,
    disabled: bool,
    focus: Option<FocusHandle>,
    label: Option<SharedString>,
    value: Option<SharedString>,
    role: Option<Role>,
}

/// Element-state entry kept alive by GPUI for as long as the element stays mounted or retained.
#[cfg(any(feature = "automation", test))]
struct Registration {
    window: WindowKey,
    id: GlobalElementId,
    data: RefCell<SnapshotData>,
}

#[cfg(any(feature = "automation", test))]
impl Drop for Registration {
    fn drop(&mut self) {
        let self_ptr: *const Registration = self;
        let _ = REGISTRIES.try_with(|registries| {
            let mut map = registries.borrow_mut();
            if let Some(entries) = map.get_mut(&self.window) {
                if entries
                    .get(&self.id)
                    .is_some_and(|weak| std::ptr::eq(weak.as_ptr(), self_ptr))
                {
                    entries.remove(&self.id);
                }
                if entries.is_empty() {
                    map.remove(&self.window);
                }
            }
        });
    }
}

#[cfg(any(feature = "automation", test))]
thread_local! {
    static REGISTRIES: RefCell<HashMap<WindowKey, HashMap<GlobalElementId, Weak<Registration>>>> =
        RefCell::new(HashMap::new());
}

#[cfg(any(feature = "automation", test))]
fn window_key(window: &Window) -> WindowKey {
    (
        Rc::as_ptr(window.text_system()) as usize,
        window.window_handle().window_id(),
    )
}

/// Kept for callers marking frame boundaries; element state now tracks mounted lifetimes directly.
#[cfg(any(feature = "automation", test))]
pub fn begin_frame(_window: &mut Window) {}

#[cfg(not(any(feature = "automation", test)))]
pub fn begin_frame(_window: &mut gpui::Window) {}

/// Returns snapshots for all mounted `.test_support()` elements in `window`, with live focus state.
#[cfg(any(feature = "automation", test))]
pub fn snapshots(window: &Window) -> Vec<ElementSnapshot> {
    let key = window_key(window);
    REGISTRIES.with(|registries| {
        let map = registries.borrow();
        let Some(entries) = map.get(&key) else {
            return Vec::new();
        };
        entries
            .values()
            .filter_map(Weak::upgrade)
            .map(|reg| {
                let data = reg.data.borrow();
                let focused = data.focus.as_ref().map(|handle| handle.is_focused(window));
                ElementSnapshot {
                    path: data.path.clone(),
                    bounds: data.bounds,
                    visible: data.visible,
                    disabled: data.disabled,
                    focused,
                    label: data.label.clone(),
                    value: data.value.clone(),
                    role: data.role,
                }
            })
            .collect()
    })
}

#[cfg(any(feature = "automation", test))]
fn register_snapshot(window: &mut Window, id: &GlobalElementId, data: SnapshotData) {
    let key = window_key(window);
    window.with_element_state(id, |existing: Option<Rc<Registration>>, _| {
        let reg = match existing {
            Some(reg) => {
                *reg.data.borrow_mut() = data;
                reg
            }
            None => Rc::new(Registration {
                window: key,
                id: id.clone(),
                data: RefCell::new(data),
            }),
        };
        REGISTRIES.with(|registries| {
            registries
                .borrow_mut()
                .entry(key)
                .or_default()
                .insert(id.clone(), Rc::downgrade(&reg));
        });
        ((), reg)
    });
}

#[cfg(any(feature = "automation", test))]
fn is_visible(bounds: Bounds<Pixels>, window: &Window) -> bool {
    if bounds.size.width <= Pixels::ZERO || bounds.size.height <= Pixels::ZERO {
        return false;
    }
    // `window.content_mask().bounds` already clips normal elements to the window viewport and
    // widens to the display room for `Deferred::beyond_window()` popups.
    let clipped = bounds.intersect(&window.content_mask().bounds);
    clipped.size.width > Pixels::ZERO && clipped.size.height > Pixels::ZERO
}

/// Element wrapper that records an [`ElementSnapshot`] when prepainted.
#[cfg(any(feature = "automation", test))]
pub struct TestSupport<E> {
    inner: E,
    focus: Option<FocusHandle>,
    disabled: bool,
    label: Option<SharedString>,
    value: Option<SharedString>,
}

#[cfg(any(feature = "automation", test))]
impl<E> TestSupport<E> {
    pub fn new(inner: E) -> Self {
        Self {
            inner,
            focus: None,
            disabled: false,
            label: None,
            value: None,
        }
    }
}

#[cfg(any(feature = "automation", test))]
impl<E: Styled> Styled for TestSupport<E> {
    fn style(&mut self) -> &mut StyleRefinement {
        self.inner.style()
    }
}

#[cfg(any(feature = "automation", test))]
impl<E: ParentElement> ParentElement for TestSupport<E> {
    fn extend(&mut self, elements: impl IntoIterator<Item = gpui::AnyElement>) {
        self.inner.extend(elements);
    }
}

#[cfg(any(feature = "automation", test))]
impl<E: InteractiveElement> InteractiveElement for TestSupport<E> {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.inner.interactivity()
    }

    fn track_focus(mut self, focus_handle: &FocusHandle) -> Self {
        self.focus = Some(focus_handle.clone());
        self.inner = self.inner.track_focus(focus_handle);
        self
    }
}

#[cfg(any(feature = "automation", test))]
impl<E: StatefulInteractiveElement> StatefulInteractiveElement for TestSupport<E> {}

#[cfg(any(feature = "automation", test))]
impl<E: Element> Element for TestSupport<E> {
    type RequestLayoutState = E::RequestLayoutState;
    type PrepaintState = E::PrepaintState;

    fn id(&self) -> Option<ElementId> {
        self.inner.id()
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        self.inner.source_location()
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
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
        let role = self.inner.a11y_role();
        let mut node = gpui::accesskit::Node::new(role.unwrap_or(Role::GenericContainer));
        self.inner.write_a11y_info(&mut node);
        let label = self
            .label
            .clone()
            .or_else(|| node.label().map(SharedString::from));
        let value = self
            .value
            .clone()
            .or_else(|| node.value().map(SharedString::from));
        let disabled = self.disabled || node.is_disabled();
        let visible = is_visible(bounds, window);

        if let Some(global_id) = id {
            register_snapshot(
                window,
                global_id,
                SnapshotData {
                    path: global_id.to_vec(),
                    bounds,
                    visible,
                    disabled,
                    focus: self.focus.clone(),
                    label,
                    value,
                    role,
                },
            );
        }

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
        if self.disabled {
            node.set_disabled();
        }
    }

    fn a11y_synthetic_children(
        &mut self,
        prepaint: &mut Self::PrepaintState,
        builder: &mut A11ySubtreeBuilder,
    ) {
        self.inner.a11y_synthetic_children(prepaint, builder);
    }
}

/// Attaches automation snapshot capture to an element under `automation` or `test`.
///
/// In shipped release builds this is a zero-cost identity pass-through.
#[cfg(any(feature = "automation", test))]
pub trait TestSupportExt: Element {
    fn test_support(self) -> TestSupport<Self> {
        TestSupport::new(self)
    }
}

#[cfg(any(feature = "automation", test))]
impl<E: Element> TestSupportExt for E {}

#[cfg(not(any(feature = "automation", test)))]
pub trait TestSupportExt: Sized {
    #[inline(always)]
    fn test_support(self) -> Self {
        self
    }
}

#[cfg(not(any(feature = "automation", test)))]
impl<E: Sized> TestSupportExt for E {}

/// Optional test-snapshot metadata annotations (no-op in shipped release builds).
pub trait TestSupportMetaExt: Sized {
    fn test_disabled(self, disabled: bool) -> Self;
    fn test_focus(self, focus: &FocusHandle) -> Self;
    fn test_label(self, label: impl Into<SharedString>) -> Self;
    fn test_value(self, value: impl Into<SharedString>) -> Self;
}

#[cfg(any(feature = "automation", test))]
impl<E> TestSupportMetaExt for TestSupport<E> {
    fn test_disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    fn test_focus(mut self, focus: &FocusHandle) -> Self {
        self.focus = Some(focus.clone());
        self
    }

    fn test_label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    fn test_value(mut self, value: impl Into<SharedString>) -> Self {
        self.value = Some(value.into());
        self
    }
}

#[cfg(not(any(feature = "automation", test)))]
impl<T: Sized> TestSupportMetaExt for T {
    #[inline(always)]
    fn test_disabled(self, _disabled: bool) -> Self {
        self
    }

    #[inline(always)]
    fn test_focus(self, _focus: &FocusHandle) -> Self {
        self
    }

    #[inline(always)]
    fn test_label(self, _label: impl Into<SharedString>) -> Self {
        self
    }

    #[inline(always)]
    fn test_value(self, _value: impl Into<SharedString>) -> Self {
        self
    }
}

/// Synthetic frame and input helpers for automation and UI tests.
#[cfg(any(feature = "automation", test))]
pub trait TestWindowExt {
    fn render_frame(&mut self, cx: &mut App);
    fn try_find(&self, id: impl Into<SharedString>) -> Option<ElementSnapshot>;
    fn find(&self, id: impl Into<SharedString>) -> ElementSnapshot;
    fn click(&mut self, id: impl Into<SharedString>, cx: &mut App);
    fn press(&mut self, key: &str, cx: &mut App);
    fn input(&mut self, text: &str, cx: &mut App);
}

#[cfg(any(feature = "automation", test))]
impl TestWindowExt for Window {
    fn render_frame(&mut self, cx: &mut App) {
        begin_frame(self);
        self.refresh();
        self.draw(cx).clear(cx);
    }

    fn try_find(&self, id: impl Into<SharedString>) -> Option<ElementSnapshot> {
        let id = id.into();
        let all = snapshots(self);
        let mut fallback = None;
        for snap in all {
            if snap
                .path()
                .last()
                .is_some_and(|last| last.to_string() == id.as_ref())
            {
                if snap.visible() {
                    return Some(snap);
                }
                if fallback.is_none() {
                    fallback = Some(snap);
                }
            }
        }
        fallback
    }

    fn find(&self, id: impl Into<SharedString>) -> ElementSnapshot {
        let id = id.into();
        self.try_find(id.clone())
            .unwrap_or_else(|| panic!("element {id:?} was not drawn"))
    }

    fn click(&mut self, id: impl Into<SharedString>, cx: &mut App) {
        let id = id.into();
        let target = match self.try_find(id.clone()) {
            Some(snap) if snap.visible() => snap,
            _ => {
                self.render_frame(cx);
                let snap = self.find(id.clone());
                assert!(snap.visible(), "element {id:?} is drawn but not visible");
                snap
            }
        };
        let at = target.bounds().center();
        let modifiers = self.modifiers();
        let events = [
            PlatformInput::MouseMove(MouseMoveEvent {
                position: at,
                pressed_button: None,
                modifiers,
            }),
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: at,
                modifiers,
                click_count: 1,
                first_mouse: false,
            }),
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: at,
                modifiers,
                click_count: 1,
            }),
        ];
        for event in events {
            self.dispatch_event(event, cx);
            self.render_frame(cx);
        }
    }

    fn press(&mut self, key: &str, cx: &mut App) {
        let keystroke = Keystroke::parse_with_os(key, cx.platform_info().os)
            .unwrap_or_else(|err| panic!("invalid keystroke {key:?}: {err}"));
        self.dispatch_keystroke(keystroke.clone(), cx);
        self.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke }), cx);
        self.render_frame(cx);
    }

    fn input(&mut self, text: &str, cx: &mut App) {
        let os = cx.platform_info().os;
        for ch in text.chars() {
            let keystroke = if ch == ' ' {
                Keystroke {
                    modifiers: Modifiers::default(),
                    key: "space".into(),
                    key_char: Some(" ".into()),
                }
            } else {
                let s = ch.to_string();
                match Keystroke::parse_with_os(&s, os) {
                    Ok(mut ks) => {
                        ks.key_char = Some(s);
                        ks
                    }
                    Err(_) => Keystroke {
                        modifiers: Modifiers::default(),
                        key: s.clone(),
                        key_char: Some(s),
                    },
                }
            };
            self.dispatch_keystroke(keystroke, cx);
        }
        self.render_frame(cx);
    }
}

/// One node parsed from `Window::debug_a11y_tree_json`.
#[cfg(test)]
#[derive(Debug, Clone, PartialEq)]
pub struct A11yNode {
    pub element_id: Option<String>,
    pub role: String,
    pub label: Option<String>,
    pub value: Option<String>,
    pub description: Option<String>,
    pub selected: Option<bool>,
    pub expanded: Option<bool>,
    pub toggled: Option<String>,
    pub focused: bool,
    pub actions: Vec<String>,
}

/// Headless accessibility and test-snapshot verifier for `#[gpui::test]`.
#[cfg(test)]
pub struct Probe {
    snapshots: Vec<ElementSnapshot>,
    nodes: Vec<A11yNode>,
}

#[cfg(test)]
impl Probe {
    /// Opens a window with `build`, activates accessibility, draws a frame, and captures both
    /// element snapshots and AccessKit nodes.
    pub fn render<V: gpui::Render + 'static>(
        cx: &mut gpui::TestAppContext,
        build: impl FnOnce(&mut Window, &mut gpui::Context<V>) -> V,
    ) -> (gpui::Entity<V>, gpui::VisualTestContext, Self) {
        let window = cx.add_window(build);
        let entity = window.root(cx).expect("window has root view");
        let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
        let probe = Self::capture(&mut visual);
        (entity, visual, probe)
    }

    /// Activates accessibility on `visual`, renders a fresh frame, and collects snapshots and
    /// AccessKit nodes.
    pub fn capture(visual: &mut gpui::VisualTestContext) -> Self {
        visual.simulate_accessibility_activation();
        let (snapshots, tree_json) = visual.update(|window, cx| {
            window.render_frame(cx);
            (snapshots(window), window.debug_a11y_tree_json())
        });
        let nodes = tree_json
            .as_deref()
            .map(parse_a11y_tree)
            .unwrap_or_default();
        Self { snapshots, nodes }
    }

    pub fn snapshots(&self) -> &[ElementSnapshot] {
        &self.snapshots
    }

    pub fn snapshot(&self, id: &str) -> Option<&ElementSnapshot> {
        self.snapshots
            .iter()
            .find(|s| s.path().last().is_some_and(|last| last.to_string() == id))
    }

    pub fn nodes(&self) -> &[A11yNode] {
        &self.nodes
    }

    pub fn by_role(&self, role: &str) -> Vec<&A11yNode> {
        self.nodes.iter().filter(|n| n.role == role).collect()
    }

    pub fn by_label(&self, label: &str) -> Option<&A11yNode> {
        self.nodes
            .iter()
            .find(|n| n.label.as_deref() == Some(label))
    }

    pub fn assert_role_label(&self, role: &str, label: &str) -> &A11yNode {
        self.nodes
            .iter()
            .find(|n| n.role == role && n.label.as_deref() == Some(label))
            .unwrap_or_else(|| {
                panic!(
                    "no AccessKit node with role={role:?} label={label:?}; saw {:?}",
                    self.nodes
                )
            })
    }

    pub fn assert_focused_label(&self, label: &str) {
        let focused = self
            .nodes
            .iter()
            .find(|n| n.focused)
            .unwrap_or_else(|| panic!("no focused AccessKit node; saw {:?}", self.nodes));
        assert_eq!(
            focused.label.as_deref(),
            Some(label),
            "expected focused node label {label:?}, got {:?}",
            focused.label
        );
    }
}

#[cfg(test)]
fn parse_a11y_tree(json: &str) -> Vec<A11yNode> {
    let Ok(root) = serde_json::from_str::<serde_json::Value>(json) else {
        return Vec::new();
    };
    let focused_key = root.get("gpui_focus").and_then(|v| v.as_str());
    let Some(nodes) = root.get("nodes").and_then(|v| v.as_object()) else {
        return Vec::new();
    };
    nodes
        .iter()
        .map(|(key, value)| {
            let aria = value.get("aria");
            let str_field = |name: &str| {
                aria.and_then(|a| a.get(name))
                    .and_then(|v| v.as_str())
                    .map(ToOwned::to_owned)
            };
            let bool_field = |name: &str| aria.and_then(|a| a.get(name)).and_then(|v| v.as_bool());
            let actions = aria
                .and_then(|a| a.get("on_action"))
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(ToOwned::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            A11yNode {
                element_id: value
                    .get("element_id")
                    .and_then(|v| v.as_str())
                    .map(ToOwned::to_owned),
                role: str_field("role").unwrap_or_default(),
                label: str_field("label"),
                value: str_field("value"),
                description: str_field("description"),
                selected: bool_field("selected"),
                expanded: bool_field("expanded"),
                toggled: str_field("toggled"),
                focused: focused_key == Some(key.as_str()),
                actions,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Context, IntoElement, Render, TestAppContext, div, px};

    struct ProbeSample {
        clicks: usize,
        show_extra: bool,
        btn_focus: FocusHandle,
    }

    impl Render for ProbeSample {
        fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let mut root = div()
                .size_full()
                .flex()
                .flex_col()
                .child(
                    div()
                        .id("sample-button")
                        .test_support()
                        .role(Role::Button)
                        .aria_label("Launch")
                        .aria_value("ready")
                        .track_focus(&self.btn_focus)
                        .w(px(120.))
                        .h(px(32.))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.clicks += 1;
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .id("disabled-button")
                        .role(Role::Button)
                        .aria_label("Disabled")
                        .w(px(80.))
                        .h(px(32.))
                        .test_support()
                        .test_disabled(true),
                );
            if self.show_extra {
                root = root.child(
                    div()
                        .id("ephemeral-chip")
                        .w(px(60.))
                        .h(px(20.))
                        .test_support(),
                );
            }
            root
        }
    }

    #[gpui::test]
    fn snapshots_click_and_accesskit_probe_work_end_to_end(cx: &mut TestAppContext) {
        let (view, mut visual, probe) = Probe::render(cx, |_, cx| ProbeSample {
            clicks: 0,
            show_extra: true,
            btn_focus: cx.focus_handle().tab_stop(true),
        });

        let snap = probe.snapshot("sample-button").expect("button snapshot");
        assert!(snap.visible());
        assert!(!snap.disabled());
        assert_eq!(snap.label(), Some("Launch"));
        assert_eq!(snap.value(), Some("ready"));
        assert_eq!(snap.role(), Some(Role::Button));
        assert_eq!(snap.focused(), Some(false));

        let disabled = probe
            .snapshot("disabled-button")
            .expect("disabled button snapshot");
        assert!(disabled.disabled());

        let node = probe.assert_role_label("Button", "Launch");
        assert_eq!(node.value.as_deref(), Some("ready"));
        assert!(!node.focused);

        // Clicking dispatches MouseMove + MouseDown + MouseUp at the center.
        visual.update(|window, cx| {
            window.click("sample-button", cx);
        });
        assert_eq!(view.read_with(&visual, |v, _| v.clicks), 1);

        // Focusing updates both the snapshot and the AccessKit tree.
        let focus = view.read_with(&visual, |v, _| v.btn_focus.clone());
        visual.update(|window, cx| window.focus(&focus, cx));
        let probe = Probe::capture(&mut visual);
        assert_eq!(
            probe.snapshot("sample-button").unwrap().focused(),
            Some(true)
        );
        probe.assert_focused_label("Launch");

        // Unmounting an element clears its stale snapshot on the next frame.
        view.update(&mut visual, |v, cx| {
            v.show_extra = false;
            cx.notify();
        });
        let probe = Probe::capture(&mut visual);
        assert!(probe.snapshot("ephemeral-chip").is_none());
    }
}
