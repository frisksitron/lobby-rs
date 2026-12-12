//! 7TV emote rendering, animated frame scheduling, picker popover, autocomplete menu and manager.

pub mod chip;
pub mod dialog;
pub mod emoji;
pub mod images;
pub mod menu;
pub mod picker;

pub use chip::EmoteChip;
pub use dialog::open_emote_manager;
pub use images::{
    EmoteImages, EmotePictureOf, EmoteSlot, EmoteTexture, REPLY_EMOTE_HEIGHT, SnippetPart,
    emote_box, emote_pictures, render_emote_snippet, set_os_idle, set_window_active, snippet_parts,
    synced_emote_img,
};
pub use menu::emote_menu;
pub use picker::{
    EmotePick, EmotePickAction, EmotePickerEvent, EmotePickerView, PICKER_PAD, PICKER_RADIUS,
    PICKER_WIDTH,
};
