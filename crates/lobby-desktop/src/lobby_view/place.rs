//! Where the Lobby view's sidebar and chat page stand in a window. Pure arithmetic in design
//! pixels (what a length is at a UI scale of 100%), worked out from the window's size so no view
//! measures itself to know its look.

use crate::components::{BORDER, TITLE_BAR_HEIGHT};
use crate::ui::{PAGE_GUTTER, PAGE_INSET, PAGE_TOP_INSET};

use super::composer::COMPOSER_HEIGHT;

/// The `state.json` key under which this device remembers the sidebar's dragged width and collapsed
/// state. Kept as `"side"` so existing `state.json` files stay compatible.
pub const SIDE_ID: &str = "side";

/// Below this width the sidebar folds into a sheet opened from the title bar.
pub const NARROW_BELOW: f32 = 600.;
pub const SIDEBAR_W: f32 = 264.;
pub const SIDEBAR_SLIM_W: f32 = 200.;
/// The sheet unfolded over a narrow window, which it does not share with a chat column.
pub const FOLDED_SHEET_W: f32 = 232.;
const SLIM_SIDEBAR_BELOW: f32 = 900.;
pub const SIDEBAR_MIN: f32 = SIDEBAR_SLIM_W;
/// The most the member list is given: its rows use no more.
pub const SIDEBAR_MAX: f32 = 420.;
/// What the chat column is always left: the feed keeps its measure.
pub const MAIN_MIN: f32 = 340.;
pub const SIDEBAR_STEP: f32 = 16.;
/// A dragged edge goes this far under the minimum width before collapsing the sidebar, so dragging
/// to the minimum does not collapse it by accident.
pub const COLLAPSE_SLACK: f32 = 80.;
const FEED_LEAST_H: f32 = 24.;
const VIEWER_LEAST_H: f32 = 96.;

#[derive(Debug, Clone, Copy)]
pub struct Room {
    /// The window's size in design pixels.
    pub width: f32,
    pub height: f32,
    /// The UI scale. A page's border is one device pixel whatever the scale.
    pub scale: f32,
    /// The width this device remembers for the sidebar, if the person dragged it.
    pub saved_sidebar: Option<f32>,
    /// Whether the person put the sidebar away.
    pub sidebar_away: bool,
    /// A Screen Share is in its panel (not fullscreen, which covers the body).
    pub viewer: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BodyInsets {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

/// Where the toasts stand: the chat page's top right corner, from the window's top and right edges.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Corner {
    pub top: f32,
    pub right: f32,
}

/// Where the member list is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MembersAt {
    /// Docked on the left at `width` design pixels, resizable up to `max_width`.
    OnScreen { width: f32, max_width: f32 },
    /// Put away by dragging past the minimum or clicking the toggle.
    Away,
    /// Window is narrower than [`NARROW_BELOW`]: the title bar button unfolds it as a sheet.
    Sheet,
}

impl MembersAt {
    pub fn on_screen(self) -> bool {
        matches!(self, Self::OnScreen { .. })
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placed {
    pub narrow: bool,
    pub members: MembersAt,
    pub insets: BodyInsets,
    /// Inner width of the chat page (excluding its left and right border).
    pub main_width: f32,
    /// Reference height for the share viewer's aspect-ratio fit.
    pub viewer_height: f32,
    /// Maximum height the share viewer can take while leaving the feed and composer their least.
    pub viewer_room: f32,
    pub toasts: Corner,
}

pub(crate) fn page_corner(scale: f32) -> Corner {
    let border = BORDER / scale;
    Corner {
        top: TITLE_BAR_HEIGHT + border,
        right: PAGE_GUTTER + border,
    }
}

pub fn place(room: &Room) -> Placed {
    let border = BORDER / room.scale;
    let narrow = room.width < NARROW_BELOW;
    let members = if narrow {
        MembersAt::Sheet
    } else if room.sidebar_away {
        MembersAt::Away
    } else {
        let body_w = room.width - PAGE_GUTTER;
        let default_w = if room.width < SLIM_SIDEBAR_BELOW {
            SIDEBAR_SLIM_W
        } else {
            SIDEBAR_W
        };
        let max_width = (body_w - (MAIN_MIN + 2. * border)).clamp(SIDEBAR_MIN, SIDEBAR_MAX);
        let width = room
            .saved_sidebar
            .unwrap_or(default_w)
            .clamp(SIDEBAR_MIN, max_width);
        MembersAt::OnScreen { width, max_width }
    };
    let insets = BodyInsets {
        left: if members.on_screen() { 0. } else { PAGE_GUTTER },
        top: 0.,
        right: PAGE_GUTTER,
        bottom: PAGE_GUTTER,
    };
    let side_w = match members {
        MembersAt::OnScreen { width, .. } => width,
        MembersAt::Away | MembersAt::Sheet => 0.,
    };
    let page_w = (room.width - insets.left - insets.right - side_w).max(0.);
    let main_width = (page_w - 2. * border).max(0.);
    let body_h = (room.height - TITLE_BAR_HEIGHT - insets.top - insets.bottom).max(0.);
    let top_inset = if room.viewer { PAGE_TOP_INSET } else { 0. };
    let page_inner_h = (body_h - 2. * border - top_inset - PAGE_INSET).max(0.);
    let viewer_height = page_inner_h + PAGE_INSET - PAGE_TOP_INSET;
    let viewer_room = (page_inner_h - FEED_LEAST_H - COMPOSER_HEIGHT)
        .max(VIEWER_LEAST_H)
        .min(page_inner_h);
    Placed {
        narrow,
        members,
        insets,
        main_width,
        viewer_height,
        viewer_room,
        toasts: page_corner(room.scale),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn room(width: f32, height: f32) -> Room {
        Room {
            width,
            height,
            scale: 1.,
            saved_sidebar: None,
            sidebar_away: false,
            viewer: false,
        }
    }

    #[test]
    fn narrow_windows_fold_the_sidebar_into_a_sheet() {
        let p = place(&room(NARROW_BELOW - 1., 400.));
        assert!(p.narrow);
        assert_eq!(p.members, MembersAt::Sheet);
        assert_eq!(p.insets.left, PAGE_GUTTER);
    }

    #[test]
    fn docked_sidebar_uses_slim_width_below_900_and_clamps_saved_width() {
        let slim = place(&room(680., 480.));
        assert!(!slim.narrow);
        assert!(matches!(
            slim.members,
            MembersAt::OnScreen { width, .. } if width == SIDEBAR_SLIM_W
        ));

        let wide = place(&room(1200., 700.));
        assert!(matches!(
            wide.members,
            MembersAt::OnScreen { width, .. } if width == SIDEBAR_W
        ));

        let dragged = place(&Room {
            saved_sidebar: Some(900.),
            ..room(1200., 700.)
        });
        assert!(matches!(
            dragged.members,
            MembersAt::OnScreen { width, .. } if width == SIDEBAR_MAX
        ));
    }

    #[test]
    fn away_sidebar_gives_its_width_to_the_chat_page() {
        let docked = place(&room(1000., 700.));
        let away = place(&Room {
            sidebar_away: true,
            ..room(1000., 700.)
        });
        assert_eq!(away.members, MembersAt::Away);
        assert!(away.main_width > docked.main_width);
    }
}
