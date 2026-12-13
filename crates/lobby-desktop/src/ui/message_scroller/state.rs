//! Persistent scroll state, tail-following, and same-frame Hold anchoring for `MessageScroller`.

use std::{cell::RefCell, ops::Range, rc::Rc};

use gpui::{
    Bounds, Context, FollowMode, ListAlignment, ListOffset, ListScrollEvent, ListState, Pixels,
    WeakEntity, Window,
};
use rustc_hash::FxHashMap;

use super::{
    AT_BOTTOM_EPSILON, DEFAULT_NEAR_TOP_ITEMS, DEFAULT_OVERDRAW, NearTopCallback, ScrollCallback,
    WIDTH_CHANGE_EPSILON,
};
use crate::ui::scrollbar::VerticalOverlayState;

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

/// Persistent state entity for [`MessageScroller`].
pub struct MessageScrollerState {
    weak: WeakEntity<Self>,
    pub(super) list: ListState,
    pub(super) alignment: ListAlignment,
    overdraw: Pixels,
    pub(super) scrolled_up: bool,
    visible_range: Range<usize>,
    pub(super) rendered_bounds: Rc<RefCell<FxHashMap<usize, Bounds<Pixels>>>>,
    last_viewport_width: Option<Pixels>,
    active_hold: Option<Hold>,
    pub(super) pending_center: Option<usize>,
    near_top_threshold: usize,
    near_top_armed: bool,
    on_scroll: Option<ScrollCallback>,
    on_near_top: Option<NearTopCallback>,
    pub(super) scrollbar: Rc<RefCell<VerticalOverlayState>>,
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
            scrollbar: Rc::new(RefCell::new(VerticalOverlayState::default())),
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

    pub(super) fn compute_at_bottom(&self) -> bool {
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
    pub(super) fn prepare_for_prepaint(&mut self, bounds: Bounds<Pixels>) {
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

    pub(super) fn sync_hooks(
        &mut self,
        on_scroll: Option<ScrollCallback>,
        on_near_top: Option<NearTopCallback>,
        near_top_threshold: usize,
    ) {
        self.on_scroll = on_scroll;
        self.on_near_top = on_near_top;
        self.near_top_threshold = near_top_threshold;
    }

    pub(super) fn sync_after_prepaint(&mut self, viewport: Bounds<Pixels>) {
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
