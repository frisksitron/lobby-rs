//! Responsive window-width ladder (`Room`) and sub-pixel hysteresis (`Steady`) so `480×400`
//! small-window layouts stay consistent across every view without resize-boundary flapping.

use gpui::{Pixels, Window};

/// Design-pixel ceiling for [`Room::Compact`] (Lobby's `480×400` small window).
pub const COMPACT_BELOW: f32 = 520.;
/// Design-pixel ceiling for [`Room::Snug`] (Lobby's `680×480` default window).
pub const SNUG_BELOW: f32 = 720.;
/// Design-pixel ceiling for [`Room::Roomy`]; widths at or above this are [`Room::Wide`].
pub const ROOMY_BELOW: f32 = 1040.;
/// Deadband in pixels/design-pixels required before a value or breakpoint flips direction.
pub const HYSTERESIS_PX: f32 = 0.5;

const BASE_REM: f32 = 16.;

/// Shared responsive width ladder tuned for Lobby's `480×400` and `680×480` windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Room {
    /// `< 520` design px (`480×400` small window): sidebar folds into a sheet.
    Compact,
    /// `520..720` design px (`680×480` default window): slim inline sidebar.
    Snug,
    /// `720..1040` design px: standard inline sidebar and comfortable measure.
    Roomy,
    /// `>= 1040` design px: wide layout with full sidebar room.
    Wide,
}

impl Room {
    /// Classifies `width` (in design pixels) directly without hysteresis.
    pub fn from_width(width: f32) -> Self {
        if width < COMPACT_BELOW {
            Self::Compact
        } else if width < SNUG_BELOW {
            Self::Snug
        } else if width < ROOMY_BELOW {
            Self::Roomy
        } else {
            Self::Wide
        }
    }

    /// Classifies `width` (in design pixels) while requiring [`HYSTERESIS_PX`] of clearance past
    /// any threshold before changing away from `prev`, so sub-pixel resize jitter never flaps.
    pub fn from_width_with_hysteresis(prev: Option<Self>, width: f32) -> Self {
        let Some(prev) = prev else {
            return Self::from_width(width);
        };
        let raw = Self::from_width(width);
        if raw == prev {
            return prev;
        }
        if raw > prev {
            Self::from_width(width - HYSTERESIS_PX).max(prev)
        } else {
            Self::from_width(width + HYSTERESIS_PX).min(prev)
        }
    }

    /// Current [`Room`] derived from `window`'s scaled viewport width.
    pub fn for_window(window: &Window) -> Self {
        let scale = (f32::from(window.rem_size()) / BASE_REM).max(f32::EPSILON);
        let design_width = f32::from(window.viewport_size().width) / scale;
        Self::from_width(design_width)
    }

    pub const fn is_compact(self) -> bool {
        matches!(self, Self::Compact)
    }

    pub const fn is_snug(self) -> bool {
        matches!(self, Self::Snug)
    }

    pub const fn is_roomy(self) -> bool {
        matches!(self, Self::Roomy)
    }

    pub const fn is_wide(self) -> bool {
        matches!(self, Self::Wide)
    }

    /// Whether the window has enough width to dock the member sidebar beside the chat column.
    pub const fn shows_sidebar_inline(self) -> bool {
        !self.is_compact()
    }

    /// Whether the docked sidebar should use its slimmer width.
    pub const fn uses_slim_sidebar(self) -> bool {
        matches!(self, Self::Snug)
    }
}

/// Stabilizes a [`Pixels`] measurement with a [`HYSTERESIS_PX`] (`0.5 px`) deadband so fractional
/// DPI or layout jitter does not trigger cascading relayouts.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Steady {
    value: Pixels,
    initialized: bool,
}

impl Steady {
    pub const fn new(initial: Pixels) -> Self {
        Self {
            value: initial,
            initialized: true,
        }
    }

    pub const fn get(self) -> Pixels {
        self.value
    }

    /// Adopts `next` when uninitialized or when `|next - current| >= 0.5 px`; otherwise keeps the
    /// previous value.
    pub fn update(&mut self, next: Pixels) -> Pixels {
        if !self.initialized {
            self.value = next;
            self.initialized = true;
            return self.value;
        }
        if (f32::from(next) - f32::from(self.value)).abs() >= HYSTERESIS_PX {
            self.value = next;
        }
        self.value
    }
}

impl From<Pixels> for Steady {
    fn from(value: Pixels) -> Self {
        Self::new(value)
    }
}

