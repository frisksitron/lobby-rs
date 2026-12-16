//! Entities re-exported from the generated OpenAPI contract.

use crate::{AccessRequestId, UnixMs};

pub use crate::generated::{
    AccessRequest, AccessRequestOutcome, Attachment, AuthorRef, Emote, EmoteAdd, FileName,
    LobbyInfo, LobbyName, Member, Message, MessagePage, MimeType, OwnerTransfer, Preview, Reaction,
    ReactionEmoji, ReplyRef, RequesterLabel, ScreenShare, ServerVersion, User, UsernameChange,
    VoiceState,
};

impl AccessRequest {
    /// Where a request stands in the Lobby's list, newest first: `ready` lists in this order, and
    /// whatever shows requests beside rows that left the list sorts by it too.
    pub fn list_order(
        created_at: UnixMs,
        id: &AccessRequestId,
    ) -> (
        std::cmp::Reverse<UnixMs>,
        std::cmp::Reverse<&AccessRequestId>,
    ) {
        (std::cmp::Reverse(created_at), std::cmp::Reverse(id))
    }
}
