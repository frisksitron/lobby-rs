//! Bottom-anchored chat list built directly on `gpui::list` with same-frame `Hold` / `Held`
//! scroll anchoring and a paint-time overlay scrollbar.

use std::{
    cell::RefCell,
    ops::Range,
    panic::Location,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Context, Corners, DispatchPhase, Element, ElementId,
    Entity, FollowMode, GlobalElementId, Hitbox, HitboxBehavior, InspectorElementId, IntoElement,
    LayoutId, List, ListAlignment, ListOffset, ListScrollEvent, ListState, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels, Refineable as _,
    Role, Style, StyleRefinement, Styled, WeakEntity, Window, div, fill, list, point, px, size,
};
use rustc_hash::FxHashMap;

use crate::scale::BASE_REM;
use crate::ui::{
    scrollbar::{ScrollbarMode, offset_from_thumb_pos, thumb_geometry},
    theme::Theme,
};

/// Default overdraw above and below the viewport so scrolling stays smooth.
const DEFAULT_OVERDRAW: Pixels = px(180.); // px: list virtual overdraw margin
/// Width delta threshold that triggers same-frame remeasure + anchoring.
const WIDTH_CHANGE_EPSILON: f32 = 0.5;
/// Distance from the very bottom still considered "at bottom".
const AT_BOTTOM_EPSILON: f32 = 2.0;
/// Default item distance from index 0 that fires `on_near_top`.
const DEFAULT_NEAR_TOP_ITEMS: usize = 3;

const TRACK_W: f32 = 10.;
const THUMB_W: f32 = 6.;
const THUMB_INSET: f32 = 2.;
const MIN_THUMB: f32 = 24.;
const REVEAL_FOR: Duration = Duration::from_millis(900);

type ScrollCallback = Rc<dyn Fn(&MessageScrollEvent, &mut Window, &mut App)>;
type NearTopCallback = Rc<dyn Fn(&mut Window, &mut App)>;
type RenderRowFn = Rc<dyn Fn(usize, &mut Window, &mut App) -> AnyElement>;

/// Scroll telemetry forwarded to [`MessageScroller::on_scroll`].
#[derive(Debug, Clone)]
pub struct MessageScrollEvent {
    pub visible_range: Range<usize>,
    pub item_count: usize,
    pub is_at_bottom: bool,
    pub is_scrolled_up: bool,
    pub is_following_tail: bool,
}

/// Snapshot of the viewport's scroll anchor recorded before a mutation or resize.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hold {
    pub item_ix: usize,
    pub offset_in_item: Pixels,
    pub viewport_offset: Option<Pixels>,
    pub was_at_bottom: bool,
}

/// Handle returned by [`MessageScrollerState::hold`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Held {
    hold: Hold,
}

impl Held {
    pub const fn hold(&self) -> Hold {
        self.hold
    }

    pub const fn item_ix(&self) -> usize {
        self.hold.item_ix
    }

    pub const fn offset_in_item(&self) -> Pixels {
        self.hold.offset_in_item
    }

    pub const fn was_at_bottom(&self) -> bool {
        self.hold.was_at_bottom
    }
}

#[derive(Default)]
struct ScrollbarInteraction {
    dragging: bool,
    grab_offset: f32,
    last_offset_y: Option<f32>,
    last_activity: Option<Instant>,
    hide_scheduled_for: Option<Instant>,
}

/// Persistent state entity for [`MessageScroller`].
pub struct MessageScrollerState {
    weak: WeakEntity<Self>,
    list: ListState,
    alignment: ListAlignment,
    overdraw: Pixels,
    scrolled_up: bool,
    visible_range: Range<usize>,
    rendered_bounds: Rc<RefCell<FxHashMap<usize, Bounds<Pixels>>>>,
    last_viewport_width: Option<Pixels>,
    active_hold: Option<Hold>,
    pending_center: Option<usize>,
    near_top_threshold: usize,
    near_top_armed: bool,
    on_scroll: Option<ScrollCallback>,
    on_near_top: Option<NearTopCallback>,
    scrollbar: Rc<RefCell<ScrollbarInteraction>>,
}

