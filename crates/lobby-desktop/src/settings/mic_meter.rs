//! The microphone's level meter: twenty segments on a dBFS scale, lit in lavender (the live
//! voice) and in coral where the level nears clipping, with the held peak as one lone lit segment
//! past the level. It takes the width it is given. Under it, [`mic_hint`] shows an error only when
//! the microphone cannot be opened.
//!
//! [`MicMeterView`] isolates the 30 Hz level polling and rendering into its own child entity so
//! `VoiceSettingsView` never re-renders on meter ticks.

use std::{cell::Cell, rc::Rc, time::Duration};

use gpui_kit::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    RenderOnce, SharedString, Styled as _, Task, TestSupportExt as _, Window,
    base::ElementExt as _, div,
};
use lobby_client::{MicLevel, MicMeter, MicReading, Zone};

use crate::components::truncated_text;
use crate::kit::ActiveTheme as _;
use crate::scale::u;

pub const SEGMENTS: usize = 20;
/// How often the live meter samples the microphone, about 30 times a second.
pub const METER_FRAME: Duration = Duration::from_millis(33);
/// Under `LOBBY_FAKE_MEDIA=1` there is no microphone: the meter measures this steady sample
/// (-20 dBFS, a good level) at the rate below.
pub(crate) const FAKE_SAMPLE: f32 = 0.1;
pub(crate) const FAKE_RATE: u32 = 48_000;
/// The level of the first segment's lower edge.
const SCALE_FLOOR_DB: f32 = -60.0;
/// What each segment adds: the scale runs from the floor to full scale.
const SEGMENT_DB: f32 = -SCALE_FLOOR_DB / SEGMENTS as f32;
const SEGMENT_HEIGHT: f32 = 8.;
const SEGMENT_GAP: f32 = 2.;

/// How many segments the level lights, from the left.
pub fn lit_segments(db: f32) -> usize {
    (((db - SCALE_FLOOR_DB) / SEGMENT_DB).floor().max(0.0) as usize).min(SEGMENTS)
}

/// The segment a held peak marks, if it is on the scale.
pub fn peak_segment(db: f32) -> Option<usize> {
    (db >= SCALE_FLOOR_DB).then(|| lit_segments(db).min(SEGMENTS - 1))
}

/// Whether two normalized positions (`0.0..=1.0`) across `span_px` logical pixels land on
/// different device pixels at `scale_factor`, preventing sub-pixel jitter from causing repaints.
pub fn moves_a_device_pixel(prev: f32, next: f32, span_px: f32, scale_factor: f32) -> bool {
    let device_span = (span_px * scale_factor).max(0.);
    if device_span <= 0. {
        return false;
    }
    (prev.clamp(0., 1.) * device_span).round() != (next.clamp(0., 1.) * device_span).round()
}

/// Whether the meter bar looks different between `prev` and `next` at the current width and scale.
pub(crate) fn level_visible_change(
    prev: &MicReading,
    next: &MicReading,
    bar_width_px: Option<f32>,
    scale_factor: f32,
) -> bool {
    let prev_lit = lit_segments(prev.level_db);
    let next_lit = lit_segments(next.level_db);
    let prev_peak = peak_segment(prev.peak_db);
    let next_peak = peak_segment(next.peak_db);
    if prev_lit == next_lit && prev_peak == next_peak {
        return false;
    }
    let Some(width) = bar_width_px else {
        return true;
    };
    let lit_moved = prev_lit != next_lit
        && moves_a_device_pixel(
            prev_lit as f32 / SEGMENTS as f32,
            next_lit as f32 / SEGMENTS as f32,
            width,
            scale_factor,
        );
    let peak_moved = prev_peak != next_peak
        && moves_a_device_pixel(
            prev_peak.map_or(0., |p| (p + 1) as f32 / SEGMENTS as f32),
            next_peak.map_or(0., |p| (p + 1) as f32 / SEGMENTS as f32),
            width,
            scale_factor,
        );
    lit_moved || peak_moved
}

/// The zone a segment belongs to, by the level at its middle.
fn zone_of(segment: usize) -> Zone {
    Zone::of(SCALE_FLOOR_DB + (segment as f32 + 0.5) * SEGMENT_DB)
}

#[derive(Debug, Clone, PartialEq)]
pub enum Meter {
    Level(MicReading),
    /// The microphone cannot be listened to: the bar stays dark and the reason takes the hint's
    /// line.
    Failed(SharedString),
}

/// Owns the 30 Hz microphone level poll and redraws only the meter bar when the window is visible
/// and the displayed segments move by at least one device pixel.
pub struct MicMeterView {
    level: MicLevel,
    fake: Option<MicMeter>,
    shown: MicReading,
    failure: Option<SharedString>,
    gate_visibility: bool,
    bar_width: Rc<Cell<Option<f32>>>,
    _metering: Task<()>,
}

