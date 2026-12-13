//! Bottom-anchored chat list built directly on `gpui::list` with same-frame `Hold` / `Held`
//! scroll anchoring and a paint-time overlay scrollbar.

mod state;
pub use state::{Held, Hold, MessageScrollEvent, MessageScrollerState};

use std::{cell::RefCell, panic::Location, rc::Rc};

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Element, ElementId, Entity, FollowMode,
    GlobalElementId, Hitbox, InspectorElementId, IntoElement, LayoutId, List, ListAlignment,
    ListOffset, ListState, ParentElement as _, Pixels, Refineable as _, Role, Style,
    StyleRefinement, Styled, Window, div, list, point, px, size,
};
use rustc_hash::FxHashMap;

use crate::ui::scrollbar::{
    ScrollbarMode, VerticalOverlayState, VerticalOverlayTarget, paint_vertical_overlay,
    prepaint_vertical_track,
};

/// Default overdraw above and below the viewport so scrolling stays smooth.
const DEFAULT_OVERDRAW: Pixels = px(180.); // px: list virtual overdraw margin
/// Width delta threshold that triggers same-frame remeasure + anchoring.
const WIDTH_CHANGE_EPSILON: f32 = 0.5;
/// Distance from the very bottom still considered "at bottom".
const AT_BOTTOM_EPSILON: f32 = 2.0;
/// Default item distance from index 0 that fires `on_near_top`.
const DEFAULT_NEAR_TOP_ITEMS: usize = 3;

type ScrollCallback = Rc<dyn Fn(&MessageScrollEvent, &mut Window, &mut App)>;
type NearTopCallback = Rc<dyn Fn(&mut Window, &mut App)>;
type RenderRowFn = Rc<dyn Fn(usize, &mut Window, &mut App) -> AnyElement>;

/// Bottom-anchored message list with same-frame scroll anchoring and an overlay scrollbar.
pub struct MessageScroller {
    id: ElementId,
    state: Entity<MessageScrollerState>,
    render_item: RenderRowFn,
    style: StyleRefinement,
    row_style: StyleRefinement,
    list_style: StyleRefinement,
    scrollbar_mode: ScrollbarMode,
    near_top_threshold: usize,
    on_scroll: Option<ScrollCallback>,
    on_near_top: Option<NearTopCallback>,
}

impl MessageScroller {
    pub fn new(
        id: impl Into<ElementId>,
        state: Entity<MessageScrollerState>,
        render_item: impl Fn(usize, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            state,
            render_item: Rc::new(render_item),
            style: StyleRefinement::default().size_full(),
            row_style: StyleRefinement::default(),
            list_style: StyleRefinement::default(),
            scrollbar_mode: ScrollbarMode::Hover,
            near_top_threshold: DEFAULT_NEAR_TOP_ITEMS,
            on_scroll: None,
            on_near_top: None,
        }
    }

    pub fn with_row_style(mut self, style: StyleRefinement) -> Self {
        self.row_style = style;
        self
    }

    pub fn with_list_style(mut self, style: StyleRefinement) -> Self {
        self.list_style = style;
        self
    }

    pub fn scrollbar_mode(mut self, mode: ScrollbarMode) -> Self {
        self.scrollbar_mode = mode;
        self
    }

    pub fn near_top_threshold(mut self, items: usize) -> Self {
        self.near_top_threshold = items;
        self
    }