impl MessageScrollerState {
    /// Creates a new scroller state with `item_count` items, bottom-aligned by default.
    pub fn new(item_count: usize, cx: &mut Context<Self>) -> Self {
        let alignment = ListAlignment::Bottom;
        let list = ListState::new(item_count, alignment, DEFAULT_OVERDRAW);
        list.set_follow_mode(FollowMode::Tail);
        let mut this = Self {
            weak: cx.weak_entity(),
            list,
            alignment,
            overdraw: DEFAULT_OVERDRAW,
            scrolled_up: false,
            visible_range: 0..0,
            rendered_bounds: Rc::new(RefCell::new(FxHashMap::default())),
            last_viewport_width: None,
            active_hold: None,
            pending_center: None,
            near_top_threshold: DEFAULT_NEAR_TOP_ITEMS,
            near_top_armed: true,
            on_scroll: None,
            on_near_top: None,
            scrollbar: Rc::new(RefCell::new(ScrollbarInteraction::default())),
        };
        this.install_scroll_handler();
        this
    }

    /// Sets top or bottom alignment on a freshly constructed state.
    pub fn with_alignment(mut self, alignment: ListAlignment) -> Self {
        if self.alignment != alignment {
            let count = self.list.item_count();
            self.alignment = alignment;
            self.list = ListState::new(count, alignment, self.overdraw);
            if alignment == ListAlignment::Bottom {
                self.list.set_follow_mode(FollowMode::Tail);
            }
            self.install_scroll_handler();
        }
        self
    }

    /// Sets the virtual overdraw margin in pixels.
    pub fn with_overdraw(mut self, overdraw: Pixels) -> Self {
        self.overdraw = overdraw;
        let count = self.list.item_count();
        self.list = ListState::new(count, self.alignment, overdraw);
        if self.alignment == ListAlignment::Bottom {
            self.list.set_follow_mode(FollowMode::Tail);
        }
        self.install_scroll_handler();
        self
    }

    fn install_scroll_handler(&mut self) {
        let weak = self.weak.clone();
        self.list
            .set_scroll_handler(move |ev: &ListScrollEvent, window, cx| {
                let _ = weak.update(cx, |this, cx| {
                    this.handle_list_scroll(ev, window, cx);
                });
            });
    }

    fn handle_list_scroll(
        &mut self,
        ev: &ListScrollEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // `gpui::List` invokes `scroll_handler` while `self.list`'s inner `RefCell` is mutably
        // borrowed, so derive scroll state from `ev` without re-borrowing `self.list`.
        self.visible_range = ev.visible_range.clone();
        let prev_scrolled_up = self.scrolled_up;
        let at_bottom = if ev.count == 0 {
            true
        } else if self.alignment == ListAlignment::Bottom {
            ev.is_following_tail || !ev.is_scrolled
        } else {
            ev.visible_range.end >= ev.count
        };
        self.scrolled_up = !at_bottom;

        let scroll_event = MessageScrollEvent {
            visible_range: ev.visible_range.clone(),
            item_count: ev.count,
            is_at_bottom: at_bottom,
            is_scrolled_up: self.scrolled_up,
            is_following_tail: ev.is_following_tail,
        };
        if let Some(cb) = self.on_scroll.clone() {
            cb(&scroll_event, window, cx);
        }

        if ev.count > 0 && ev.visible_range.start <= self.near_top_threshold {
            if self.near_top_armed {
                self.near_top_armed = false;
                if let Some(cb) = self.on_near_top.clone() {
                    cb(window, cx);
                }
            }
        } else if ev.visible_range.start > self.near_top_threshold {
            self.near_top_armed = true;
        }

        if self.scrolled_up != prev_scrolled_up {
            cx.notify();
        }
    }

    fn compute_at_bottom(&self) -> bool {
        if self.list.item_count() == 0 {
            return true;
        }
        if self.list.is_following_tail() {
            return true;
        }
        if let Some(at_end) = self.list.is_scrolled_to_end() {
            return at_end;
        }
        let max_y = f32::from(self.list.max_offset_for_scrollbar().y);
        if max_y <= AT_BOTTOM_EPSILON {
            return true;
        }
        let offset_y = f32::from(self.list.scroll_px_offset_for_scrollbar().y);
        (max_y + offset_y) <= AT_BOTTOM_EPSILON
    }

