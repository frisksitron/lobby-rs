//! Paint-time overlay scrollbar and horizontal scroll-wheel mask built directly on `gpui::canvas`.
//!
//! Reads `ScrollHandle::offset()`, `ScrollHandle::max_offset()`, and `ScrollHandle::bounds()` at
//! paint time with zero `cx.notify()` calls during scrolling.

mod mask;
pub use mask::ScrollableMask;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, Corners, DispatchPhase, ElementId, Hitbox, HitboxBehavior, Hsla, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, RenderOnce,
    ScrollHandle, Size, Styled as _, Window, canvas, fill, point, px, size,
};

use super::theme::{Colorize as _, Theme};

/// Default track lane width in logical pixels (scaled by the window rem size at paint time).
const DEFAULT_TRACK_W: f32 = 10.;
/// Default thumb thickness in logical pixels.
const DEFAULT_THUMB_W: f32 = 6.;
/// Default gap between the thumb and the container's edge.
const DEFAULT_THUMB_INSET: f32 = 2.;
/// Minimum thumb length so long lists remain easy to grab.
const DEFAULT_MIN_THUMB: f32 = 24.;
/// How long a `Scrolling`-mode thumb stays visible after the last scroll offset change.
const REVEAL_FOR: Duration = Duration::from_millis(900);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScrollbarAxis {
    #[default]
    Vertical,
    Horizontal,
    Both,
}

impl ScrollbarAxis {
    fn has_vertical(self) -> bool {
        matches!(self, Self::Vertical | Self::Both)
    }