    pub fn on_scroll(
        mut self,
        handler: impl Fn(&MessageScrollEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_scroll = Some(Rc::new(handler));
        self
    }

    pub fn on_near_top(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_near_top = Some(Rc::new(handler));
        self
    }

    fn relayout_at(
        &self,
        bounds: Bounds<Pixels>,
        layout: &mut MessageScrollerLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let mut stage = self.build_inner_list(
            layout.list_state.clone(),
            Rc::clone(&layout.rendered_bounds),
        );
        layout.rendered_bounds.borrow_mut().clear();
        stage.layout_as_root(
            size(
                AvailableSpace::Definite(bounds.size.width),
                AvailableSpace::Definite(bounds.size.height),
            ),
            window,
            cx,
        );
        stage.prepaint_at(bounds.origin, window, cx);
        layout.inner = stage;
    }

    fn build_inner_list(
        &self,
        list_state: ListState,
        rendered_bounds: Rc<RefCell<FxHashMap<usize, Bounds<Pixels>>>>,
    ) -> AnyElement {
        let render_item = Rc::clone(&self.render_item);
        let row_style = self.row_style.clone();
        let has_row_style = row_style != StyleRefinement::default();
        let mut inner: List = list(list_state, move |ix, window, cx| {
            let row = render_item(ix, window, cx);
            let wrapped = if has_row_style {
                let mut wrapper = div().w_full().min_w_0();
                wrapper.style().refine(&row_style);
                wrapper.child(row).into_any_element()
            } else {
                row
            };
            RowBoundsProbe {
                ix,
                child: wrapped,
                bounds: Rc::clone(&rendered_bounds),
            }
            .into_any_element()
        });
        inner.style().refine(&self.list_style);
        inner.size_full().into_any_element()
    }
}

/// Zero-overhead row wrapper that records each rendered row's window-space bounds during prepaint
/// so `bounds_for_item` and `visible_range` stay exact even when bottom-aligned at the tail.
struct RowBoundsProbe {
    ix: usize,
    child: AnyElement,
    bounds: Rc<RefCell<FxHashMap<usize, Bounds<Pixels>>>>,
}

impl Element for RowBoundsProbe {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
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
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.bounds.borrow_mut().insert(self.ix, bounds);
        self.child.prepaint(window, cx);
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
        self.child.paint(window, cx);
    }
}