impl MicMeterView {
    pub fn new(
        level: MicLevel,
        fake: Option<MicMeter>,
        gate_visibility: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let metering = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(METER_FRAME).await;
                let framed =
                    crate::in_window::update(&this, cx, |v, window, cx| v.poll_frame(window, cx));
                if framed.is_none() {
                    return;
                }
            }
        });
        Self {
            level,
            fake,
            shown: MicReading::SILENT,
            failure: None,
            gate_visibility,
            bar_width: Rc::new(Cell::new(None)),
            _metering: metering,
        }
    }

    pub fn reading(&self) -> MicReading {
        self.shown
    }

    pub fn set_failure(&mut self, failure: Option<SharedString>, cx: &mut Context<Self>) {
        if self.failure != failure {
            self.failure = failure;
            cx.notify();
        }
    }

    fn meter(&self) -> Meter {
        match &self.failure {
            Some(why) => Meter::Failed(why.clone()),
            None => Meter::Level(self.shown),
        }
    }

    fn poll_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.gate_visibility && !window.is_visible() {
            return;
        }
        if let Some(fake) = &mut self.fake {
            for _ in 0..FAKE_RATE / 1000 * METER_FRAME.as_millis() as u32 {
                fake.push(FAKE_SAMPLE);
            }
        }
        let next = self.level.read();
        let prev = self.shown;
        self.shown = next;
        if self.failure.is_none()
            && level_visible_change(&prev, &next, self.bar_width.get(), window.scale_factor())
        {
            cx.notify();
        }
    }
}

impl Render for MicMeterView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let width = self.bar_width.clone();
        div()
            .w_full()
            .min_w_0()
            .flex()
            .on_prepaint(move |bounds, _, _| {
                width.set(Some(f32::from(bounds.size.width)));
            })
            .child(MicMeterBar::new(self.meter()))
    }
}

#[derive(IntoElement)]
pub struct MicMeterBar {
    meter: Meter,
}

impl MicMeterBar {
    pub fn new(meter: Meter) -> Self {
        Self { meter }
    }
}

impl RenderOnce for MicMeterBar {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let (lit, peak) = match &self.meter {
            Meter::Level(reading) => (
                lit_segments(reading.level_db),
                peak_segment(reading.peak_db),
            ),
            Meter::Failed(_) => (0, None),
        };
        let colour = |segment: usize| match zone_of(segment) {
            Zone::Danger => theme.danger,
            Zone::Quiet | Zone::Good | Zone::Loud => theme.primary,
        };
        div()
            .id("mic-level")
            .flex_1()
            .min_w_0()
            .h(u(SEGMENT_HEIGHT))
            .flex()
            .gap(u(SEGMENT_GAP))
            .children((0..SEGMENTS).map(|i| {
                let on = i < lit || Some(i) == peak;
                div().flex_1().h_full().rounded_none().bg(if on {
                    colour(i)
                } else {
                    crate::ui::contrast::colours(cx).meter_unlit
                })
            }))
            .test_support()
    }
}

/// Shown under the meter only when the microphone cannot be opened.
pub fn mic_hint(meter: &Meter, cx: &App) -> Option<AnyElement> {
    let Meter::Failed(why) = meter else {
        return None;
    };
    Some(
        div()
            .id("mic-failure")
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .text_xs()
            .text_color(cx.theme().danger)
            .child(truncated_text("mic-failure-text", why.clone()))
            .test_support()
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(level_db: f32, peak_db: f32) -> MicReading {
        MicReading {
            level_db,
            peak_db,
            ..MicReading::SILENT
        }
    }

    #[test]
    fn moves_a_device_pixel_filters_subpixel_jitter() {
        assert!(!moves_a_device_pixel(0.5, 0.501, 200., 1.));
        assert!(moves_a_device_pixel(0.5, 0.51, 200., 1.));
        assert!(!moves_a_device_pixel(0.0, 1.0, 0., 2.));
        assert!(moves_a_device_pixel(0.0, 0.05, 100., 2.));
    }

    #[test]
    fn level_visible_change_tracks_lit_and_peak_segments() {
        let quiet = reading(-70., -70.);
        let still_quiet = reading(-62., -65.);
        assert!(!level_visible_change(&quiet, &still_quiet, Some(200.), 1.));

        let peak_only = reading(-62., -59.);
        assert_eq!(peak_segment(-59.), Some(0));
        assert!(level_visible_change(&quiet, &peak_only, Some(200.), 1.));

        let lit = reading(-30., -30.);
        assert!(level_visible_change(&quiet, &lit, Some(200.), 1.));
        assert!(!level_visible_change(&quiet, &lit, Some(0.), 1.));
        assert!(level_visible_change(&quiet, &lit, None, 1.));
    }
}