    fn has_horizontal(self) -> bool {
        matches!(self, Self::Horizontal | Self::Both)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScrollbarMode {
    Always,
    #[default]
    Hover,
    Scrolling,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct TrackStyle {
    pub width: Option<Pixels>,
    pub color: Option<Hsla>,
}

impl TrackStyle {
    pub fn width(mut self, width: Pixels) -> Self {
        self.width = Some(width);
        self
    }

    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ThumbStyle {
    pub width: Option<Pixels>,
    pub inset: Option<Pixels>,
    pub radius: Option<Pixels>,
    pub min_length: Option<Pixels>,
    pub color: Option<Hsla>,
    pub hover_color: Option<Hsla>,
    pub active_color: Option<Hsla>,
}

impl ThumbStyle {
    pub fn width(mut self, width: Pixels) -> Self {
        self.width = Some(width);
        self
    }

    pub fn inset(mut self, inset: Pixels) -> Self {
        self.inset = Some(inset);
        self
    }

    pub fn radius(mut self, radius: Pixels) -> Self {
        self.radius = Some(radius);
        self
    }

    pub fn min_length(mut self, min_length: Pixels) -> Self {
        self.min_length = Some(min_length);
        self
    }

    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }

    pub fn hover_color(mut self, color: Hsla) -> Self {
        self.hover_color = Some(color);
        self
    }

    pub fn active_color(mut self, color: Hsla) -> Self {
        self.active_color = Some(color);
        self
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ScrollbarStyle {
    pub track: TrackStyle,
    pub thumb: ThumbStyle,
}

impl ScrollbarStyle {
    pub fn track(mut self, f: impl FnOnce(TrackStyle) -> TrackStyle) -> Self {
        self.track = f(self.track);
        self
    }

    pub fn thumb(mut self, f: impl FnOnce(ThumbStyle) -> ThumbStyle) -> Self {
        self.thumb = f(self.thumb);
        self
    }
}

/// Position and length of a scrollbar thumb along its track, in pixels from track start.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThumbGeometry {
    pub offset: f32,
    pub length: f32,
}

/// Computes thumb position and length for a single axis, returning `None` when there is no
/// overflow.
///
/// `scroll_offset` follows GPUI's sign convention: `0.0` at the start and `-max_offset` at the
/// end.
pub fn thumb_geometry(
    viewport: f32,
    max_offset: f32,
    scroll_offset: f32,
    track_length: f32,
    min_thumb: f32,
) -> Option<ThumbGeometry> {
    if max_offset <= 0.5 || viewport <= 0.0 || track_length <= 0.0 {
        return None;
    }
    let content = viewport + max_offset;
    let ratio = (viewport / content).clamp(0.0, 1.0);
    let min_len = min_thumb.max(0.0).min(track_length);
    let length = (track_length * ratio).clamp(min_len, track_length);
    let progress = (-scroll_offset / max_offset).clamp(0.0, 1.0);
    let travel = (track_length - length).max(0.0);
    Some(ThumbGeometry {
        offset: travel * progress,
        length,
    })
}

/// Maps a thumb start position along the track back to a GPUI scroll offset (`-max_offset..=0.0`).
pub fn offset_from_thumb_pos(
    thumb_pos: f32,
    track_length: f32,
    thumb_length: f32,
    max_offset: f32,
) -> f32 {
    if max_offset <= 0.0 {
        return 0.0;
    }
    let travel = track_length - thumb_length;
    if travel <= 0.0 {
        return 0.0;
    }
    let progress = (thumb_pos / travel).clamp(0.0, 1.0);
    -progress * max_offset
}

/// Persistent drag/activity state for a vertical overlay scrollbar hosted outside [`Scrollbar`]
/// (such as [`crate::ui::message_scroller::MessageScroller`]).
#[derive(Default)]
pub(crate) struct VerticalOverlayState {
    dragging: bool,
    grab_offset: f32,
    last_offset_y: Option<f32>,
    last_activity: Option<Instant>,
    hide_scheduled_for: Option<Instant>,
}

/// Callbacks connecting [`paint_vertical_overlay`] to an arbitrary vertical scroll backend.
pub(crate) struct VerticalOverlayTarget {
    pub viewport_h: f32,
    pub offset_y: f32,
    pub max_y: f32,
    pub get_max_y: Rc<dyn Fn() -> f32>,
    pub set_offset_y: Rc<dyn Fn(f32)>,
    pub on_drag_start: Rc<dyn Fn()>,
    pub on_drag_end: Rc<dyn Fn(&mut App)>,
}

/// Inserts the vertical overlay scrollbar track hitbox at prepaint time when `max_y` overflows.
pub(crate) fn prepaint_vertical_track(
    bounds: Bounds<Pixels>,
    max_y: f32,
    window: &mut Window,
) -> Option<(Bounds<Pixels>, Hitbox)> {
    let scale = f32::from(window.rem_size()) / crate::scale::BASE_REM;
    let track_w = px(DEFAULT_TRACK_W * scale); // px: overlay scrollbar track lane
    (max_y > 0.5).then(|| {
        let rect = Bounds::new(
            point(bounds.right() - track_w, bounds.top()),
            size(track_w, bounds.size.height),
        );
        let hitbox = window.insert_hitbox(rect, HitboxBehavior::Normal);
        (rect, hitbox)
    })
}

/// Paints a vertical overlay scrollbar thumb and wires drag listeners using Lobby's theme colors
/// and coalesced fade-out timer.
pub(crate) fn paint_vertical_overlay(
    track: Bounds<Pixels>,
    hitbox: &Hitbox,
    mode: ScrollbarMode,
    state: Rc<RefCell<VerticalOverlayState>>,
    target: VerticalOverlayTarget,
    window: &mut Window,
    cx: &mut App,
) {
    let scale = f32::from(window.rem_size()) / crate::scale::BASE_REM;
    let thumb_w = px(DEFAULT_THUMB_W * scale); // px: scrollbar thumb thickness
    let thumb_inset = px(DEFAULT_THUMB_INSET * scale); // px: scrollbar edge inset
    let thumb_radius = thumb_w / 2.;
    let min_thumb = DEFAULT_MIN_THUMB * scale;

    let Some(geom) = thumb_geometry(
        target.viewport_h,
        target.max_y,
        target.offset_y,
        f32::from(track.size.height),
        min_thumb,
    ) else {
        return;
    };

    let now = cx.background_executor().now();
    let (dragging, recent, hide_delay) = {
        let mut st = state.borrow_mut();
        if st
            .last_offset_y
            .is_some_and(|prev| (prev - target.offset_y).abs() > 0.5)
        {
            st.last_activity = Some(now);
        }
        st.last_offset_y = Some(target.offset_y);
        let elapsed = st.last_activity.map(|at| now.saturating_duration_since(at));
        let recent = elapsed.is_some_and(|d| d < REVEAL_FOR);
        let delay = if mode != ScrollbarMode::Always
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
    let show = match mode {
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
        let theme = cx.try_global::<Theme>().cloned().unwrap_or_default();
        let color = if dragging || hovered {
            theme.scrollbar_thumb_hover
        } else {
            theme.scrollbar_thumb
        };
        window.paint_quad(fill(thumb_bounds, color).corner_radii(Corners::all(thumb_radius)));
    }

    let sb_down = Rc::clone(&state);
    let get_max_down = Rc::clone(&target.get_max_y);
    let set_down = Rc::clone(&target.set_offset_y);
    let on_start = Rc::clone(&target.on_drag_start);
    window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
        if phase != DispatchPhase::Bubble
            || ev.button != MouseButton::Left
            || !track.contains(&ev.position)
        {
            return;
        }
        on_start();
        let grab_offset = if thumb_bounds.contains(&ev.position) {
            f32::from(ev.position.y - thumb_bounds.top())
        } else {
            let pos = f32::from(ev.position.y - track.top()) - geom.length / 2.;
            let next_y = offset_from_thumb_pos(
                pos,
                f32::from(track.size.height),
                geom.length,
                get_max_down(),
            );
            set_down(next_y);
            geom.length / 2.
        };
        let mut st = sb_down.borrow_mut();
        st.dragging = true;
        st.grab_offset = grab_offset;
        window.refresh();
        cx.stop_propagation();
    });

    let sb_move = Rc::clone(&state);
    let get_max_move = target.get_max_y;
    let set_move = target.set_offset_y;
    let end_move = Rc::clone(&target.on_drag_end);
    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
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
            end_move(cx);
            return;
        }
        let pos = f32::from(ev.position.y - track.top()) - grab;
        let next_y = offset_from_thumb_pos(
            pos,
            f32::from(track.size.height),
            geom.length,
            get_max_move(),
        );
        set_move(next_y);
        window.refresh();
    });