impl Styled for MessageScroller {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

pub struct MessageScrollerLayoutState {
    inner: AnyElement,
    list_state: ListState,
    rendered_bounds: Rc<RefCell<FxHashMap<usize, Bounds<Pixels>>>>,
    scrollbar_state: Rc<RefCell<VerticalOverlayState>>,
}

pub struct MessageScrollerPrepaintState {
    track: Option<(Bounds<Pixels>, Hitbox)>,
}

impl Element for MessageScroller {
    type RequestLayoutState = MessageScrollerLayoutState;
    type PrepaintState = MessageScrollerPrepaintState;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn a11y_role(&self) -> Option<Role> {
        Some(Role::List)
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let on_scroll = self.on_scroll.clone();
        let on_near_top = self.on_near_top.clone();
        let near_top_threshold = self.near_top_threshold;
        let (list_state, rendered_bounds, scrollbar_state) = self.state.update(cx, |s, _| {
            s.sync_hooks(on_scroll, on_near_top, near_top_threshold);
            (
                s.list.clone(),
                Rc::clone(&s.rendered_bounds),
                Rc::clone(&s.scrollbar),
            )
        });

        let mut inner = self.build_inner_list(list_state.clone(), Rc::clone(&rendered_bounds));
        let child_layout_id = inner.request_layout(window, cx);

        let mut style = Style::default();
        style.refine(&self.style);
        let layout_id = window.request_layout(style, [child_layout_id], cx);

        (
            layout_id,
            MessageScrollerLayoutState {
                inner,
                list_state,
                rendered_bounds,
                scrollbar_state,
            },
        )
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        // Apply same-frame width-change remeasure and active Holds BEFORE List lays out rows.
        self.state.update(cx, |s, _| {
            s.prepare_for_prepaint(bounds);
        });

        layout.rendered_bounds.borrow_mut().clear();
        layout.inner.prepaint(window, cx);

        // Two-stage centering when jumping to an item whose predecessors weren't measured yet:
        // stage 1 estimates enough rows above `target` so they get measured; stage 2 refines the
        // exact pixel offset in the same frame.
        if let Some(target) = self.state.update(cx, |s, _| s.pending_center.take()) {
            let item_h = layout
                .rendered_bounds
                .borrow()
                .get(&target)
                .map(|b| b.size.height)
                .filter(|h| *h > Pixels::ZERO);
            if let Some(item_h) = item_h {
                let desired_top = ((bounds.size.height - item_h) / 2.).max(Pixels::ZERO);
                let approx_above = (f32::from(desired_top) / f32::from(item_h)).ceil() as usize;
                let probe_start = target.saturating_sub(approx_above.saturating_add(1));
                layout.list_state.pause_following_tail();
                layout.list_state.scroll_to(ListOffset {
                    item_ix: probe_start,
                    offset_in_item: Pixels::ZERO,
                });

                self.relayout_at(bounds, layout, window, cx);

                let item_bounds = layout.rendered_bounds.borrow().get(&target).copied();
                if let Some(item_bounds) = item_bounds {
                    let delta = item_bounds.top() - (bounds.top() + desired_top);
                    if f32::from(delta).abs() > 0.5 {
                        layout.list_state.scroll_by(delta);
                        self.relayout_at(bounds, layout, window, cx);
                    }
                }
            }
        }

        self.state.update(cx, |s, _| {
            s.sync_after_prepaint(bounds);
        });

        let max_y = f32::from(layout.list_state.max_offset_for_scrollbar().y);
        let track = prepaint_vertical_track(bounds, max_y, window);

        MessageScrollerPrepaintState { track }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        layout.inner.paint(window, cx);

        let Some((track, hitbox)) = prepaint.track.as_ref() else {
            return;
        };

        let list_state = layout.list_state.clone();
        let list_max = list_state.clone();
        let list_set = list_state.clone();
        let list_start = list_state.clone();
        let list_end = list_state.clone();
        let entity_end = self.state.clone();
        let target = VerticalOverlayTarget {
            viewport_h: f32::from(bounds.size.height),
            offset_y: f32::from(list_state.scroll_px_offset_for_scrollbar().y),
            max_y: f32::from(list_state.max_offset_for_scrollbar().y),
            get_max_y: Rc::new(move || f32::from(list_max.max_offset_for_scrollbar().y)),
            set_offset_y: Rc::new(move |next_y| {
                list_set.set_offset_from_scrollbar(point(Pixels::ZERO, px(next_y))); // px: drag
            }),
            on_drag_start: Rc::new(move || list_start.scrollbar_drag_started()),
            on_drag_end: Rc::new(move |cx| {
                list_end.scrollbar_drag_ended();
                entity_end.update(cx, |s, cx| {
                    let at_bottom = s.compute_at_bottom();
                    s.scrolled_up = !at_bottom;
                    if at_bottom && s.alignment == ListAlignment::Bottom {
                        s.list.set_follow_mode(FollowMode::Tail);
                    } else {
                        s.list.pause_following_tail();
                    }
                    cx.notify();
                });
            }),
        };

        paint_vertical_overlay(
            *track,
            hitbox,
            self.scrollbar_mode,
            Rc::clone(&layout.scrollbar_state),
            target,
            window,
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::{
        Theme,
        test_probe::{Probe, TestSupportExt as _, TestWindowExt as _},
    };
    use gpui::{AppContext as _, Context, Render, TestAppContext, px};

    struct FeedHarness {
        scroller: Entity<MessageScrollerState>,
        items: Vec<String>,
        viewport_w: Pixels,
        viewport_h: Pixels,
        near_top_hits: Rc<RefCell<usize>>,
        scroll_events: Rc<RefCell<usize>>,
    }

    impl FeedHarness {
        fn new(
            count: usize,
            viewport_w: Pixels,
            viewport_h: Pixels,
            cx: &mut Context<Self>,
        ) -> Self {
            let scroller = cx.new(|cx| {
                MessageScrollerState::new(count, cx).with_alignment(ListAlignment::Bottom)
            });
            let items = (0..count).map(|i| format!("Message #{i}")).collect();
            Self {
                scroller,
                items,
                viewport_w,
                viewport_h,
                near_top_hits: Rc::new(RefCell::new(0)),
                scroll_events: Rc::new(RefCell::new(0)),
            }
        }
    }

    impl Render for FeedHarness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let items = self.items.clone();
            let width = self.viewport_w;
            let near_top = Rc::clone(&self.near_top_hits);
            let scrolled = Rc::clone(&self.scroll_events);
            div().w(self.viewport_w).h(self.viewport_h).child(
                MessageScroller::new(
                    "test-feed-scroller",
                    self.scroller.clone(),
                    move |ix, _, _| {
                        // Simulate realistic wrapping: taller rows in the narrow 480 px layout.
                        let row_h = if width <= px(500.) { px(56.) } else { px(36.) };
                        div()
                            .w_full()
                            .h(row_h)
                            .child(items[ix].clone())
                            .into_any_element()
                    },
                )
                .on_scroll(move |_, _, _| {
                    *scrolled.borrow_mut() += 1;
                })
                .on_near_top(move |_, _| {
                    *near_top.borrow_mut() += 1;
                })
                .test_support(),
            )
        }
    }

