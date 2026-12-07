//! The built-in appearance.

use std::{rc::Rc, time::Duration};

use gpui_kit::{
    App, Hsla,
    base::{Easing, input::CursorBlink},
    px,
};
use lobby_client::Settings;

use crate::kit::{ActiveTheme as _, Theme, ThemeMode, ThemeSet};
use crate::scale::{BASE_MONO, BASE_REM, CONTROL_RADIUS, u};
use crate::ui;

#[cfg(target_os = "linux")]
const WINDOW_RADIUS: usize = 12;
const DIALOG_FOR: Duration = Duration::from_millis(180);
/// Stop blinking the caret after a quiet pause so an active, idle window redraws nothing.
const CARET_BLINK_IDLE: Duration = Duration::from_secs(10);
const LOOK: &str = include_str!("../themes/look.json");

pub fn set_window_active(active: bool, cx: &mut App) {
    // The styled theme projects this to every base caret.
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
    Theme::global_mut(cx).dark_theme = Rc::new(config);
    Theme::change(ThemeMode::Dark, None, cx);
    let colours = ui::contrast::Colours::new(cx.theme());
    cx.set_global(colours);
    let scale = f32::from(settings.ui_scale) / 100.;
    #[cfg(target_os = "linux")]
    let mut scrim = None;
    Theme::update(cx, |theme| {
        theme.font_family = crate::fonts::FAMILY.into();
        // The window's rem size follows the font size, so this one number scales every `u(..)`.
        theme.font_size = px(BASE_REM * scale); // px: theme unit
        theme.mono_font_size = px(BASE_MONO * scale); // px: theme unit
        // Kit menus and select popups draw a ring outside their four-pixel padding.
        let menu_radius = ui::overlay_radius(4.);
        theme.radius = px(menu_radius * scale); // px: theme unit
        theme.radius_lg = px(CONTROL_RADIUS * scale); // px: theme unit
        // The window Lobby draws itself on Linux rounds as GNOME's do; libadwaita's radius.
        #[cfg(target_os = "linux")]
        {
            theme.window_radius = px(WINDOW_RADIUS as f32 * scale); // px: theme unit
            // The kit's dialog dims the shadow's margin too: the Shell dims inside the frame
            // instead, and Lobby's own dims read the colour through `overlay`.
            scrim = Some(std::mem::replace(
                &mut theme.colors.overlay,
                gpui_kit::hsla(0., 0., 0., 0.),
            ));
        }
        let toasts = &mut theme.notification;
        toasts.width = px(360. * scale); // px: theme unit
        toasts.max_items = 3;
        let corner = crate::lobby_view::page_corner(scale);
        toasts.margins.top = crate::lobby_view::toast_margin(corner.top, scale);
        toasts.margins.right = crate::lobby_view::toast_margin(corner.right, scale);
        // The kit's dialogs fade in and settle 4 px, easing out like a popup. The attachment
        // progress ring reads the duration too, so it stays at the kit's 180 ms.
        let motion = &mut theme.motion;
        motion.duration_normal = DIALOG_FOR;
        motion.easing_enter = Easing::Custom(Rc::new(ui::motion::ease_out));
        motion.distance_short = u(4.);
    });
    #[cfg(target_os = "linux")]
    if let Some(color) = scrim {
        cx.set_global(crate::components::DialogScrim(color));
    }
}

/// The theme's dim, for what Lobby itself dims (the Members sheet's backdrop). Read it here, not
/// from the theme: on Linux the theme's is clear, so that only the kit's dialog backdrop loses it.
pub fn overlay(cx: &App) -> Hsla {
    #[cfg(target_os = "linux")]
    if let Some(scrim) = cx.try_global::<crate::components::DialogScrim>() {
        return scrim.0;
    }
    cx.theme().overlay
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kit::ThemeColor;
    use gpui_kit::TestAppContext;

    /// The kit fills a colour the file leaves out from Default Dark.
    #[gpui_kit::test]
    fn every_colour_comes_from_lobbys_look(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            apply(&Settings::default(), cx);
            // Each colour serialises as "#rrggbbaa"; a clear one looks the same in any theme.
            let shown = serde_json::to_value(Theme::global(cx).colors).unwrap();
            let kit = serde_json::to_value(*ThemeColor::dark()).unwrap();
            let left: Vec<&String> = shown
                .as_object()
                .unwrap()
                .iter()
                .filter(|(slot, hex)| {
                    kit[slot.as_str()] == **hex && !hex.as_str().unwrap().ends_with("00")
                })
                .map(|(slot, _)| slot)
                .collect();
            assert!(left.is_empty(), "still Default Dark: {left:?}");
        });
    }
}
