//! Anchored popovers and popup positioning built directly on `gpui` (`Deferred::beyond_window`).
//!
//! [`Positioner`] computes anchored coordinates with edge flipping and viewport/screen clamping,
//! and delegates layout to `gpui::anchored()` so `gpui-fast`'s `beyond_window()` popup host can
//! expand limits beyond Lobby's `480x400` window and hand off native placement on Wayland.

use std::{cell::Cell, rc::Rc};

use gpui::{
    Anchor, AnyElement, App, Bounds, Context, Deferred, DismissEvent, Edges, ElementId, Entity,
    EventEmitter, FocusHandle, Focusable, InteractiveElement as _, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, ParentElement, Pixels, Point, RenderOnce, Window, anchored,
    deferred, div, point,
};

use crate::{
    scale::u,
    ui::style::{ElementExt as _, Selectable},
};

/// Deferred draw priority for floating popovers, menus, and selects above app content and dialogs.
pub const POPUP_PRIORITY: usize = 200;

/// Default gap between a trigger and its popover when the caller does not set one.
const DEFAULT_OFFSET_PX: f32 = 4.;

/// Which side of an anchor box a [`Positioner`] prefers to place its popup on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Placement {
    Top,
    #[default]
    Bottom,
    Left,
    Right,
}

impl Placement {
    /// Returns the opposite side along the placement axis.
    pub const fn opposite(self) -> Self {
        match self {
            Self::Top => Self::Bottom,
            Self::Bottom => Self::Top,
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }
}

/// Cross-axis alignment of a popup relative to its anchor box.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Align {
    #[default]
    Start,
    Center,
    End,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum AnchorKind {
    Side {
        target: Bounds<Pixels>,
        placement: Placement,
        align: Align,
    },
    Corner {
        anchor: Anchor,
        position: Point<Pixels>,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum DeferMode {
    #[default]
    Inline,
    InWindow,
    BeyondWindow,
}

/// Maps a trigger-relative `(Placement, Align)` to `(target_corner, popup_anchor, signed_offset)`.
fn side_anchor_pair(
    placement: Placement,
    align: Align,
    gap: Pixels,
) -> (Anchor, Anchor, Point<Pixels>) {
    match (placement, align) {
        (Placement::Bottom, Align::Start) => (
            Anchor::BottomLeft,
            Anchor::TopLeft,
            point(Pixels::ZERO, gap),
        ),
        (Placement::Bottom, Align::Center) => (
            Anchor::BottomCenter,
            Anchor::TopCenter,
            point(Pixels::ZERO, gap),
        ),
        (Placement::Bottom, Align::End) => (
            Anchor::BottomRight,
            Anchor::TopRight,
            point(Pixels::ZERO, gap),
        ),
        (Placement::Top, Align::Start) => (
            Anchor::TopLeft,
            Anchor::BottomLeft,
            point(Pixels::ZERO, -gap),
        ),
        (Placement::Top, Align::Center) => (
            Anchor::TopCenter,
            Anchor::BottomCenter,
            point(Pixels::ZERO, -gap),
        ),
        (Placement::Top, Align::End) => (
            Anchor::TopRight,
            Anchor::BottomRight,
            point(Pixels::ZERO, -gap),
        ),
        (Placement::Right, Align::Start) => {
            (Anchor::TopRight, Anchor::TopLeft, point(gap, Pixels::ZERO))
        }
        (Placement::Right, Align::Center) => (
            Anchor::RightCenter,
            Anchor::LeftCenter,
            point(gap, Pixels::ZERO),
        ),
        (Placement::Right, Align::End) => (
            Anchor::BottomRight,
            Anchor::BottomLeft,
            point(gap, Pixels::ZERO),
        ),
        (Placement::Left, Align::Start) => {
            (Anchor::TopLeft, Anchor::TopRight, point(-gap, Pixels::ZERO))
        }
        (Placement::Left, Align::Center) => (
            Anchor::LeftCenter,
            Anchor::RightCenter,
            point(-gap, Pixels::ZERO),
        ),
        (Placement::Left, Align::End) => (
            Anchor::BottomLeft,
            Anchor::BottomRight,
            point(-gap, Pixels::ZERO),
        ),
    }
}

/// Converts a GPUI [`Anchor`] (which corner of the popup attaches to the trigger) into
/// `(Placement, Align)`.
pub const fn anchor_to_placement(anchor: Anchor) -> (Placement, Align) {
    match anchor {
        Anchor::TopLeft => (Placement::Bottom, Align::Start),
        Anchor::TopCenter => (Placement::Bottom, Align::Center),
        Anchor::TopRight => (Placement::Bottom, Align::End),
        Anchor::BottomLeft => (Placement::Top, Align::Start),
        Anchor::BottomCenter => (Placement::Top, Align::Center),
        Anchor::BottomRight => (Placement::Top, Align::End),
        Anchor::LeftCenter => (Placement::Right, Align::Center),
        Anchor::RightCenter => (Placement::Left, Align::Center),
    }
}

/// Anchors a popup beside a trigger box or at a point, flipping across edges and clamping within
/// the viewport or screen.
///
/// By default [`Positioner`] renders as an `Anchored` element so callers can wrap it in their own
/// `deferred(...).with_priority(POPUP_PRIORITY).beyond_window()`. Calling [`.beyond_window()`] or
/// [`.deferred()`] wraps the anchored element automatically at [`Self::priority`].
#[derive(IntoElement)]
pub struct Positioner {
    kind: AnchorKind,
    offset: Pixels,
    margin: Pixels,
    occlude: bool,
    priority: usize,
    defer_mode: DeferMode,
    children: Vec<AnyElement>,
}

impl Positioner {
    /// Places the popup against one side of `bounds` (default [`Placement::Bottom`],
    /// [`Align::Start`]).
    pub fn side(bounds: Bounds<Pixels>) -> Self {
        Self {
            kind: AnchorKind::Side {
                target: bounds,
                placement: Placement::Bottom,
                align: Align::Start,
            },
            offset: Pixels::ZERO,
            margin: Pixels::ZERO,
            occlude: false,
            priority: POPUP_PRIORITY,
            defer_mode: DeferMode::Inline,
            children: Vec::new(),
        }
    }

    /// Places the popup with its `anchor` corner at `position` in window coordinates.
    pub fn corner(anchor: Anchor, position: Point<Pixels>) -> Self {
        Self {
            kind: AnchorKind::Corner { anchor, position },
            offset: Pixels::ZERO,
            margin: Pixels::ZERO,
            occlude: false,
            priority: POPUP_PRIORITY,
            defer_mode: DeferMode::Inline,
            children: Vec::new(),
        }
    }

    /// Sets which side of the anchor box the popup prefers (no-op for [`Self::corner`]).
    pub fn placement(mut self, placement: Placement) -> Self {
        if let AnchorKind::Side {
            placement: slot, ..
        } = &mut self.kind
        {
            *slot = placement;
        }
        self
    }

    /// Sets cross-axis alignment against the anchor box (no-op for [`Self::corner`]).
    pub fn align(mut self, align: Align) -> Self {
        if let AnchorKind::Side { align: slot, .. } = &mut self.kind {
            *slot = align;
        }
        self
    }

    /// Gap along the placement axis between the anchor box and the popup.
    pub fn offset(mut self, offset: Pixels) -> Self {
        self.offset = offset;
        self
    }

    /// Minimum inset kept from the viewport or screen edges when clamping.
    pub fn margin(mut self, margin: Pixels) -> Self {
        self.margin = margin;
        self
    }

    /// Blocks pointer events behind the popup surface.
    pub fn occlude(mut self) -> Self {
        self.occlude = true;
        self
    }

    /// Deferred draw priority used when [`.beyond_window()`] or [`.deferred()`] wraps this layer.
    pub fn priority(mut self, priority: usize) -> Self {
        self.priority = priority;
        self
    }

    /// Defers this popup at [`Self::priority`] inside the window bounds.
    pub fn deferred(mut self) -> Self {
        self.defer_mode = DeferMode::InWindow;
        self
    }

    /// Defers this popup at [`Self::priority`] with `Deferred::beyond_window()` so it can escape
    /// small windows such as `480x400`.
    pub fn beyond_window(mut self) -> Self {
        self.defer_mode = DeferMode::BeyondWindow;
        self
    }

    /// Wraps this positioner into an explicit [`Deferred`] layer.
    pub fn into_deferred(mut self, beyond_window: bool) -> Deferred {
        let priority = self.priority;
        self.defer_mode = DeferMode::Inline;
        let layer = deferred(self).with_priority(priority);
        if beyond_window {
            layer.beyond_window()
        } else {
            layer
        }
    }
}

impl ParentElement for Positioner {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for Positioner {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let mut positioned = match self.kind {
            AnchorKind::Side {
                target,
                placement,
                align,
            } => {
                let (target_corner, self_anchor, offset) =
                    side_anchor_pair(placement, align, self.offset);
                anchored()
                    .attach(target, target_corner)
                    .anchor(self_anchor)
                    .offset(offset)
            }
            AnchorKind::Corner { anchor, position } => anchored().anchor(anchor).position(position),
        };

        positioned = if self.margin > Pixels::ZERO {
            positioned.snap_to_window_with_margin(Edges::all(self.margin))
        } else {
            positioned.snap_to_window()
        };

        if self.occlude {
            positioned = positioned.child(div().occlude().children(self.children));
        } else {
            positioned = positioned.children(self.children);
        }

        match self.defer_mode {
            DeferMode::Inline => positioned.into_any_element(),
            DeferMode::InWindow => deferred(positioned)
                .with_priority(self.priority)
                .into_any_element(),
            DeferMode::BeyondWindow => deferred(positioned)
                .with_priority(self.priority)
                .beyond_window()
                .into_any_element(),
        }
    }
}

type OpenChangeCallback = Rc<dyn Fn(&bool, &mut Window, &mut App)>;
type ContentBuilder =
    Rc<dyn Fn(&mut PopoverState, &mut Window, &mut Context<PopoverState>) -> AnyElement>;

/// Keyed runtime state for a [`Popover`], accessible inside `.content(|state, window, cx| ...)`
/// so content or child menus can call [`PopoverState::dismiss`].
pub struct PopoverState {
    open: bool,
    controlled: bool,
    focus_handle: FocusHandle,
    previous_focus: Option<FocusHandle>,
    trigger_bounds: Rc<Cell<Bounds<Pixels>>>,
    on_open_change: Option<OpenChangeCallback>,
}

impl EventEmitter<DismissEvent> for PopoverState {}

impl Focusable for PopoverState {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl PopoverState {
    fn new(cx: &mut Context<Self>) -> Self {
        Self {
            open: false,
            controlled: false,
            focus_handle: cx.focus_handle(),
            previous_focus: None,
            trigger_bounds: Rc::new(Cell::new(Bounds::default())),
            on_open_change: None,
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            return;
        }
        self.previous_focus = window.focused(cx);
        if !self.controlled {
            self.open = true;
        }
        window.focus(&self.focus_handle, cx);
        if let Some(cb) = self.on_open_change.clone() {
            cb(&true, window, cx);
        }
        cx.notify();
    }

    pub fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        if !self.controlled {
            self.open = false;
        }
        let moved_elsewhere =
            window.focused(cx).is_some() && !self.focus_handle.contains_focused(window, cx);
        if !moved_elsewhere && let Some(prev) = self.previous_focus.take() {
            window.focus(&prev, cx);
        } else {
            self.previous_focus = None;
        }
        if let Some(cb) = self.on_open_change.clone() {
            cb(&false, window, cx);
        }
        cx.emit(DismissEvent);
        cx.notify();
    }

    pub fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            self.dismiss(window, cx);
        } else {
            self.open(window, cx);
        }
    }

    fn sync(
        &mut self,
        controlled_open: Option<bool>,
        on_open_change: Option<OpenChangeCallback>,
        window: &Window,
        cx: &App,
    ) {
        self.on_open_change = on_open_change;
        if let Some(next) = controlled_open {
            self.controlled = true;
            if next && !self.open {
                let focused = window.focused(cx);
                if self.previous_focus.is_none() && focused.as_ref() != Some(&self.focus_handle) {
                    self.previous_focus = focused;
                }
            } else if !next && self.open {
                self.previous_focus = None;
            }
            self.open = next;
        } else {
            self.controlled = false;
        }
    }
}

/// Interactive trigger + floating content panel anchored via [`Positioner`] and wrapped in
/// [`Raised`] so nested controls step up their surface fill automatically.
#[derive(IntoElement)]
pub struct Popover {
    id: ElementId,
    placement: Placement,
    align: Align,
    offset: Option<Pixels>,
    margin: Pixels,
    beyond_window: bool,
    overlay_closable: bool,
    controlled_open: Option<bool>,
    trigger: Option<Box<dyn FnOnce(bool) -> AnyElement>>,
    content: Option<ContentBuilder>,
    on_open_change: Option<OpenChangeCallback>,
}

impl Popover {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            placement: Placement::Bottom,
            align: Align::Start,
            offset: None,
            margin: Pixels::ZERO,
            beyond_window: true,
            overlay_closable: true,
            controlled_open: None,
            trigger: None,
            content: None,
            on_open_change: None,
        }
    }

    /// Sets placement and alignment from which corner of the popover attaches to the trigger.
    pub fn anchor(mut self, anchor: Anchor) -> Self {
        let (placement, align) = anchor_to_placement(anchor);
        self.placement = placement;
        self.align = align;
        self
    }

    pub fn placement(mut self, placement: Placement) -> Self {
        self.placement = placement;
        self
    }

    pub fn align(mut self, align: Align) -> Self {
        self.align = align;
        self
    }

    pub fn offset(mut self, offset: Pixels) -> Self {
        self.offset = Some(offset);
        self
    }

    pub fn margin(mut self, margin: Pixels) -> Self {
        self.margin = margin;
        self
    }

    /// Controls whether the floating panel uses `Deferred::beyond_window()` (enabled by default).
    pub fn beyond_window(mut self, beyond_window: bool) -> Self {
        self.beyond_window = beyond_window;
        self
    }

    /// Controls whether clicking outside the panel dismisses it (enabled by default).
    pub fn overlay_closable(mut self, closable: bool) -> Self {
        self.overlay_closable = closable;
        self
    }

    /// Switches the popover to controlled open state driven by the parent.
    pub fn open(mut self, open: bool) -> Self {
        self.controlled_open = Some(open);
        self
    }

    /// Sets a [`Selectable`] trigger element whose `.selected(is_open)` tracks popover state.
    pub fn trigger<T: Selectable + IntoElement + 'static>(mut self, trigger: T) -> Self {
        self.trigger = Some(Box::new(move |open| {
            trigger.selected(open).into_any_element()
        }));
        self
    }

    /// Sets an arbitrary trigger builder receiving whether the popover is currently open.
    pub fn trigger_with(mut self, build: impl FnOnce(bool) -> AnyElement + 'static) -> Self {
        self.trigger = Some(Box::new(build));
        self
    }

    /// Sets the content rendered while the popover is open.
    pub fn content<E: IntoElement>(
        mut self,
        content: impl Fn(&mut PopoverState, &mut Window, &mut Context<PopoverState>) -> E + 'static,
    ) -> Self {
        self.content = Some(Rc::new(move |state, window, cx| {
            content(state, window, cx).into_any_element()
        }));
        self
    }

    pub fn on_open_change(
        mut self,
        callback: impl Fn(&bool, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_open_change = Some(Rc::new(callback));
        self
    }
}

