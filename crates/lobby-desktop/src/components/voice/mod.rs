//! Voice bar model, sidebar/titlebar Voice controls and Voice stats dialog.

pub mod bar;
pub mod controls;
pub mod stats;

pub(crate) use bar::share_start_enabled;
pub use bar::{
    ShareControl, VoiceBarActions, VoiceBarModel, VoiceCall, VoiceFace, Waits, card_surface,
    voice_bar_model, voice_face,
};
pub(crate) use controls::voice_list_row;
pub use stats::{
    STATS_DIALOG_W, VoiceStatsDialog, VoiceStatsList, stats_dialog_width, stats_lines,
};
