//! Paint-time overlay scrollbar and horizontal scroll-wheel mask built directly on `gpui::canvas`.
//!
//! Reads `ScrollHandle::offset()`, `ScrollHandle::max_offset()`, and `ScrollHandle::bounds()` at
//! paint time with zero `cx.notify()` calls during scrolling.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, Corners, ElementId, Hitbox, HitboxBehavior, Hsla, IntoElement, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, RenderOnce, ScrollDelta,
    ScrollEvent, ScrollHandle, Size, Styled as _, Window, canvas, fill, hsla, point, px, size,
};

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
/// Pixels per scroll line when converting vertical wheel notches in [`ScrollableMask`].
const PIXELS_PER_LINE: f32 = 24.;
/// Default horizontal edge fade width for [`ScrollableMask`].
const DEFAULT_FADE_W: f32 = 16.;
/// Number of stepped strips used to paint the subtle edge fade mask.
const FADE_STEPS: usize = 6;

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
        let track_color = self.style.track.color.unwrap_or(hsla(0., 0., 1., 0.04));
        let thumb_color = self.style.thumb.color.unwrap_or(hsla(0., 0., 1., 0.28));
        let thumb_hover = self
            .style
            .thumb
            .hover_color
            .unwrap_or(hsla(0., 0., 1., 0.44));
        let thumb_active = self
            .style
            .thumb
            .active_color
            .unwrap_or(hsla(0., 0., 1., 0.58));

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

                let v_thumb = tracks.vertical.as_ref().and_then(|(track, hitbox)| {
                    let geom = thumb_geometry(
                        f32::from(viewport.height),
                        f32::from(max.y),
                        f32::from(offset.y),
                        f32::from(track.size.height),
                        min_thumb,
                    )?;
                    let thumb_bounds = Bounds::new(
                        point(
                            track.right() - thumb_inset - thumb_w,
                            track.top() + px(geom.offset), // px: computed track pixel offset
                        ),
                        size(thumb_w, px(geom.length)), // px: computed thumb pixel length
                    );
                    let hovered = hitbox.is_hovered(window);
                    let active = dragging_axis == Some(DragAxis::Vertical);
                    let show = match mode {
                        ScrollbarMode::Always => true,
                        ScrollbarMode::Hover => hovered || active || recently_scrolled,
                        ScrollbarMode::Scrolling => hovered || active || recently_scrolled,
                    };
                    if show {
                        if hovered || active {
                            window.paint_quad(fill(*track, track_color));
                        }
                        let color = if active {
                            thumb_active
                        } else if hovered {
                            thumb_hover
                        } else {
                            thumb_color
                        };
                        window.paint_quad(
                            fill(thumb_bounds, color).corner_radii(Corners::all(thumb_radius)),
                        );
                    }
                    Some((*track, thumb_bounds, geom))
                });

                let h_thumb = tracks.horizontal.as_ref().and_then(|(track, hitbox)| {
                    let geom = thumb_geometry(
                        f32::from(viewport.width),
                        f32::from(max.x),
                        f32::from(offset.x),
                        f32::from(track.size.width),
                        min_thumb,
                    )?;
                    let thumb_bounds = Bounds::new(
                        point(
                            track.left() + px(geom.offset), // px: computed track pixel offset
                            track.bottom() - thumb_inset - thumb_w,
                        ),
                        size(px(geom.length), thumb_w), // px: computed thumb pixel length
                    );
                    let hovered = hitbox.is_hovered(window);
                    let active = dragging_axis == Some(DragAxis::Horizontal);
                    let show = match mode {
                        ScrollbarMode::Always => true,
                        ScrollbarMode::Hover => hovered || active || recently_scrolled,
                        ScrollbarMode::Scrolling => hovered || active || recently_scrolled,
                    };
                    if show {
                        if hovered || active {
                            window.paint_quad(fill(*track, track_color));
                        }
                        let color = if active {
                            thumb_active
                        } else if hovered {
                            thumb_hover
                        } else {
                            thumb_color
                        };
                        window.paint_quad(
                            fill(thumb_bounds, color).corner_radii(Corners::all(thumb_radius)),
                        );
                    }
                    Some((*track, thumb_bounds, geom))
                });

                if v_thumb.is_none() && h_thumb.is_none() {
                    return;
                }

                // Mouse down on track or thumb starts a drag without notifying entities.
                let scroll_down = scroll_paint.clone();
                let state_down = state.clone();
                window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
                    if phase != gpui::DispatchPhase::Bubble || ev.button != MouseButton::Left {
                        return;
                    }
                    if let Some((track, thumb, geom)) = v_thumb
                        && track.contains(&ev.position)
                    {
                        let grab_offset = if thumb.contains(&ev.position) {
                            f32::from(ev.position.y - thumb.top())
                        } else {
                            let target = f32::from(ev.position.y - track.top()) - geom.length / 2.0;
                            let next_y = offset_from_thumb_pos(
                                target,
                                f32::from(track.size.height),
                                geom.length,
                                f32::from(scroll_down.max_offset().y),
                            );
                            let mut cur = scroll_down.offset();
                            cur.y = px(next_y); // px: direct ScrollHandle offset
                            scroll_down.set_offset(cur);
                            geom.length / 2.0
                        };
                        state_down.borrow_mut().drag = Some(DragSession {
                            axis: DragAxis::Vertical,
                            grab_offset,
                        });
                        window.refresh();
                        cx.stop_propagation();
                        return;
                    }
                    if let Some((track, thumb, geom)) = h_thumb
                        && track.contains(&ev.position)
                    {
                        let grab_offset = if thumb.contains(&ev.position) {
                            f32::from(ev.position.x - thumb.left())
                        } else {
                            let target =
                                f32::from(ev.position.x - track.left()) - geom.length / 2.0;
                            let next_x = offset_from_thumb_pos(
                                target,
                                f32::from(track.size.width),
                                geom.length,
                                f32::from(scroll_down.max_offset().x),
                            );
                            let mut cur = scroll_down.offset();
                            cur.x = px(next_x); // px: direct ScrollHandle offset
                            scroll_down.set_offset(cur);
                            geom.length / 2.0
                        };
                        state_down.borrow_mut().drag = Some(DragSession {
                            axis: DragAxis::Horizontal,
                            grab_offset,
                        });
                        window.refresh();
                        cx.stop_propagation();
                    }
                });

                let scroll_move = scroll_paint.clone();
                let state_move = state.clone();
                window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, _cx| {
                    if phase != gpui::DispatchPhase::Bubble {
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
                    match drag_axis {
                        DragAxis::Vertical => {
                            if let Some((track, _, geom)) = v_thumb {
                                let thumb_pos =
                                    f32::from(ev.position.y - track.top()) - grab_offset;
                                let next_y = offset_from_thumb_pos(
                                    thumb_pos,
                                    f32::from(track.size.height),
                                    geom.length,
                                    f32::from(scroll_move.max_offset().y),
                                );
                                let mut cur = scroll_move.offset();
                                cur.y = px(next_y); // px: direct ScrollHandle offset
                                scroll_move.set_offset(cur);
                                window.refresh();
                            }
                        }
                        DragAxis::Horizontal => {
                            if let Some((track, _, geom)) = h_thumb {
                                let thumb_pos =
                                    f32::from(ev.position.x - track.left()) - grab_offset;
                                let next_x = offset_from_thumb_pos(
                                    thumb_pos,
                                    f32::from(track.size.width),
                                    geom.length,
                                    f32::from(scroll_move.max_offset().x),
                                );
                                let mut cur = scroll_move.offset();
                                cur.x = px(next_x); // px: direct ScrollHandle offset
                                scroll_move.set_offset(cur);
                                window.refresh();
                            }
                        }
                    }
                });

                let state_up = state.clone();
                window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, _cx| {
                    if phase != gpui::DispatchPhase::Bubble || ev.button != MouseButton::Left {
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

/// Overlay for horizontally scrollable strips: converts vertical wheel turns into horizontal
/// scrolling and paints subtle edge fade masks whenever content overflows on either side.
#[derive(IntoElement)]
pub struct ScrollableMask {
    scroll: ScrollHandle,
    translate_vertical_wheel: bool,
    fade_width: Option<Pixels>,
    fade_color: Hsla,
}

impl ScrollableMask {
    pub fn new(scroll: &ScrollHandle) -> Self {
        Self {
            scroll: scroll.clone(),
            translate_vertical_wheel: false,
            fade_width: None,
            fade_color: hsla(0., 0., 0., 0.24),
        }
    }

    /// Creates a mask that also turns vertical mouse-wheel deltas into horizontal scroll offsets.
    pub fn vertical_wheel(scroll: &ScrollHandle) -> Self {
        Self {
            translate_vertical_wheel: true,
            ..Self::new(scroll)
        }
    }

    pub fn fade_width(mut self, width: Pixels) -> Self {
        self.fade_width = Some(width);
        self
    }

    pub fn fade_color(mut self, color: Hsla) -> Self {
        self.fade_color = color;
        self
    }
}

fn paint_edge_fade(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    strip_w: f32,
    fade_color: Hsla,
    from_left: bool,
) {
    let step_w = strip_w / FADE_STEPS as f32;
    let slice_w = px(step_w + 0.5); // px: half-pixel overlap avoids hairlines
    for i in 0..FADE_STEPS {
        let t = if from_left {
            1.0 - (i as f32 + 0.5) / FADE_STEPS as f32
        } else {
            (i as f32 + 0.5) / FADE_STEPS as f32
        };
        let color = fade_color.opacity(fade_color.a * t * t);
        let x = if from_left {
            bounds.left() + px(step_w * i as f32) // px: fade strip offset
        } else {
            bounds.right() - px(strip_w - step_w * i as f32) // px: fade strip offset
        };
        let rect = Bounds::new(point(x, bounds.top()), size(slice_w, bounds.size.height));
        window.paint_quad(fill(rect, color));
    }
}

impl RenderOnce for ScrollableMask {
    fn render(self, window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let scale = f32::from(window.rem_size()) / crate::scale::BASE_REM;
        let fade_w = self
            .fade_width
            .unwrap_or_else(|| px(DEFAULT_FADE_W * scale)); // px: canvas fade strip width
        let fade_color = self.fade_color;
        let translate_wheel = self.translate_vertical_wheel;
        let scroll = self.scroll;

        canvas(
            |_, _, _| (),
            move |bounds: Bounds<Pixels>, (), window: &mut Window, _cx: &mut App| {
                let offset_x = f32::from(scroll.offset().x);
                let max_x = f32::from(scroll.max_offset().x);
                if max_x > 0.5 && fade_w > Pixels::ZERO {
                    let strip_w = f32::from(fade_w).min(f32::from(bounds.size.width) * 0.25);
                    if strip_w > 0.5 {
                        if offset_x < -0.5 {
                            paint_edge_fade(window, bounds, strip_w, fade_color, true);
                        }
                        if offset_x > -max_x + 0.5 {
                            paint_edge_fade(window, bounds, strip_w, fade_color, false);
                        }
                    }
                }

                if translate_wheel {
                    let scroll_wheel = scroll.clone();
                    window.on_mouse_event(move |ev: &ScrollEvent, phase, window, cx| {
                        if phase != gpui::DispatchPhase::Bubble || !bounds.contains(&ev.position) {
                            return;
                        }
                        let max_x = f32::from(scroll_wheel.max_offset().x);
                        if max_x <= 0.5 {
                            return;
                        }
                        let (dx, dy) = match ev.delta {
                            ScrollDelta::Lines(delta) => {
                                (delta.x * PIXELS_PER_LINE, delta.y * PIXELS_PER_LINE)
                            }
                            ScrollDelta::Pixels(delta) => (f32::from(delta.x), f32::from(delta.y)),
                        };
                        if dy.abs() <= 0.01 || dx.abs() > 0.01 {
                            return;
                        }
                        let mut next = scroll_wheel.offset();
                        let clamped = (f32::from(next.x) + dy).clamp(-max_x, 0.0);
                        if (clamped - f32::from(next.x)).abs() > 0.01 {
                            next.x = px(clamped); // px: direct ScrollHandle offset
                            scroll_wheel.set_offset(next);
                            window.refresh();
                            cx.stop_propagation();
                        }
                    });
                }
            },
        )
        .absolute()
        .inset_0()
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