    /// Number of items currently registered with the scroller.
    pub fn item_count(&self) -> usize {
        self.list.item_count()
    }

    /// Returns `true` when the user has scrolled away from the bottom.
    pub fn is_scrolled_up(&self) -> bool {
        if self.list.item_count() == 0 {
            return false;
        }
        self.scrolled_up && !self.list.is_following_tail()
    }

    /// Returns `true` when the viewport is pinned to or sitting at the bottom.
    pub fn is_at_bottom(&self) -> bool {
        !self.is_scrolled_up()
    }

    /// Returns `true` when tail-following is actively engaged.
    pub fn is_following_tail(&self) -> bool {
        self.list.is_following_tail()
    }

    /// Current logical top item index and pixel offset within that item.
    pub fn logical_scroll_top(&self) -> ListOffset {
        self.list.logical_scroll_top()
    }

    /// First visible item index, or `None` when empty.
    pub fn top_visible_item(&self) -> Option<usize> {
        let count = self.list.item_count();
        if count == 0 {
            return None;
        }
        let top = self.list.logical_scroll_top();
        if top.item_ix < count {
            Some(top.item_ix)
        } else if !self.visible_range.is_empty() {
            Some(self.visible_range.start.min(count - 1))
        } else {
            Some(count - 1)
        }
    }

    /// Last observed range of visible items.
    pub fn visible_range(&self) -> Range<usize> {
        self.visible_range.clone()
    }

    /// Underlying GPUI [`ListState`].
    pub fn list_state(&self) -> &ListState {
        &self.list
    }

    /// Window-space bounds of item `ix` if rendered in the last frame.
    pub fn bounds_for_item(&self, ix: usize) -> Option<Bounds<Pixels>> {
        self.rendered_bounds
            .borrow()
            .get(&ix)
            .copied()
            .or_else(|| self.list.bounds_for_item(ix))
    }

