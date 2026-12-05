//! The sizes and colours the Lobby UI shares, by name. The kit theme has the rest.

use crate::kit::Theme;
use gpui_kit::Hsla;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AvatarSize {
    Chip,
    SwitcherMark,
    Bar,
    Menu,
    CompactRow,
    Row,
    Alert,
    Hero,
}

impl AvatarSize {
    pub const ALL: [AvatarSize; 8] = [
        AvatarSize::Chip,
        AvatarSize::SwitcherMark,
        AvatarSize::Bar,
        AvatarSize::Menu,
        AvatarSize::CompactRow,
        AvatarSize::Row,
        AvatarSize::Alert,
        AvatarSize::Hero,
    ];

    pub const fn px(self) -> f32 {
        match self {
            AvatarSize::Chip => 18.,
            AvatarSize::SwitcherMark => 20.,
            AvatarSize::Bar => 22.,
            AvatarSize::Menu => 28.,
            AvatarSize::CompactRow => 26.,
            AvatarSize::Row => 30.,
            AvatarSize::Alert => 32.,
            AvatarSize::Hero => 48.,
        }
    }
}

pub use crate::ui::{
    BAR_CONTROL_H, BODY_LINE_HEIGHT, BODY_TEXT_SIZE, BORDER, FIELD_H, ICON_MD, ICON_SM, ICON_XS,
    INLINE_H, PAGE_CONTROL_H, ROW_HEIGHT, nested_radius,
};

/// A line of a Member card and of the mention menu.
pub const LINE_H: f32 = 30.;

/// The width of a percent readout (a stepper's or a slider's), and the gap between a control and
/// its readout.
pub const PERCENT_W: f32 = 48.;
pub const READOUT_GAP: f32 = 8.;

/// The frame rate of a looping opacity pulse (the typing dots, the waiting mark). Each frame
/// steps the opacity by under 0.05, which reads as smooth, and the view around it is drawn half
/// as often as at 60 Hz.
pub const PULSE_FPS: f32 = 30.;

/// The gap around the folded Members sheet.
pub const ISLAND_GAP: f32 = 12.;

pub use crate::ui::{SURFACE_PAD, SURFACE_RADIUS};

// Lobby's own semantic colours mapped onto the theme slots.

/// Lavender: the speaking ring, the Voice box's edge and the waiting marks.
pub fn voice_accent(theme: &Theme) -> Hsla {
    theme.primary
}

/// Idle's dot: a warm yellow, apart from the amber of "Reconnecting" (the theme's warning).
pub fn idle_color(theme: &Theme) -> Hsla {
    theme.yellow
}

/// A Screen Share's red: Stop sharing, its dot and the outlines of a share.
pub fn live_red(theme: &Theme) -> Hsla {
    theme.red
}

/// The Lobby marks' eight calm colours as hue, saturation and lightness, each dark enough for white
/// initials at 4.7:1.
pub const MARK_COLORS: [(f32, f32, f32); 8] = [
    (4., 0.68, 0.47),
    (22., 0.85, 0.40),
    (36., 0.92, 0.32),
    (145., 0.63, 0.31),
    (176., 0.80, 0.28),
    (204., 0.82, 0.39),
    (240., 0.58, 0.55),
    (330., 0.68, 0.47),
];

/// WCAG's contrast of white initials on a mark's fill.
fn white_contrast(fill: Hsla) -> f32 {
    crate::ui::contrast::ratio([255; 4], crate::ui::contrast::bytes(fill)) as f32
}

/// A Lobby's mark on a dark surface: a little lighter, so its edge shows against the near-black,
/// as far as white initials keep their 4.5:1.
pub fn mark_on_dark(mark: Hsla) -> Hsla {
    let mut shown = mark;
    for step in 1..=6 {
        let lifted = Hsla {
            l: mark.l + 0.01 * step as f32,
            ..mark
        };
        if f64::from(white_contrast(lifted)) < crate::ui::contrast::TEXT {
            break;
        }
        shown = lifted;
    }
    shown
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::hsla;

    #[test]
    fn white_initials_read_on_every_mark_and_its_lifted_shade() {
        for (h, s, l) in MARK_COLORS {
            let mark = hsla(h / 360., s, l, 1.);
            assert!(white_contrast(mark) >= 4.5, "{h}: {}", white_contrast(mark));
            let lifted = mark_on_dark(mark);
            assert!(white_contrast(lifted) >= 4.5, "{h} on dark");
            assert!(lifted.l >= mark.l);
        }
    }
}