impl From<Steady> for Pixels {
    fn from(steady: Steady) -> Self {
        steady.value
    }
}

#[cfg(test)]
mod tests {
    use gpui::px;

    use super::*;

    #[test]
    fn room_breakpoints_match_lobby_window_sizes() {
        assert_eq!(Room::from_width(480.), Room::Compact);
        assert!(Room::Compact.is_compact());
        assert!(!Room::Compact.shows_sidebar_inline());

        assert_eq!(Room::from_width(519.9), Room::Compact);
        assert_eq!(Room::from_width(520.), Room::Snug);
        assert_eq!(Room::from_width(680.), Room::Snug);
        assert!(Room::Snug.is_snug());
        assert!(Room::Snug.shows_sidebar_inline());
        assert!(Room::Snug.uses_slim_sidebar());

        assert_eq!(Room::from_width(719.9), Room::Snug);
        assert_eq!(Room::from_width(720.), Room::Roomy);
        assert!(Room::Roomy.is_roomy());
        assert!(Room::Roomy.shows_sidebar_inline());
        assert!(!Room::Roomy.uses_slim_sidebar());

        assert_eq!(Room::from_width(1039.9), Room::Roomy);
        assert_eq!(Room::from_width(1040.), Room::Wide);
        assert_eq!(Room::from_width(1440.), Room::Wide);
        assert!(Room::Wide.is_wide());
        assert!(Room::Wide.shows_sidebar_inline());
    }

    #[test]
    fn room_hysteresis_prevents_boundary_flapping() {
        // Without a prior room, transitions match raw thresholds.
        assert_eq!(Room::from_width_with_hysteresis(None, 520.), Room::Snug);

        // Moving up across 520.0 holds Compact until 520.5.
        assert_eq!(
            Room::from_width_with_hysteresis(Some(Room::Compact), 520.0),
            Room::Compact
        );
        assert_eq!(
            Room::from_width_with_hysteresis(Some(Room::Compact), 520.49),
            Room::Compact
        );
        assert_eq!(
            Room::from_width_with_hysteresis(Some(Room::Compact), 520.5),
            Room::Snug
        );

        // Moving back down across 520.0 holds Snug until below 519.5.
        assert_eq!(
            Room::from_width_with_hysteresis(Some(Room::Snug), 519.9),
            Room::Snug
        );
        assert_eq!(
            Room::from_width_with_hysteresis(Some(Room::Snug), 519.5),
            Room::Snug
        );
        assert_eq!(
            Room::from_width_with_hysteresis(Some(Room::Snug), 519.49),
            Room::Compact
        );

        // Jittering +/- 0.4 px around every threshold keeps the current tier.
        for (lower, upper, edge) in [
            (Room::Compact, Room::Snug, COMPACT_BELOW),
            (Room::Snug, Room::Roomy, SNUG_BELOW),
            (Room::Roomy, Room::Wide, ROOMY_BELOW),
        ] {
            assert_eq!(
                Room::from_width_with_hysteresis(Some(lower), edge + 0.4),
                lower
            );
            assert_eq!(
                Room::from_width_with_hysteresis(Some(upper), edge - 0.4),
                upper
            );
        }

        // Large jumps cross multiple tiers immediately.
        assert_eq!(
            Room::from_width_with_hysteresis(Some(Room::Compact), 1200.),
            Room::Wide
        );
        assert_eq!(
            Room::from_width_with_hysteresis(Some(Room::Wide), 480.),
            Room::Compact
        );
    }

    #[test]
    fn steady_absorbs_sub_half_pixel_jitter_and_tracks_real_changes() {
        let mut s = Steady::default();
        assert_eq!(s.update(px(100.)), px(100.));
        assert_eq!(s.update(px(100.25)), px(100.));
        assert_eq!(s.update(px(99.6)), px(100.));
        assert_eq!(s.update(px(100.49)), px(100.));

        // Reaching >= 0.5 px updates the latched value.
        assert_eq!(s.update(px(100.5)), px(100.5));
        assert_eq!(s.get(), px(100.5));
        assert_eq!(s.update(px(100.1)), px(100.5));
        assert_eq!(s.update(px(100.0)), px(100.0));

        // Initial value constructor starts latched immediately.
        let mut seeded = Steady::new(px(50.));
        assert_eq!(seeded.update(px(50.4)), px(50.));
        assert_eq!(seeded.update(px(49.5)), px(49.5));
    }
}