    let sb_up = state;
    let end_up = target.on_drag_end;
    window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx| {
        if phase != DispatchPhase::Bubble || ev.button != MouseButton::Left {
            return;
        }
        let was_dragging = {
            let mut st = sb_up.borrow_mut();
            std::mem::replace(&mut st.dragging, false)
        };
        if was_dragging {
            end_up(cx);
            window.refresh();
        }
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DragAxis {
    Vertical,
    Horizontal,
}

#[derive(Debug)]
struct DragSession {
    axis: DragAxis,
    grab_offset: f32,
}

impl DragAxis {
    fn coord(self, p: Point<Pixels>) -> f32 {
        match self {
            Self::Vertical => f32::from(p.y),
            Self::Horizontal => f32::from(p.x),
        }
    }

    fn size(self, s: Size<Pixels>) -> f32 {
        match self {
            Self::Vertical => f32::from(s.height),
            Self::Horizontal => f32::from(s.width),
        }
    }

    fn track_start(self, track: Bounds<Pixels>) -> f32 {
        match self {
            Self::Vertical => f32::from(track.top()),
            Self::Horizontal => f32::from(track.left()),
        }
    }

    fn thumb_start(self, thumb: Bounds<Pixels>) -> f32 {
        self.track_start(thumb)
    }

    fn max_offset(self, scroll: &ScrollHandle) -> f32 {
        self.coord(scroll.max_offset())
    }

    fn set_offset(self, scroll: &ScrollHandle, value: f32) {
        let mut cur = scroll.offset();
        match self {
            Self::Vertical => cur.y = px(value), // px: direct ScrollHandle offset
            Self::Horizontal => cur.x = px(value), // px: direct ScrollHandle offset
        }
        scroll.set_offset(cur);
    }
}

struct AxisPaintParams {
    axis: DragAxis,
    mode: ScrollbarMode,
    viewport: Size<Pixels>,
    max: Point<Pixels>,
    offset: Point<Pixels>,
    thumb_w: Pixels,
    thumb_inset: Pixels,
    thumb_radius: Pixels,
    min_thumb: f32,
    track_color: Hsla,
    thumb_color: Hsla,
    thumb_hover: Hsla,
    thumb_active: Hsla,
    dragging_axis: Option<DragAxis>,
    recently_scrolled: bool,
}

fn paint_axis_thumb(
    track_slot: Option<&(Bounds<Pixels>, Hitbox)>,
    params: &AxisPaintParams,
    window: &mut Window,
) -> Option<(Bounds<Pixels>, Bounds<Pixels>, ThumbGeometry)> {
    let (track, hitbox) = track_slot?;
    let axis = params.axis;
    let geom = thumb_geometry(
        axis.size(params.viewport),
        axis.coord(params.max),
        axis.coord(params.offset),
        axis.size(track.size),
        params.min_thumb,
    )?;
    let thumb_bounds = match axis {
        DragAxis::Vertical => Bounds::new(
            point(
                track.right() - params.thumb_inset - params.thumb_w,
                track.top() + px(geom.offset), // px: computed track pixel offset
            ),
            size(params.thumb_w, px(geom.length)), // px: computed thumb pixel length
        ),
        DragAxis::Horizontal => Bounds::new(
            point(
                track.left() + px(geom.offset), // px: computed track pixel offset
                track.bottom() - params.thumb_inset - params.thumb_w,
            ),
            size(px(geom.length), params.thumb_w), // px: computed thumb pixel length
        ),
    };
    let hovered = hitbox.is_hovered(window);
    let active = params.dragging_axis == Some(axis);
    let show = matches!(params.mode, ScrollbarMode::Always)
        || hovered
        || active
        || params.recently_scrolled;
    if show {
        if hovered || active {
            window.paint_quad(fill(*track, params.track_color));
        }
        let color = if active {
            params.thumb_active
        } else if hovered {
            params.thumb_hover
        } else {
            params.thumb_color
        };
        window
            .paint_quad(fill(thumb_bounds, color).corner_radii(Corners::all(params.thumb_radius)));
    }
    Some((*track, thumb_bounds, geom))
}

fn start_axis_drag(
    axis: DragAxis,
    thumb_info: Option<(Bounds<Pixels>, Bounds<Pixels>, ThumbGeometry)>,
    position: Point<Pixels>,
    scroll: &ScrollHandle,
) -> Option<DragSession> {
    let (track, thumb, geom) = thumb_info?;
    if !track.contains(&position) {
        return None;
    }
    let grab_offset = if thumb.contains(&position) {
        axis.coord(position) - axis.thumb_start(thumb)
    } else {
        let target = axis.coord(position) - axis.track_start(track) - geom.length / 2.0;
        let next = offset_from_thumb_pos(
            target,
            axis.size(track.size),
            geom.length,
            axis.max_offset(scroll),
        );
        axis.set_offset(scroll, next);
        geom.length / 2.0
    };
    Some(DragSession { axis, grab_offset })
}

#[derive(Debug, Default)]
struct InteractionState {
    drag: Option<DragSession>,
    last_offset: Option<Point<Pixels>>,
    last_activity: Option<Instant>,
    hide_scheduled_for: Option<Instant>,
}

/// Overlay scrollbar painted over a scrollable container via `gpui::canvas`.
#[derive(IntoElement)]
pub struct Scrollbar {
    id: Option<ElementId>,
    scroll: ScrollHandle,
    axis: ScrollbarAxis,
    mode: ScrollbarMode,
    style: ScrollbarStyle,
}

impl Scrollbar {
    pub fn new(scroll: &ScrollHandle) -> Self {
        Self {
            id: None,
            scroll: scroll.clone(),
            axis: ScrollbarAxis::Vertical,
            mode: ScrollbarMode::Hover,
            style: ScrollbarStyle::default(),
        }
    }

    pub fn vertical(scroll: &ScrollHandle) -> Self {
        Self::new(scroll).axis(ScrollbarAxis::Vertical)
    }

    pub fn horizontal(scroll: &ScrollHandle) -> Self {
        Self::new(scroll).axis(ScrollbarAxis::Horizontal)
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub fn axis(mut self, axis: ScrollbarAxis) -> Self {
        self.axis = axis;
        self
    }

    pub fn mode(mut self, mode: ScrollbarMode) -> Self {
        self.mode = mode;
        self
    }

    pub fn styles(mut self, f: impl FnOnce(ScrollbarStyle) -> ScrollbarStyle) -> Self {
        self.style = f(self.style);
        self
    }
}

struct PrepaintTracks {
    vertical: Option<(Bounds<Pixels>, Hitbox)>,
    horizontal: Option<(Bounds<Pixels>, Hitbox)>,
}

impl RenderOnce for Scrollbar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let key = self
            .id
            .unwrap_or_else(|| ElementId::Name("ui-scrollbar".into()));
        let state = window
            .use_keyed_state(key, cx, |_, _| {
                Rc::new(RefCell::new(InteractionState::default()))
            })
            .read(cx)
            .clone();

        let scale = f32::from(window.rem_size()) / crate::scale::BASE_REM;
        let track_w = self
            .style
            .track
            .width
            .unwrap_or_else(|| px(DEFAULT_TRACK_W * scale)); // px: canvas quad metrics
        let thumb_w = self
            .style
            .thumb
            .width
            .unwrap_or_else(|| px(DEFAULT_THUMB_W * scale)); // px: canvas quad metrics
        let thumb_inset = self
            .style
            .thumb
            .inset
            .unwrap_or_else(|| px(DEFAULT_THUMB_INSET * scale)); // px: canvas quad metrics
        let thumb_radius = self.style.thumb.radius.unwrap_or(thumb_w / 2.);
        let min_thumb = f32::from(
            self.style
                .thumb
                .min_length
                .unwrap_or_else(|| px(DEFAULT_MIN_THUMB * scale)), // px: canvas quad metrics
        );
        let theme = cx.try_global::<Theme>().cloned().unwrap_or_default();
        let track_color = self.style.track.color.unwrap_or(theme.hover_wash);
        let thumb_color = self.style.thumb.color.unwrap_or(theme.scrollbar_thumb);
        let thumb_hover = self
            .style
            .thumb
            .hover_color
            .unwrap_or(theme.scrollbar_thumb_hover);
        let thumb_active = self
            .style
            .thumb
            .active_color
            .unwrap_or_else(|| theme.scrollbar_thumb_hover.lighten(0.12));

        let axis = self.axis;
        let mode = self.mode;
        let scroll_prepaint = self.scroll.clone();
        let scroll_paint = self.scroll;

        canvas(
            move |bounds: Bounds<Pixels>, window: &mut Window, _cx: &mut App| {
                let max = scroll_prepaint.max_offset();
                let vertical = (axis.has_vertical() && f32::from(max.y) > 0.5).then(|| {
                    let track = Bounds::new(
                        point(bounds.right() - track_w, bounds.top()),
                        size(track_w, bounds.size.height),
                    );
                    let hitbox = window.insert_hitbox(track, HitboxBehavior::Normal);
                    (track, hitbox)
                });
                let horizontal = (axis.has_horizontal() && f32::from(max.x) > 0.5).then(|| {
                    let track = Bounds::new(
                        point(bounds.left(), bounds.bottom() - track_w),
                        size(bounds.size.width, track_w),
                    );
                    let hitbox = window.insert_hitbox(track, HitboxBehavior::Normal);
                    (track, hitbox)
                });
                PrepaintTracks {
                    vertical,
                    horizontal,
                }
            },
            move |bounds: Bounds<Pixels>,
                  tracks: PrepaintTracks,
                  window: &mut Window,
                  cx: &mut App| {
                let offset = scroll_paint.offset();
                let max = scroll_paint.max_offset();
                let viewport = scroll_paint.bounds().size;
                let viewport = Size {
                    width: if viewport.width > Pixels::ZERO {
                        viewport.width
                    } else {
                        bounds.size.width
                    },
                    height: if viewport.height > Pixels::ZERO {
                        viewport.height
                    } else {
                        bounds.size.height
                    },
                };

                let now = cx.background_executor().now();
                let (dragging_axis, recently_scrolled, hide_delay) = {
                    let mut st = state.borrow_mut();
                    if st.last_offset.is_some_and(|prev| prev != offset) {
                        st.last_activity = Some(now);
                    }
                    st.last_offset = Some(offset);
                    let elapsed = st.last_activity.map(|at| now.saturating_duration_since(at));
                    let recent = elapsed.is_some_and(|d| d < REVEAL_FOR);
                    let delay = if mode != ScrollbarMode::Always
                        && recent
                        && st.drag.is_none()
                        && st.hide_scheduled_for != st.last_activity
                    {
                        st.hide_scheduled_for = st.last_activity;
                        elapsed.map(|d| REVEAL_FOR.saturating_sub(d))
                    } else {
                        None
                    };
                    (st.drag.as_ref().map(|d| d.axis), recent, delay)
                };
                if let Some(delay) = hide_delay {
                    let handle = window.window_handle();
                    cx.spawn(async move |cx| {
                        cx.background_executor().timer(delay).await;
                        let _ = handle.update(cx, |_, window, _| window.refresh());
                    })
                    .detach();
                }

                let base_params = |axis: DragAxis| AxisPaintParams {
                    axis,
                    mode,
                    viewport,
                    max,
                    offset,
                    thumb_w,
                    thumb_inset,
                    thumb_radius,
                    min_thumb,
                    track_color,
                    thumb_color,
                    thumb_hover,
                    thumb_active,
                    dragging_axis,
                    recently_scrolled,
                };
                let v_thumb = paint_axis_thumb(
                    tracks.vertical.as_ref(),
                    &base_params(DragAxis::Vertical),
                    window,
                );
                let h_thumb = paint_axis_thumb(
                    tracks.horizontal.as_ref(),
                    &base_params(DragAxis::Horizontal),
                    window,
                );

                if v_thumb.is_none() && h_thumb.is_none() {
                    return;
                }

                // Mouse down on track or thumb starts a drag without notifying entities.
                let scroll_down = scroll_paint.clone();
                let state_down = state.clone();
                window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble || ev.button != MouseButton::Left {
                        return;
                    }
                    let session =
                        start_axis_drag(DragAxis::Vertical, v_thumb, ev.position, &scroll_down)
                            .or_else(|| {
                                start_axis_drag(
                                    DragAxis::Horizontal,
                                    h_thumb,
                                    ev.position,
                                    &scroll_down,
                                )
                            });
                    if let Some(session) = session {
                        state_down.borrow_mut().drag = Some(session);
                        window.refresh();
                        cx.stop_propagation();
                    }
                });

                let scroll_move = scroll_paint.clone();
                let state_move = state.clone();
                window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, _cx| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    let drag = {
                        let st = state_move.borrow();
                        st.drag.as_ref().map(|d| (d.axis, d.grab_offset))
                    };
                    let Some((drag_axis, grab_offset)) = drag else {
                        return;
                    };
                    if ev.pressed_button != Some(MouseButton::Left) {
                        state_move.borrow_mut().drag = None;
                        return;
                    }
                    let slot = match drag_axis {
                        DragAxis::Vertical => v_thumb,
                        DragAxis::Horizontal => h_thumb,
                    };
                    if let Some((track, _, geom)) = slot {
                        let thumb_pos = drag_axis.coord(ev.position)
                            - drag_axis.track_start(track)
                            - grab_offset;
                        let next = offset_from_thumb_pos(
                            thumb_pos,
                            drag_axis.size(track.size),
                            geom.length,
                            drag_axis.max_offset(&scroll_move),
                        );
                        drag_axis.set_offset(&scroll_move, next);
                        window.refresh();
                    }
                });

