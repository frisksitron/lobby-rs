//! The Watch button at the end of a sharer's Member row.

use gpui_kit::{
    App, Hsla, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, RenderOnce,
    SharedString, Styled as _, Window, assets::IconName, div, prelude::FluentBuilder as _,
};
use lobby_client::copy;

use super::{Sharer, Whose};
use crate::components::Callback;
use crate::kit::{ActiveTheme as _, Theme};
use crate::scale::u;
use crate::ui::{self, Icon};

const SLOT_W: f32 = ui::BAR_CONTROL_H;

/// What a sharer's tile shows. Pressing it asks for what [`Tile::press`] says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tile {
    /// Watching needs Voice.
    Faint,
    /// This computer cannot watch a share.
    Unavailable,
    /// Pressing it puts this share on screen.
    Rest,
    /// Asked for, until its first picture comes; the share on screen stays meanwhile. Pressing
    /// it again asks again, which the Session sends only if the first ask went unanswered.
    Coming,
    /// On screen. Pressing it stops watching, or, while another share is coming, keeps this one.
    OnScreen { switching: bool },
}

/// What a press on a tile asks the Lobby view for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TilePress {
    Show(Sharer),
    Stop,
}

impl Tile {
    pub fn icon(self) -> IconName {
        match self {
            Tile::OnScreen { .. } => IconName::EyeOff,
            Tile::Coming => IconName::Clock,
            _ => IconName::Eye,
        }
    }

    /// The press on the tile of `sharer`'s row. Showing the share on screen while another is
    /// coming is the Session's take-back of that switch.
    pub fn press(self, sharer: Sharer) -> Option<TilePress> {
        match self {
            Tile::Faint | Tile::Unavailable => None,
            Tile::Rest | Tile::Coming | Tile::OnScreen { switching: true } => {
                Some(TilePress::Show(sharer))
            }
            Tile::OnScreen { switching: false } => Some(TilePress::Stop),
        }
    }

    /// The share cannot be watched right now.
    pub fn faint(self) -> bool {
        matches!(self, Tile::Faint | Tile::Unavailable)
    }

    /// The short words of its tooltip; the row already names the Member.
    pub fn tip(self, own: bool) -> &'static str {
        match (self, own) {
            (Tile::Faint, _) => copy::WATCH_NEEDS_VOICE,
            (Tile::Unavailable, _) => copy::WATCH_UNAVAILABLE,
            (Tile::Rest | Tile::Coming, true) => "Show your share",
            (Tile::Rest | Tile::Coming, false) => "Watch",
            (Tile::OnScreen { switching: true }, _) => "Keep watching",
            (Tile::OnScreen { switching: false }, true) => "Hide your share",
            (Tile::OnScreen { switching: false }, false) => "Stop watching",
        }
    }

    pub(super) fn ink(self, theme: &Theme) -> Hsla {
        if self.faint() {
            theme.muted_foreground
        } else if self.on_screen() {
            theme.button_primary_foreground
        } else {
            theme.link
        }
    }

    pub(super) fn on_screen(self) -> bool {
        matches!(self, Tile::OnScreen { .. })
    }

    /// What a press does, with whose share it is: "Watch bob", "Show your share".
    pub fn label(self, sharer: &Sharer) -> String {
        let tip = self.tip(sharer.whose == Whose::Mine);
        match sharer.whose {
            Whose::Mine => tip.to_owned(),
            Whose::Member(_) => format!("{tip} {}", sharer.name),
        }
    }
}

#[derive(IntoElement)]
pub struct WatchTile {
    id: SharedString,
    tile: Tile,
    sharer: Sharer,
    on_press: Option<Callback<TilePress>>,
}

impl WatchTile {
    pub fn new(id: impl Into<SharedString>, tile: Tile, sharer: Sharer) -> Self {
        Self {
            id: id.into(),
            tile,
            sharer,
            on_press: None,
        }
    }

    pub fn on_press(mut self, on_press: Callback<TilePress>) -> Self {
        self.on_press = Some(on_press);
        self
    }
}

impl RenderOnce for WatchTile {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let on_screen = self.tile.on_screen();
        let faint = self.tile.faint();
        let tip = self.tile.tip(self.sharer.whose == Whose::Mine);
        let label = self.tile.label(&self.sharer);
        let press = self.tile.press(self.sharer);
        let button = ui::Button::new(self.id)
            .size(ui::Size::Bar)
            .w(u(SLOT_W))
            .h(u(SLOT_W))
            .p_0()
            .rounded_full()
            .text_color(self.tile.ink(theme))
            .when(on_screen, |b| {
                b.bg(theme.button_primary)
                    .hover_bg(theme.button_primary_hover)
                    .active_bg(theme.button_primary_active)
            })
            .when(!faint && !on_screen, |b| {
                b.hover_bg(ui::voice_control_hover())
                    .active_bg(ui::voice_control_active())
            })
            .icon(Icon::new(self.tile.icon()).size(u(ui::ICON_SM)))
            .accessibility_label(label)
            .tooltip(tip)
            .toggled(on_screen)
            .disabled(press.is_none())
            // Its press is the tile's, not the row's: the Member card stays shut.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .when_some(press.zip(self.on_press), |b, (press, on_press)| {
                b.on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    on_press(press.clone(), window, cx);
                })
            });
        let well = ui::voice_control_well();
        div()
            .flex_shrink_0()
            .rounded_full()
            .when(!on_screen, |d| {
                d.bg(if faint {
                    well.alpha(well.a * 0.65)
                } else {
                    well
                })
            })
            .child(button)
    }
}
