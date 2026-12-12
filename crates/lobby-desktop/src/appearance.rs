//! The built-in appearance.

use std::{rc::Rc, time::Duration};

use gpui::{App, Hsla, px};
use lobby_client::Settings;

use crate::scale::{BASE_MONO, BASE_REM, CONTROL_RADIUS, u};
use crate::ui::{
    self,
    theme::{ActiveTheme as _, CursorBlink, Theme, ThemeEasing, ThemeMode, ThemeSet},
};

#[cfg(target_os = "linux")]
const WINDOW_RADIUS: usize = 12;
const DIALOG_FOR: Duration = Duration::from_millis(150);
/// Stop blinking the caret after a quiet pause so an active, idle window redraws nothing.
const CARET_BLINK_IDLE: Duration = Duration::from_secs(10);
const LOOK: &str = include_str!("../themes/look.json");

pub fn set_window_active(active: bool, cx: &mut App) {
    Theme::update(cx, |theme| {
        theme.cursor_blink = if active {
            CursorBlink::default().with_idle_timeout(CARET_BLINK_IDLE)
        } else {
            CursorBlink::steady()
        };
    });
}

pub fn apply(settings: &Settings, cx: &mut App) {
    let file: ThemeSet = serde_json::from_str(LOOK).expect("Lobby's look is valid");
    let config = file
        .themes
        .into_iter()
        .next()
        .expect("Lobby's look is present");
    Theme::init(cx);
    Theme::global_mut(cx).dark_theme = Rc::new(config);
    Theme::change(ThemeMode::Dark, None, cx);
    let colours = ui::contrast::Colours::new(cx.theme());
    cx.set_global(colours);
    let scale = f32::from(settings.ui_scale) / 100.;
    Theme::update(cx, |theme| {
        theme.font_family = crate::fonts::FAMILY.into();
        // The window's rem size follows the font size, so this one number scales every `u(..)`.
        theme.font_size = px(BASE_REM * scale); // px: theme unit
        theme.mono_font_size = px(BASE_MONO * scale); // px: theme unit
        // Menus and select popups draw a ring outside their four-pixel padding.
        let menu_radius = ui::overlay_radius(4.);
        theme.radius = px(menu_radius * scale); // px: theme unit
        theme.radius_lg = px(CONTROL_RADIUS * scale); // px: theme unit
        // The window Lobby draws itself on Linux rounds as GNOME's do; libadwaita's radius.
        #[cfg(target_os = "linux")]
        {
            theme.window_radius = px(WINDOW_RADIUS as f32 * scale); // px: theme unit
        }
        let toasts = &mut theme.notification;
        toasts.width = px(360. * scale); // px: theme unit
        toasts.max_items = 3;
        let corner = crate::lobby_view::page_corner(scale);
        toasts.margins.top = crate::lobby_view::toast_margin(corner.top, scale);
        toasts.margins.right = crate::lobby_view::toast_margin(corner.right, scale);
        // Dialogs fade in and settle 4 px, easing out on the same 150 ms beat as popups.
        let motion = &mut theme.motion;
        motion.duration_normal = DIALOG_FOR;
        motion.easing_enter = ThemeEasing::Custom(Rc::new(ui::motion::ease_out));
        motion.distance_short = u(4.);
    });
}

/// The theme's dim, for backdrops such as the Members sheet.
pub fn overlay(cx: &App) -> Hsla {
    cx.theme().overlay
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme::ThemeColor;
    use gpui::TestAppContext;

    #[gpui::test]
    fn every_colour_comes_from_lobbys_look(cx: &mut TestAppContext) {
        cx.update(|cx| {
            ui::init(cx);
            apply(&Settings::default(), cx);
            assert_eq!(Theme::global(cx).mode, ThemeMode::Dark);
            assert_eq!(Theme::global(cx).colors, ThemeColor::dark());
            assert_eq!(Theme::global(cx).font_size, px(BASE_REM));
            assert_eq!(overlay(cx), Theme::global(cx).overlay);
        });
    }
}
