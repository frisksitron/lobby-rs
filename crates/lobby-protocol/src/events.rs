//! Live SSE event payloads, chat sync types, and REST query parameter structs.

use serde::{Deserialize, Serialize};

use crate::{LobbyInstanceId, MessageId, UserId};

pub use crate::generated::{
    AccessRequestRemoved, AccessRequestUpsert, ChatEvent, Closed, ClosedReason, EmoteRemoved,
    EmoteUpsert, LobbyUpdate, MemberRemoved, MemberUpsert, MessageEdit, MessageSend, Pong,
    PresenceSet, ReactionSet, Ready, ReadySync, SequencedEvent, SseDecodeError, SseEvent,
    TypingStart,
};

/// The chat sync cursor a client persists for a Lobby instance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncCursor {
    pub instance_id: LobbyInstanceId,
    pub cursor: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryQuery {
    /// 1 to `HISTORY_MAX`; absent means `HISTORY_DEFAULT`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<MessageId>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadQuery {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchQuery {
    pub q: String,
    /// 1 to `SEARCH_MAX`; absent means `SEARCH_DEFAULT`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<MessageId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<UserId>,
}
