//! Lobby's self-owned UI layer built directly on `gpui`: theme, motion, focus management,
//! overlays, text inputs, Markdown, message scroller, and general controls. A control lives here
//! once two components use it. `ui` imports nothing from `components`, `lobby_client` or
//! `lobby_protocol`.

pub mod avatar;
mod button;
mod chrome_drag;
pub(crate) mod contrast;
pub mod dialog;
mod field;
pub mod focus;
pub mod focus_trap;
pub mod focus_visible;
mod icon;
pub mod icons;
pub mod input;
mod key;
pub mod markdown;
pub mod menu;
pub mod message_scroller;
pub mod motion;
pub mod motion_core;
pub mod otp;
pub mod popover;
mod press_guard;
pub mod radio;
pub mod radio_switch;
pub mod root;
pub mod scrollbar;
pub mod select;
mod separator;
mod size;
mod skeleton;
mod slider;
pub mod slider_core;
mod spinner;
pub mod style;
mod surface;
mod switch;
pub mod test_probe;
pub mod theme;
pub mod title_bar;
pub mod toast;
mod tooltip;
pub mod tooltip_core;

use gpui::{App, Global};

#[derive(Default)]
pub(crate) struct KeybindingsInstalled {
    pub(crate) root: bool,
    pub(crate) focus_trap: bool,
    pub(crate) input: bool,
}

impl Global for KeybindingsInstalled {}

pub(crate) fn mark_keybindings_installed(
    cx: &mut App,
    slot: impl FnOnce(&mut KeybindingsInstalled) -> &mut bool,
) -> bool {
    if cx.try_global::<KeybindingsInstalled>().is_none() {
        cx.set_global(KeybindingsInstalled::default());
    }
    let flag = slot(cx.global_mut::<KeybindingsInstalled>());
    if *flag {
        return false;
    }
    *flag = true;
    true
}

pub use avatar::{Avatar, AvatarFallback, AvatarImage};
pub use button::{Button, ClickHandler, PRESSABLE, PressLink, Variant};
pub(crate) use chrome_drag::ChromeDrag;
pub use dialog::{AlertDialog, Dialog, DialogEntrance, DialogFooter, DialogId};
pub use field::Field;
pub use focus::ring as focus_ring;
pub use focus_trap::FocusTrapElement;
pub use icon::Icon;
pub use icons::{IconName, LucideAssets};
pub use menu::{ContextMenuExt, PopupMenu, PopupMenuItem};
pub use otp::{OtpEvent, OtpInput, OtpState};
pub use popover::{Align, POPUP_PRIORITY, Placement, Popover, Positioner};
pub use press_guard::HeldButtons;
pub use radio::{Radio, RadioGroup};
pub use radio_switch::RadioSwitch;
pub use root::{Root, RootPlugin, WindowExt};
pub use scrollbar::{ScrollableMask, Scrollbar, ScrollbarAxis};
pub use select::{Select, SelectEvent, SelectItem, SelectOption, SelectState};
pub use separator::Separator;
pub use size::{
    BAR_CONTROL_H, BODY_LINE_HEIGHT, BODY_TEXT_SIZE, DOCK_HEIGHT, FIELD_H, ICON_MD, ICON_SM,
    ICON_XS, INLINE_H, PAGE_CONTROL_H, ROW_HEIGHT, Size,
};
pub use skeleton::Skeleton;
pub use slider::Slider;
pub use slider_core::{SliderEvent, SliderState, SliderValue};
pub use spinner::Spinner;
pub use style::{
    ElementExt, GlobalState, InteractiveElementExt, Selectable, StyledExt, h_flex, under, v_flex,
};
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
pub use test_probe::TestSupportExt;
#[cfg(any(feature = "automation", test))]
pub use test_probe::{ElementSnapshot, snapshots};
pub use theme::{ActiveTheme, Colorize, Theme, ThemeColor, ThemeSet, oklch};
pub use title_bar::{TitleBar, window_corner_radii, window_paddings};
pub use toast::Notification;
pub use tooltip::tooltip;

/// Sets up Lobby's self-owned UI theme, keybindings, focus tracking, and window root plugins.
/// Call once during app startup before the first window opens.
pub fn init(cx: &mut App) {
    Theme::init(cx);
    GlobalState::init(cx);
    focus_visible::FocusVisible::init(cx);
    focus_trap::init(cx);
    input::init(cx);
    cx.set_global(contrast::Colours::new(Theme::global(cx)));
    button::init(cx);
    press_guard::init(cx);
    tooltip::init(cx);
    motion_core::start_os_probe(cx);
}