    #[gpui::test]
    fn bottom_pinned_follows_append_and_scrolled_up_stays_put(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        let (view, mut visual, probe) =
            Probe::render(cx, |_, cx| FeedHarness::new(40, px(800.), px(600.), cx));
        assert!(probe.snapshot("test-feed-scroller").is_some());

        let scroller = view.read_with(&visual, |v, _| v.scroller.clone());
        assert!(scroller.read_with(&visual, |s, _| s.is_at_bottom()));
        assert!(scroller.read_with(&visual, |s, _| s.is_following_tail()));

        // Appending while at bottom keeps following the tail and shows the newly appended item.
        view.update(&mut visual, |v, cx| {
            let old = v.items.len();
            for i in 0..5 {
                v.items.push(format!("New #{i}"));
            }
            v.scroller.update(cx, |s, cx| s.sync_items(old..old, 5, cx));
            cx.notify();
        });
        visual.update(|w, cx| w.render_frame(cx));

        assert!(scroller.read_with(&visual, |s, _| s.is_at_bottom()));
        let last_ix = view.read_with(&visual, |v, _| v.items.len() - 1);
        assert!(
            scroller.read_with(&visual, |s, _| s.bounds_for_item(last_ix).is_some()),
            "newly appended last item is visible"
        );

        // Scroll up to item 10 -> appending new messages MUST NOT pull viewport back to bottom.
        scroller.update(&mut visual, |s, cx| s.scroll_to_item(10, cx));
        visual.update(|w, cx| w.render_frame(cx));
        assert!(scroller.read_with(&visual, |s, _| s.is_scrolled_up()));
        assert_eq!(
            scroller.read_with(&visual, |s, _| s.top_visible_item()),
            Some(10)
        );
        let top_before = scroller.read_with(&visual, |s, _| s.logical_scroll_top());

        view.update(&mut visual, |v, cx| {
            let old = v.items.len();
            v.items.push("Incoming while reading".into());
            v.scroller.update(cx, |s, cx| s.splice(old..old, 1, cx));
            cx.notify();
        });
        visual.update(|w, cx| w.render_frame(cx));

        assert!(scroller.read_with(&visual, |s, _| s.is_scrolled_up()));
        assert_eq!(
            scroller.read_with(&visual, |s, _| s.logical_scroll_top()),
            top_before,
            "scrolled-up position stays fixed when new messages arrive"
        );

        // `scroll_to_bottom` re-engages bottom-pinning.
        scroller.update(&mut visual, |s, cx| s.scroll_to_bottom(cx));
        visual.update(|w, cx| w.render_frame(cx));
        assert!(scroller.read_with(&visual, |s, _| s.is_at_bottom()));
    }

    #[gpui::test]
    fn prepend_and_viewport_resize_preserve_anchor_without_jump(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        let (view, mut visual, _) =
            Probe::render(cx, |_, cx| FeedHarness::new(40, px(800.), px(600.), cx));
        let scroller = view.read_with(&visual, |v, _| v.scroller.clone());

        // Scroll to item 12, let it measure, then nudge by a mid-item pixel offset.
        scroller.update(&mut visual, |s, cx| s.scroll_to_item(12, cx));
        visual.update(|w, cx| w.render_frame(cx));
        scroller.update(&mut visual, |s, cx| s.scroll_by(px(14.), cx));
        visual.update(|w, cx| w.render_frame(cx));
        let before_offset = scroller.read_with(&visual, |s, _| s.logical_scroll_top());
        assert_eq!(before_offset.item_ix, 12);
        let before_bounds = scroller
            .read_with(&visual, |s, _| s.bounds_for_item(12))
            .expect("item 12 visible");

        // Hold + prepend 15 older messages -> item 12 moves to index 27 at the exact same pixel!
        let held = scroller.update(&mut visual, |s, _| s.hold(Some(12)));
        assert_eq!(held.item_ix(), 12);
        assert!(!held.was_at_bottom());
        view.update(&mut visual, |v, cx| {
            let mut older: Vec<String> = (0..15).map(|i| format!("Older #{i}")).collect();
            older.append(&mut v.items);
            v.items = older;
            v.scroller.update(cx, |s, cx| {
                s.splice(0..0, 15, cx);
                s.release_hold(None, cx);
            });
            cx.notify();
        });
        visual.update(|w, cx| w.render_frame(cx));

        let after_offset = scroller.read_with(&visual, |s, _| s.logical_scroll_top());
        assert_eq!(after_offset.item_ix, 27);
        let after_bounds = scroller
            .read_with(&visual, |s, _| s.bounds_for_item(27))
            .expect("shifted item 27 visible");
        assert!(
            f32::from(after_bounds.top() - before_bounds.top()).abs() <= 1.0,
            "prepended history must not shift visible message vertically: before={:?} after={:?}",
            before_bounds.top(),
            after_bounds.top()
        );

        // Resize viewport from desktop 800x600 down to small window 480x400 and back.
        view.update(&mut visual, |v, cx| {
            v.viewport_w = px(480.);
            v.viewport_h = px(400.);
            cx.notify();
        });
        visual.update(|w, cx| w.render_frame(cx));
        assert_eq!(
            scroller.read_with(&visual, |s, _| s.top_visible_item()),
            Some(27),
            "shrinking to 480x400 keeps anchored item at top"
        );
        let small_row = scroller
            .read_with(&visual, |s, _| s.bounds_for_item(27))
            .expect("item 27 remeasured at 480px");
        assert_eq!(
            small_row.size.height,
            px(56.),
            "item remeasured in same frame at new width"
        );

        // Expand back to 800x600 -> still anchored on item 27 with updated height.
        view.update(&mut visual, |v, cx| {
            v.viewport_w = px(800.);
            v.viewport_h = px(600.);
            cx.notify();
        });
        visual.update(|w, cx| w.render_frame(cx));
        assert_eq!(
            scroller.read_with(&visual, |s, _| s.top_visible_item()),
            Some(27),
            "expanding back to 800x600 keeps anchored item at top"
        );
        let wide_row = scroller
            .read_with(&visual, |s, _| s.bounds_for_item(27))
            .expect("item 27 remeasured at 800px");
        assert_eq!(wide_row.size.height, px(36.));
    }

