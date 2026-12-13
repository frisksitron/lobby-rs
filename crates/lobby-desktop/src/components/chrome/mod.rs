//! Window chrome: title bar, Lobby switcher, and update pill.

pub mod bar_button;
pub mod lobby_switcher;
pub mod title_bar;
pub mod update_pill;

pub use bar_button::BarButton;
pub use lobby_switcher::{
    IconOf, LobbyAction, LobbySwitcher, SwitcherCurrent, SwitcherEntry, SwitcherPick, shown_address,
};
pub use title_bar::{
    AppTitleBar, CloseRequested, TITLE_BAR_HEIGHT, mark_color, mark_slots, slot_color,
};
pub use update_pill::UpdatePill;