                let state_up = state.clone();
                window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, _cx| {
                    if phase != DispatchPhase::Bubble || ev.button != MouseButton::Left {
                        return;
                    }
                    if state_up.borrow_mut().drag.take().is_some() {
                        window.refresh();
                    }
                });
            },
        )
        .size_full()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_or_negative_overflow_hides_thumb() {
        assert_eq!(thumb_geometry(200.0, 0.0, 0.0, 200.0, 24.0), None);
        assert_eq!(thumb_geometry(200.0, 0.4, 0.0, 200.0, 24.0), None);
        assert_eq!(thumb_geometry(200.0, -5.0, 0.0, 200.0, 24.0), None);
        assert_eq!(thumb_geometry(0.0, 100.0, 0.0, 200.0, 24.0), None);
        assert_eq!(thumb_geometry(200.0, 100.0, 0.0, 0.0, 24.0), None);
    }

    #[test]
    fn thumb_length_clamps_to_minimum_and_track() {
        // Huge content would produce a 2 px thumb without clamping.
        let tiny = thumb_geometry(100.0, 9900.0, 0.0, 200.0, 24.0).expect("overflows");
        assert_eq!(tiny.length, 24.0);
        assert_eq!(tiny.offset, 0.0);

        // When min_thumb exceeds the track itself, clamp to track_length.
        let narrow = thumb_geometry(100.0, 400.0, -200.0, 16.0, 24.0).expect("overflows");
        assert_eq!(narrow.length, 16.0);
        assert_eq!(narrow.offset, 0.0);
    }

    #[test]
    fn thumb_offset_clamps_progress_and_roundtrips() {
        // Viewport 200, max_offset 200 -> content 400 -> 50% ratio -> 100 px thumb on 200 px track.
        let start = thumb_geometry(200.0, 200.0, 0.0, 200.0, 24.0).unwrap();
        assert_eq!(
            start,
            ThumbGeometry {
                offset: 0.0,
                length: 100.0
            }
        );

        let mid = thumb_geometry(200.0, 200.0, -100.0, 200.0, 24.0).unwrap();
        assert_eq!(
            mid,
            ThumbGeometry {
                offset: 50.0,
                length: 100.0
            }
        );

        let end = thumb_geometry(200.0, 200.0, -200.0, 200.0, 24.0).unwrap();
        assert_eq!(
            end,
            ThumbGeometry {
                offset: 100.0,
                length: 100.0
            }
        );

        // Out-of-range scroll offsets clamp cleanly into [0, travel].
        let overscrolled = thumb_geometry(200.0, 200.0, -999.0, 200.0, 24.0).unwrap();
        assert_eq!(overscrolled.offset, 100.0);
        let underscrolled = thumb_geometry(200.0, 200.0, 50.0, 200.0, 24.0).unwrap();
        assert_eq!(underscrolled.offset, 0.0);

        // Round-trip thumb position back to scroll offset.
        assert_eq!(offset_from_thumb_pos(50.0, 200.0, 100.0, 200.0), -100.0);
        assert_eq!(offset_from_thumb_pos(-10.0, 200.0, 100.0, 200.0), 0.0);
        assert_eq!(offset_from_thumb_pos(999.0, 200.0, 100.0, 200.0), -200.0);
    }
}