    #[gpui::test]
    fn scroll_to_item_centered_places_target_near_viewport_middle(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        let (view, mut visual, _) =
            Probe::render(cx, |_, cx| FeedHarness::new(50, px(800.), px(600.), cx));
        let scroller = view.read_with(&visual, |v, _| v.scroller.clone());

        scroller.update(&mut visual, |s, cx| s.scroll_to_item_centered(20, cx));
        visual.update(|w, cx| w.render_frame(cx));

        let viewport = scroller.read_with(&visual, |s, _| s.viewport_bounds());
        let item_bounds = scroller
            .read_with(&visual, |s, _| s.bounds_for_item(20))
            .expect("centered item 20 visible");
        let dist = f32::from(item_bounds.center().y - viewport.center().y).abs();
        assert!(
            dist <= 20.,
            "item 20 center {:?} should sit near viewport center {:?} (diff={dist})",
            item_bounds.center().y,
            viewport.center().y
        );
    }

    #[gpui::test]
    fn wheel_scroll_updates_offset_and_preserves_anchor_across_split_splice(
        cx: &mut TestAppContext,
    ) {
        cx.update(Theme::init);
        let (view, mut visual, _) =
            Probe::render(cx, |_, cx| FeedHarness::new(33, px(480.), px(400.), cx));
        let scroller = view.read_with(&visual, |v, _| v.scroller.clone());
        let scroll_events = view.read_with(&visual, |v, _| Rc::clone(&v.scroll_events));

        scroller.update(&mut visual, |s, cx| s.scroll_to_item(16, cx));
        visual.update(|w, cx| w.render_frame(cx));

        visual.simulate_event(gpui::ScrollEvent {
            position: point(px(240.), px(200.)),
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-12.))),
            ..Default::default()
        });
        visual.update(|w, cx| w.render_frame(cx));

        let top = scroller.read_with(&visual, |s, _| s.logical_scroll_top());
        assert_eq!(top.item_ix, 16);
        assert_eq!(top.offset_in_item, px(12.));
        assert!(*scroll_events.borrow() >= 1);
        let before = scroller
            .read_with(&visual, |s, _| s.bounds_for_item(16))
            .expect("item 16 visible");

        // Split splice around the anchored row (prepend above, replace below) preserves offset.
        view.update(&mut visual, |v, cx| {
            let mut next: Vec<String> = (0..5).map(|i| format!("Older #{i}")).collect();
            next.append(&mut v.items);
            v.items = next;
            v.scroller.update(cx, |s, cx| {
                s.splice(0..16, 21, cx);
                s.splice(22..38, 16, cx);
            });
            cx.notify();
        });
        visual.update(|w, cx| w.render_frame(cx));

        let after_top = scroller.read_with(&visual, |s, _| s.logical_scroll_top());
        assert_eq!(after_top.item_ix, 21);
        assert_eq!(after_top.offset_in_item, px(12.));
        let after = scroller
            .read_with(&visual, |s, _| s.bounds_for_item(21))
            .expect("shifted item 21 visible");
        assert_eq!(after.top(), before.top());
    }
}
