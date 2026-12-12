//! Domain-aware UI components organized by feature capability, plus shared primitives.

pub mod attachments;
pub mod avatar;
pub mod banner;
pub mod chrome;
pub mod composer;
pub mod context_menu;
pub mod controls;
pub mod dropdown_menu;
pub mod emotes;
pub mod feed;
pub mod icon_disc;
pub mod members;
pub mod notifications;
pub mod section_label;
pub mod share;
pub mod tokens;
pub mod truncated_text;
pub mod voice;

use std::rc::Rc;

use gpui_kit::{App, Window};

/// What a child component calls with a value when the person acts.
pub type Callback<T> = Rc<dyn Fn(T, &mut Window, &mut App)>;

pub use attachments::{
    AttachmentDialog, CardAction, Cards, MediaImages, PictureOf, Slot, attachment_cards, card_id,
    dialog_width, picture, picture_box, pictures, previews, size_label,
};
pub use avatar::{Avatar, initials};
pub use banner::{
    BANNER_RIM_ALPHA, BannerDialog, BannerOverlay, BannerStage, BannerStageState, BannerTarget,
    STAGE_W, banner_backdrop, banner_rim, banner_shadowed, open_banner_dialog,
};
pub use chrome::{
    AppTitleBar, BarButton, CloseRequested, IconOf, LobbyAction, LobbySwitcher, SwitcherCurrent,
    SwitcherEntry, SwitcherPick, TITLE_BAR_HEIGHT, UpdatePill, mark_color, mark_slots,
    shown_address, slot_color,
};
#[cfg(target_os = "linux")]
pub use chrome::{DialogScrim, dim_for_dialogs};
pub(crate) use composer::{
    COMPOSER_KEY_HEIGHT, COMPOSER_KEY_INSET, COMPOSER_POPOVER_OFFSET, composer_key,
};
pub use composer::{
    ComposerBanner, DRAFT_STRIP_H, FormatBar, MentionChip, draft_strip, mention_menu,
};
pub(crate) use controls::{DIALOG_PAD_X, DIALOG_PAD_Y, dialog_header};
pub use controls::{confirm_alert, page_select, step_input};
pub use dropdown_menu::RevealMenu;
pub use emotes::{
    EmoteChip, EmoteImages, EmotePick, EmotePickAction, EmotePickerEvent, EmotePickerView,
    EmotePictureOf, EmoteSlot, EmoteTexture, PICKER_PAD, PICKER_RADIUS, PICKER_WIDTH,
    REPLY_EMOTE_HEIGHT, SnippetPart, emote_box, emote_menu, emote_pictures, open_emote_manager,
    render_emote_snippet, snippet_parts, synced_emote_img,
};
pub use feed::{
    ChangeMessage, ContentColumn, Feed, FeedAction, FeedRow, MessageChange, MessageRow, Pending,
    TypingLine, feed_row, feed_rows,
};
pub use icon_disc::IconDisc;
pub use members::{
    AvatarState, MEMBER_CARD_PAD, MemberAvatar, MemberPanel, MemberPanelModel, MemberRow,
    MemberRowActions, MemberRowModel, OwnerAction, PanelActions, PanelStep, WatchLine,
    voice_backdrop,
};
pub use notifications::{
    ActionContext, ConnectionAction, ConnectionNotice, ConnectionTone, Decide, DecisionRow, Detail,
    FOLD_FOR, LEAD_SIZE, Lead, NotificationBell, NotificationEntry, NotificationRow, RowStage,
    SETTLE_FOR, Settled, action_button, connection_notice, decision_rows, notification_icon,
    notification_rows, row_action, tone_color,
};
pub use section_label::section_label;
pub use share::{
    PICKER_W, PickerModel, PickerView, Place, Pointer, ShareToolbar, ShareView, Sharer, Tile,
    TilePress, ToolbarAt, ToolbarState, WatchAudioControl, WatchTile, Whose, YOU, esc_hint,
    fullscreen_frame, panel_fit, panel_frame, strain_notice,
};
pub use tokens::{
    AvatarSize, BAR_CONTROL_H, BODY_LINE_HEIGHT, BODY_TEXT_SIZE, BORDER, FIELD_H, ICON_MD, ICON_SM,
    ICON_XS, INLINE_H, ISLAND_GAP, LINE_H, PAGE_CONTROL_H, PERCENT_W, PULSE_FPS, READOUT_GAP,
    ROW_HEIGHT, SURFACE_PAD, SURFACE_RADIUS, idle_color, live_red, nested_radius, voice_accent,
};
pub use truncated_text::truncated_text;
pub use voice::{
    STATS_DIALOG_W, ShareControl, VoiceBarActions, VoiceBarModel, VoiceStatsDialog, VoiceStatsList,
    Waits, card_surface, stats_dialog_width, stats_lines, voice_bar_model,
};
