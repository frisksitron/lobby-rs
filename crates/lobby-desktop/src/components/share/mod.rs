//! Screen Share viewer, controls, source picker, watch tiles and live ink overlay.

pub mod controls;
pub mod ink;
pub mod ink_overlay;
pub mod source_picker;
pub mod view;
pub mod watch_tile;

pub use controls::Pointer;
pub use source_picker::{PICKER_W, PickerModel, PickerView};
pub use view::{
    Place, ShareToolbar, ShareView, Sharer, ToolbarAt, ToolbarState, WatchAudioControl, Whose, YOU,
    esc_hint, fullscreen_frame, panel_fit, panel_frame, strain_notice,
};
pub use watch_tile::{Tile, TilePress, WatchTile};
