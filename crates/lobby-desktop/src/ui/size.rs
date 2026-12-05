//! Lobby's control sizes. A control takes its height from the surface it stands on, so every
//! control of a surface lines up with the others, and its type, padding and icon follow.

use gpui_kit::{FontWeight, Rems};

use crate::scale::u;

pub const ICON_XS: f32 = 12.;
pub const ICON_SM: f32 = 14.;
pub const ICON_MD: f32 = 16.;

pub const BODY_TEXT_SIZE: f32 = 13.5;
pub const BODY_LINE_HEIGHT: f32 = 20.;

// A control takes its height from here and never from the kit's size, whose steps do not match
// (`Button::large` is still 32).

/// The onboarding screens' fields, the button beside a field and the code's cells.
pub const FIELD_H: f32 = 44.;

/// Every control of a page (Settings) and of a dialog: selects, buttons, the Back arrow.
pub const PAGE_CONTROL_H: f32 = 36.;

/// Every title-bar control has this height, so their hover boxes line up. So do a toast's and a
/// card's word buttons and the quiet link.
pub const BAR_CONTROL_H: f32 = 28.;

/// Inline text fields and their attached actions.
pub const INLINE_H: f32 = 24.;

pub const DOCK_HEIGHT: f32 = 40.;

pub const ROW_HEIGHT: f32 = 40.;

/// The surface a control stands on, which sets its height, padding, type and icon.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Size {
    /// The title bar and compact actions on cards, toasts and notices.
    Bar,
    /// A page (Settings) or a dialog.
    #[default]
    Page,
    /// An onboarding step, beside its field.
    Step,
    Dock,
}

impl Size {
    pub(crate) fn height(self) -> Rems {
        u(match self {
            Size::Bar => BAR_CONTROL_H,
            Size::Page => PAGE_CONTROL_H,
            Size::Step => FIELD_H,
            Size::Dock => DOCK_HEIGHT,
        })
    }

    pub(crate) fn pad_x(self) -> Rems {
        u(match self {
            Size::Bar => 8.,
            Size::Page => 14.,
            Size::Step => 16.,
            Size::Dock => 10.,
        })
    }

    pub(crate) fn gap(self) -> Rems {
        u(match self {
            Size::Bar => 4.,
            Size::Page | Size::Step | Size::Dock => 8.,
        })
    }

    pub(crate) fn icon(self) -> Rems {
        u(match self {
            Size::Bar => ICON_SM,
            Size::Page | Size::Step | Size::Dock => ICON_MD,
        })
    }

    pub(crate) fn weight(self) -> Option<FontWeight> {
        match self {
            Size::Bar | Size::Page | Size::Step => Some(FontWeight::SEMIBOLD),
            Size::Dock => None,
        }
    }
}
