//! Horizontal scroll-wheel translation and edge-fade mask for scrollable strips.

use gpui::{
    App, Bounds, DispatchPhase, Hsla, IntoElement, Pixels, RenderOnce, ScrollDelta, ScrollEvent,
    ScrollHandle, Styled as _, Window, canvas, fill, point, px, size,
};

/// Pixels per scroll line when converting vertical wheel notches in [ScrollableMask].
const PIXELS_PER_LINE: f32 = 24.;
/// Default horizontal edge fade width for [ScrollableMask].
const DEFAULT_FADE_W: f32 = 16.;
/// Number of stepped strips used to paint the subtle edge fade mask.
const FADE_STEPS: usize = 6;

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
            fade_color: gpui::black().opacity(0.24),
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
                        if phase != DispatchPhase::Bubble || !bounds.contains(&ev.position) {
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