    /// Window-space viewport bounds from the last frame.
    pub fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.list.viewport_bounds()
    }

    /// Pins the viewport to the bottom and resumes tail-following.
    pub fn scroll_to_end(&mut self, cx: &mut Context<Self>) {
        self.pending_center = None;
        self.active_hold = None;
        self.scrolled_up = false;
        if self.alignment == ListAlignment::Bottom {
            self.list.set_follow_mode(FollowMode::Tail);
        }
        self.list.scroll_to_end();
        cx.notify();
    }

    /// Alias for [`Self::scroll_to_end`].
    pub fn scroll_to_bottom(&mut self, cx: &mut Context<Self>) {
        self.scroll_to_end(cx);
    }

    /// Scrolls so item `ix` sits at the top of the viewport.
    pub fn scroll_to_item(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.pending_center = None;
        let count = self.list.item_count();
        if count == 0 {
            return;
        }
        let clamped = ix.min(count - 1);
        self.list.pause_following_tail();
        self.list.scroll_to(ListOffset {
            item_ix: clamped,
            offset_in_item: Pixels::ZERO,
        });
        self.scrolled_up = true;
        cx.notify();
    }

    /// Scrolls so item `ix` sits vertically centered in the viewport.
    pub fn scroll_to_item_centered(&mut self, ix: usize, cx: &mut Context<Self>) {
        let count = self.list.item_count();
        if count == 0 {
            return;
        }
        let clamped = ix.min(count - 1);
        self.list.pause_following_tail();
        self.list.scroll_to(ListOffset {
            item_ix: clamped,
            offset_in_item: Pixels::ZERO,
        });
        self.pending_center = Some(clamped);
        self.scrolled_up = true;
        cx.notify();
    }

    /// Scrolls by a relative pixel delta (negative scrolls up, positive scrolls down).
    pub fn scroll_by(&mut self, distance: Pixels, cx: &mut Context<Self>) {
        if distance == Pixels::ZERO {
            return;
        }
        self.pending_center = None;
        if distance < Pixels::ZERO {
            self.list.pause_following_tail();
            self.scrolled_up = true;
        }
        self.list.scroll_by(distance);
        if distance > Pixels::ZERO && self.compute_at_bottom() {
            self.scrolled_up = false;
            if self.alignment == ListAlignment::Bottom {
                self.list.set_follow_mode(FollowMode::Tail);
            }
        }
        cx.notify();
    }

    /// Resets the list to `item_count` items, re-pinning to the bottom when bottom-aligned.
    pub fn reset(&mut self, item_count: usize, cx: &mut Context<Self>) {
        self.pending_center = None;
        self.active_hold = None;
        self.near_top_armed = true;
        self.list.reset(item_count);
        if self.alignment == ListAlignment::Bottom {
            self.scrolled_up = false;
            self.list.set_follow_mode(FollowMode::Tail);
        }
        cx.notify();
    }

    /// Applies an incremental splice while preserving scroll anchoring for scrolled-up views and
    /// tail-following for bottom-pinned views.
    pub fn splice(&mut self, old_range: Range<usize>, count: usize, cx: &mut Context<Self>) {
        let was_following = self.list.is_following_tail() || !self.is_scrolled_up();
        let old_len = self.list.item_count();
        let is_pure_append = old_range.start == old_len && old_range.end == old_len && count > 0;

        if !was_following && !is_pure_append {
            self.list.pause_following_tail();
        }
        if !was_following && is_pure_append {
            // Freeze the current anchor before appending so scrolled-up views stay put.
            let anchor = self.list.logical_scroll_top();
            self.list.pause_following_tail();
            if anchor.item_ix < old_len {
                self.list.scroll_to(anchor);
            }
        }

        // Keep an active Hold's item index aligned across the splice.
        if let Some(hold) = self.active_hold.as_mut() {
            if old_range.end <= hold.item_ix {
                hold.item_ix = hold.item_ix - old_range.len() + count;
            } else if old_range.contains(&hold.item_ix) {
                hold.item_ix = old_range.start;
            }
        }

        self.list.splice(old_range, count);

        if was_following && self.alignment == ListAlignment::Bottom && self.active_hold.is_none() {
            self.scrolled_up = false;
            self.list.set_follow_mode(FollowMode::Tail);
            self.list.scroll_to_end();
        }
        cx.notify();
    }

    /// Alias for [`Self::splice`] matching diff-based list synchronization callers.
    pub fn sync_items(&mut self, old_range: Range<usize>, count: usize, cx: &mut Context<Self>) {
        self.splice(old_range, count, cx);
    }

    /// Marks every item for remeasurement while preserving the current anchor.
    pub fn remeasure(&mut self, cx: &mut Context<Self>) {
        let was_following = self.list.is_following_tail() || !self.is_scrolled_up();
        self.list.remeasure();
        if was_following && self.alignment == ListAlignment::Bottom {
            self.list.set_follow_mode(FollowMode::Tail);
            self.list.scroll_to_end();
        }
        cx.notify();
    }

    /// Marks a sub-range of items for remeasurement while preserving scroll position.
    pub fn remeasure_items(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        let was_following = self.list.is_following_tail() || !self.is_scrolled_up();
        self.list.remeasure_items(range);
        if was_following && self.alignment == ListAlignment::Bottom {
            self.list.set_follow_mode(FollowMode::Tail);
            self.list.scroll_to_end();
        }
        cx.notify();
    }

    /// Records a same-frame scroll anchor before mutating items or resizing content.
    ///
    /// Pass `Some(ix)` to anchor on a specific item index, or `None` to anchor on the current
    /// top visible item. Pair with [`Self::release_hold`] once the mutation finishes.
    pub fn hold(&mut self, anchor_ix: Option<usize>) -> Held {
        let was_at_bottom = self.is_at_bottom();
        let top = self.list.logical_scroll_top();
        let count = self.list.item_count();
        let viewport = self.list.viewport_bounds();
        let (item_ix, offset_in_item, viewport_offset) = match anchor_ix {
            Some(ix) => {
                let offset = if ix == top.item_ix {
                    top.offset_in_item
                } else {
                    Pixels::ZERO
                };
                let vp_off = self
                    .list
                    .bounds_for_item(ix)
                    .map(|b| b.top() - viewport.top());
                (ix, offset, vp_off)
            }
            None => {
                let ix = if top.item_ix < count {
                    top.item_ix
                } else {
                    self.visible_range.start.min(count.saturating_sub(1))
                };
                let vp_off = self
                    .list
                    .bounds_for_item(ix)
                    .map(|b| b.top() - viewport.top());
                (ix, top.offset_in_item, vp_off)
            }
        };
        let hold = Hold {
            item_ix,
            offset_in_item,
            viewport_offset,
            was_at_bottom,
        };
        self.active_hold = Some(hold);
        Held { hold }
    }

    /// Releases the active [`Hold`] and restores the exact anchor offset before the next layout.
    ///
    /// Pass `Some(new_ix)` when the anchored item moved to a new index during a splice, or `None`
    /// to use the index tracked automatically through [`Self::splice`].
    pub fn release_hold(
        &mut self,
        target_ix: Option<usize>,
        cx: &mut Context<Self>,
    ) -> Option<Hold> {
        let mut hold = self.active_hold.take()?;
        if let Some(ix) = target_ix {
            hold.item_ix = ix;
        }
        self.apply_hold(hold);
        cx.notify();
        Some(hold)
    }

    /// Active hold snapshot, if one is currently held.
    pub fn active_hold(&self) -> Option<Hold> {
        self.active_hold
    }

    /// Returns `true` when a scroll [`Hold`] is currently active.
    pub fn is_held(&self) -> bool {
        self.active_hold.is_some()
    }

    fn apply_hold(&mut self, hold: Hold) {
        let count = self.list.item_count();
        if count == 0 {
            return;
        }
        if hold.was_at_bottom && self.alignment == ListAlignment::Bottom {
            self.scrolled_up = false;
            self.list.set_follow_mode(FollowMode::Tail);
            self.list.scroll_to_end();
            return;
        }
        let ix = hold.item_ix.min(count - 1);
        let offset = match hold.viewport_offset {
            Some(vp_off) if vp_off < Pixels::ZERO => -vp_off,
            _ => hold.offset_in_item.max(Pixels::ZERO),
        };
        self.list.pause_following_tail();
        self.list.scroll_to(ListOffset {
            item_ix: ix,
            offset_in_item: offset,
        });
        self.scrolled_up = true;
    }

    /// Called by [`MessageScroller::prepaint`] right before the inner `List` lays out its rows,
    /// handling same-frame viewport width changes and active holds with zero jump.
    fn prepare_for_prepaint(&mut self, bounds: Bounds<Pixels>) {
        let width_changed = self
            .last_viewport_width
            .is_some_and(|prev| f32::from(prev - bounds.size.width).abs() > WIDTH_CHANGE_EPSILON);
        self.last_viewport_width = Some(bounds.size.width);

        if width_changed && self.list.item_count() > 0 {
            if self.is_at_bottom() && self.alignment == ListAlignment::Bottom {
                self.list.remeasure();
                self.list.set_follow_mode(FollowMode::Tail);
                self.list.scroll_to_end();
            } else {
                // `ListState::remeasure()` invalidates cached row heights and installs a
                // proportional pending anchor on the current top item in this exact layout pass.
                self.list.remeasure();
            }
        }

        if let Some(hold) = self.active_hold {
            self.apply_hold(hold);
        }
    }

    fn sync_hooks(
        &mut self,
        on_scroll: Option<ScrollCallback>,
        on_near_top: Option<NearTopCallback>,
        near_top_threshold: usize,
    ) {
        self.on_scroll = on_scroll;
        self.on_near_top = on_near_top;
        self.near_top_threshold = near_top_threshold;
    }

    fn sync_after_prepaint(&mut self, viewport: Bounds<Pixels>) {
        let count = self.list.item_count();
        if count == 0 {
            self.visible_range = 0..0;
            self.scrolled_up = false;
            return;
        }
        let mut min_vis = usize::MAX;
        let mut max_vis = 0usize;
        let mut any_vis = false;
        for (&ix, &b) in self.rendered_bounds.borrow().iter() {
            if ix < count && b.bottom() > viewport.top() && b.top() < viewport.bottom() {
                min_vis = min_vis.min(ix);
                max_vis = max_vis.max(ix);
                any_vis = true;
            }
        }
        if any_vis {
            self.visible_range = min_vis..max_vis + 1;
        }
        if self.list.is_following_tail() {
            self.scrolled_up = false;
        } else if let Some(at_end) = self.list.is_scrolled_to_end() {
            self.scrolled_up = !at_end;
        }
    }
}

