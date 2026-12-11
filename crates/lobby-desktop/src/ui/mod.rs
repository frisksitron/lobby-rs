//! Lobby's general controls, drawn on gpui-kit's unstyled `base` layer: the behaviour (press,
//! keys, focus, accessibility) is base's, the look is Lobby's and comes from the theme. A control
//! lives here once two components use it. `ui` imports nothing from `components`, `lobby_client`
//! or `lobby_protocol`.

mod button;
mod chrome_drag;
pub(crate) mod contrast;
mod empty;
mod field;
mod focus;
mod icon;
mod key;
pub mod motion;
mod radio_switch;
mod separator;
mod size;
mod skeleton;
mod slider;
mod spinner;
mod surface;
mod switch;
mod tooltip;

use gpui_kit::App;

pub use button::{Button, ClickHandler, PRESSABLE, PressLink, Variant};
pub(crate) use chrome_drag::ChromeDrag;
pub use empty::{Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle};
pub use field::Field;
pub use focus::ring as focus_ring;
pub use icon::Icon;
pub use radio_switch::RadioSwitch;
pub use separator::Separator;
pub use size::{
    BAR_CONTROL_H, BODY_LINE_HEIGHT, BODY_TEXT_SIZE, DOCK_HEIGHT, FIELD_H, ICON_MD, ICON_SM,
    ICON_XS, INLINE_H, PAGE_CONTROL_H, ROW_HEIGHT, Size,
};
pub use skeleton::Skeleton;
pub use slider::Slider;
pub use spinner::Spinner;
pub use surface::{
    BORDER, SURFACE_PAD, SURFACE_RADIUS, Surface, enclosing_radius, filled_radius, nested_radius,
    overlay_radius, popover_shadow, popover_surface,
};
pub(crate) use surface::{
    CHAT_RADIUS, PAGE_GUTTER, PAGE_INSET, PAGE_RADIUS, PAGE_TOP_INSET, chrome_gutters,
    chrome_secondary, full_page, page, voice_control_active, voice_control_hover,
    voice_control_well, voice_group, voice_join_ring, window_chrome,
};
pub use switch::Switch;
pub use tooltip::tooltip;

/// Sets up what the controls need in every window. Call after `gpui_kit::init` and before the
/// first window opens.
pub fn init(cx: &mut App) {
    use crate::kit::ActiveTheme as _;
    cx.set_global(contrast::Colours::new(cx.theme()));
    button::init(cx);
    tooltip::init(cx);
}
