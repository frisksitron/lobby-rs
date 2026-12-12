//! Member sidebar rows, Member Card panel and Member avatar badge.

pub mod avatar;
pub mod panel;
pub mod row;

pub use avatar::{AvatarState, MemberAvatar};
pub use panel::{
    MEMBER_CARD_PAD, MEMBER_CARD_RADIUS, MemberPanel, MemberPanelModel, OwnerAction, PanelActions,
    PanelStep, WatchLine,
};
pub(crate) use row::{
    COMPACT_ROW_HEIGHT, COMPACT_ROW_PAD, MEMBER_ROW_GAP, MEMBER_ROW_STRIDE, VOICE_TRANSITION,
};
pub use row::{MemberRow, MemberRowActions, MemberRowModel, voice_backdrop};