impl RenderOnce for Popover {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state: Entity<PopoverState> =
            window.use_keyed_state((self.id.clone(), "state"), cx, |_, cx| {
                PopoverState::new(cx)
            });

        state.update(cx, |s, cx| {
            s.sync(self.controlled_open, self.on_open_change, window, cx);
        });

        let (is_open, focus_handle, trigger_bounds) = {
            let s = state.read(cx);
            (s.open, s.focus_handle.clone(), s.trigger_bounds.clone())
        };

        let trigger_el = self.trigger.map(|build| build(is_open));
        let bounds_sink = trigger_bounds.clone();
        let state_click = state.clone();

        let trigger_wrap = div()
            .id((self.id.clone(), "trigger"))
            .on_prepaint(move |bounds, _, _| {
                bounds_sink.set(bounds);
            })
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                state_click.update(cx, |s, cx| s.toggle(window, cx));
                cx.stop_propagation();
            })
            .on_key_down({
                let state_key = state.clone();
                move |ev: &KeyDownEvent, window, cx| {
                    if matches!(ev.keystroke.key.as_str(), "enter" | "space") {
                        state_key.update(cx, |s, cx| s.toggle(window, cx));
                        cx.stop_propagation();
                    }
                }
            })
            .children(trigger_el);

        let popup = if is_open {
            self.content.map(|build| {
                let inner = state.update(cx, |s, cx| build(s, window, cx));
                let offset = self
                    .offset
                    .unwrap_or_else(|| u(DEFAULT_OFFSET_PX).to_pixels(window.rem_size()));
                let state_esc = state.clone();
                let state_out = state.clone();
                let trigger_box = trigger_bounds.clone();
                let overlay_closable = self.overlay_closable;

                let mut panel = div()
                    .id((self.id.clone(), "panel"))
                    .track_focus(&focus_handle)
                    .occlude()
                    .on_key_down(move |ev: &KeyDownEvent, window, cx| {
                        if ev.keystroke.key == "escape" {
                            state_esc.update(cx, |s, cx| s.dismiss(window, cx));
                            cx.stop_propagation();
                        }
                    });

                if overlay_closable {
                    panel = panel.on_mouse_down_out(move |ev: &MouseDownEvent, window, cx| {
                        // Ignore clicks on the trigger itself so its own handler toggles once.
                        if trigger_box.get().contains(&ev.position) {
                            return;
                        }
                        state_out.update(cx, |s, cx| s.dismiss(window, cx));
                    });
                }

                let panel = panel.child(inner);
                Positioner::side(trigger_bounds.get())
                    .placement(self.placement)
                    .align(self.align)
                    .offset(offset)
                    .margin(self.margin)
                    .child(panel)
                    .into_deferred(self.beyond_window)
            })
        } else {
            None
        };

        div().child(trigger_wrap).children(popup)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{
        Context, Render, StatefulInteractiveElement as _, Styled as _, TestAppContext, Window, div,
        point, px,
    };

    use super::*;
    use crate::ui::{
        test_probe::{Probe, TestSupportExt as _, TestWindowExt as _},
        theme::Theme,
    };

    struct PopoverFixture;

    impl Render for PopoverFixture {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div().size_full().p(px(16.)).child(
                Popover::new("demo-popover")
                    .trigger_with(|open| {
                        div()
                            .id("pop-trigger")
                            .w(px(100.))
                            .h(px(32.))
                            .aria_expanded(open)
                            .role(gpui::Role::Button)
                            .aria_label("Open menu")
                            .test_support()
                            .into_any_element()
                    })
                    .content(move |_, _, _| {
                        div()
                            .id("pop-content")
                            .w(px(140.))
                            .h(px(60.))
                            .role(gpui::Role::Dialog)
                            .aria_label("Popover panel")
                            .test_support()
                    }),
            )
        }
    }

    #[gpui::test]
    fn popover_opens_on_click_and_dismisses_on_escape_and_outside_click(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        let (_view, mut visual, probe) = Probe::render(cx, |_, _| PopoverFixture);

        assert!(probe.snapshot("pop-content").is_none());

        // Clicking trigger opens the popover.
        visual.update(|window, cx| window.click("pop-trigger", cx));
        let probe = Probe::capture(&mut visual);
        assert!(probe.snapshot("pop-content").is_some());

        // Clicking outside dismisses it.
        visual.update(|window, cx| {
            let outside = point(px(380.), px(320.));
            let modifiers = window.modifiers();
            window.dispatch_event(
                gpui::PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Left,
                    position: outside,
                    modifiers,
                    click_count: 1,
                    first_mouse: false,
                }),
                cx,
            );
            window.render_frame(cx);
        });
        let probe = Probe::capture(&mut visual);
        assert!(probe.snapshot("pop-content").is_none());

        // Re-open and dismiss immediately with Escape.
        visual.update(|window, cx| window.click("pop-trigger", cx));
        let probe = Probe::capture(&mut visual);
        assert!(probe.snapshot("pop-content").is_some());

        visual.update(|window, cx| {
            window.press("escape", cx);
        });
        let probe = Probe::capture(&mut visual);
        assert!(probe.snapshot("pop-content").is_none());
    }
}