/// Bottom-anchored message list with same-frame scroll anchoring and an overlay scrollbar.
pub struct MessageScroller {
    id: ElementId,
    state: Entity<MessageScrollerState>,
    render_item: RenderRowFn,
    style: StyleRefinement,
    row_style: StyleRefinement,
    list_style: StyleRefinement,
    show_jump_button: bool,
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
            show_jump_button: false,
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

    pub fn jump_button(mut self, show: bool) -> Self {
        self.show_jump_button = show;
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
    scrollbar_state: Rc<RefCell<ScrollbarInteraction>>,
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

                let mut stage1 = self.build_inner_list(
                    layout.list_state.clone(),
                    Rc::clone(&layout.rendered_bounds),
                );
                layout.rendered_bounds.borrow_mut().clear();
                stage1.layout_as_root(
                    size(
                        AvailableSpace::Definite(bounds.size.width),
                        AvailableSpace::Definite(bounds.size.height),
                    ),
                    window,
                    cx,
                );
                stage1.prepaint_at(bounds.origin, window, cx);
                layout.inner = stage1;

                let item_bounds = layout.rendered_bounds.borrow().get(&target).copied();
                if let Some(item_bounds) = item_bounds {
                    let delta = item_bounds.top() - (bounds.top() + desired_top);
                    if f32::from(delta).abs() > 0.5 {
                        layout.list_state.scroll_by(delta);
                        let mut stage2 = self.build_inner_list(
                            layout.list_state.clone(),
                            Rc::clone(&layout.rendered_bounds),
                        );
                        layout.rendered_bounds.borrow_mut().clear();
                        stage2.layout_as_root(
                            size(
                                AvailableSpace::Definite(bounds.size.width),
                                AvailableSpace::Definite(bounds.size.height),
                            ),
                            window,
                            cx,
                        );
                        stage2.prepaint_at(bounds.origin, window, cx);
                        layout.inner = stage2;
                    }
                }
            }
        }

        self.state.update(cx, |s, _| {
            s.sync_after_prepaint(bounds);
        });

        let scale = f32::from(window.rem_size()) / BASE_REM;
        let track_w = px(TRACK_W * scale); // px: overlay scrollbar track lane
        let max_y = f32::from(layout.list_state.max_offset_for_scrollbar().y);
        let track = (max_y > 0.5).then(|| {
            let rect = Bounds::new(
                point(bounds.right() - track_w, bounds.top()),
                size(track_w, bounds.size.height),
            );
            let hitbox = window.insert_hitbox(rect, HitboxBehavior::Normal);
            (rect, hitbox)
        });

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
        let sb_state = Rc::clone(&layout.scrollbar_state);
        let scale = f32::from(window.rem_size()) / BASE_REM;
        let thumb_w = px(THUMB_W * scale); // px: scrollbar thumb thickness
        let thumb_inset = px(THUMB_INSET * scale); // px: scrollbar edge inset
        let thumb_radius = thumb_w / 2.;
        let min_thumb = MIN_THUMB * scale;

        let offset_y = f32::from(list_state.scroll_px_offset_for_scrollbar().y);
        let max_y = f32::from(list_state.max_offset_for_scrollbar().y);
        let viewport_h = f32::from(bounds.size.height);

        let Some(geom) = thumb_geometry(
            viewport_h,
            max_y,
            offset_y,
            f32::from(track.size.height),
            min_thumb,
        ) else {
            return;
        };

        let now = cx.background_executor().now();
        let (dragging, recent, hide_delay) = {
            let mut st = sb_state.borrow_mut();
            if st
                .last_offset_y
                .is_some_and(|prev| (prev - offset_y).abs() > 0.5)
            {
                st.last_activity = Some(now);
            }
            st.last_offset_y = Some(offset_y);
            let elapsed = st.last_activity.map(|at| now.saturating_duration_since(at));
            let recent = elapsed.is_some_and(|d| d < REVEAL_FOR);
            let delay = if self.scrollbar_mode != ScrollbarMode::Always
                && recent
                && !st.dragging
                && st.hide_scheduled_for != st.last_activity
            {
                st.hide_scheduled_for = st.last_activity;
                elapsed.map(|d| REVEAL_FOR.saturating_sub(d))
            } else {
                None
            };
            (st.dragging, recent, delay)
        };
        if let Some(delay) = hide_delay {
            let handle = window.window_handle();
            cx.spawn(async move |cx| {
                cx.background_executor().timer(delay).await;
                let _ = handle.update(cx, |_, window, _| window.refresh());
            })
            .detach();
        }

        let hovered = hitbox.is_hovered(window);
        let show = match self.scrollbar_mode {
            ScrollbarMode::Always => true,
            ScrollbarMode::Hover | ScrollbarMode::Scrolling => hovered || dragging || recent,
        };

        let thumb_bounds = Bounds::new(
            point(
                track.right() - thumb_inset - thumb_w,
                track.top() + px(geom.offset), // px: computed thumb pixel offset
            ),
            size(thumb_w, px(geom.length)), // px: computed thumb pixel length
        );

        if show {
            let (thumb_color, thumb_hover) = cx
                .try_global::<Theme>()
                .map(|t| (t.scrollbar_thumb, t.scrollbar_thumb_hover))
                .unwrap_or_else(|| {
                    let t = Theme::default();
                    (t.scrollbar_thumb, t.scrollbar_thumb_hover)
                });
            let color = if dragging || hovered {
                thumb_hover
            } else {
                thumb_color
            };
            window.paint_quad(fill(thumb_bounds, color).corner_radii(Corners::all(thumb_radius)));
        }

        // Paint-time scrollbar drag listeners (zero cx.notify during drag unless state changes).
        let track_rect = *track;
        let list_down = list_state.clone();
        let sb_down = Rc::clone(&sb_state);
        window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble
                || ev.button != MouseButton::Left
                || !track_rect.contains(&ev.position)
            {
                return;
            }
            list_down.scrollbar_drag_started();
            let grab_offset = if thumb_bounds.contains(&ev.position) {
                f32::from(ev.position.y - thumb_bounds.top())
            } else {
                let target = f32::from(ev.position.y - track_rect.top()) - geom.length / 2.;
                let next_y = offset_from_thumb_pos(
                    target,
                    f32::from(track_rect.size.height),
                    geom.length,
                    f32::from(list_down.max_offset_for_scrollbar().y),
                );
                list_down.set_offset_from_scrollbar(point(Pixels::ZERO, px(next_y))); // px: drag
                geom.length / 2.
            };
            let mut st = sb_down.borrow_mut();
            st.dragging = true;
            st.grab_offset = grab_offset;
            window.refresh();
            cx.stop_propagation();
        });

        let list_move = list_state.clone();
        let sb_move = Rc::clone(&sb_state);
        window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, _cx| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            let (dragging, grab) = {
                let st = sb_move.borrow();
                (st.dragging, st.grab_offset)
            };
            if !dragging {
                return;
            }
            if ev.pressed_button != Some(MouseButton::Left) {
                sb_move.borrow_mut().dragging = false;
                list_move.scrollbar_drag_ended();
                return;
            }
            let pos = f32::from(ev.position.y - track_rect.top()) - grab;
            let next_y = offset_from_thumb_pos(
                pos,
                f32::from(track_rect.size.height),
                geom.length,
                f32::from(list_move.max_offset_for_scrollbar().y),
            );
            list_move.set_offset_from_scrollbar(point(Pixels::ZERO, px(next_y))); // px: drag
            window.refresh();
        });

        let list_up = list_state;
        let sb_up = sb_state;
        let entity_up = self.state.clone();
        window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || ev.button != MouseButton::Left {
                return;
            }
            let was_dragging = {
                let mut st = sb_up.borrow_mut();
                std::mem::replace(&mut st.dragging, false)
            };
            if was_dragging {
                list_up.scrollbar_drag_ended();
                entity_up.update(cx, |s, cx| {
                    let at_bottom = s.compute_at_bottom();
                    s.scrolled_up = !at_bottom;
                    if at_bottom && s.alignment == ListAlignment::Bottom {
                        s.list.set_follow_mode(FollowMode::Tail);
                    } else {
                        s.list.pause_following_tail();
                    }
                    cx.notify();
                });
                window.refresh();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::test_probe::{Probe, TestSupportExt as _, TestWindowExt as _};
    use gpui::{AppContext as _, Render, TestAppContext, px};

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
