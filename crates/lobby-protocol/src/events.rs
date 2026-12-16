//! Live SSE event payloads, chat sync types, and REST query parameter structs.

use serde::{Deserialize, Serialize};

use crate::{
    AccessRequestId, AccessRequestOutcome, LobbyInstanceId, Message, MessageId, UnixMs, UserId,
};

/// The chat sync cursor a client persists for a Lobby instance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncCursor {
    pub instance_id: LobbyInstanceId,
    pub cursor: u64,
}

/// One ordered mutation in a Lobby's chat log. Both live `event: chat` frames and delta catch-up
/// carry this exact type so live updates and reconnect catch-up share one fold path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SequencedEvent {
    pub cursor: u64,
    pub event: ChatEvent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ChatEvent {
    /// To everyone, the sender included: the copy whose `nonce` matches the sender's resolves
    /// their pending send.
    Created { message: Box<Message> },
    /// An author edited one of their Messages; attachments stay unchanged.
    #[serde(rename_all = "camelCase")]
    Edited {
        message_id: MessageId,
        content: String,
        edited_at: UnixMs,
    },
    /// An author deleted one of their Messages and its attachments.
    #[serde(rename_all = "camelCase")]
    Deleted { message_id: MessageId },
    /// A Member added (`active: true`) or removed (`active: false`) an emoji reaction.
    #[serde(rename = "reaction_set", rename_all = "camelCase")]
    ReactionSet {
        message_id: MessageId,
        user_id: UserId,
        emoji: String,
        active: bool,
    },
    /// Forward-compatibility fallback for unrecognized `kind` values; clients still advance cursor.
    Unknown,
}

impl<'de> Deserialize<'de> for ChatEvent {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = serde_json::Value::deserialize(deserializer)?;
        let tag = raw
            .get("kind")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| serde::de::Error::missing_field("kind"))?;
        match tag {
            "created" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Fields {
                    message: Box<Message>,
                }
                let f: Fields = serde_json::from_value(raw).map_err(serde::de::Error::custom)?;
                Ok(Self::Created { message: f.message })
            }
            "edited" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Fields {
                    message_id: MessageId,
                    content: String,
                    edited_at: UnixMs,
                }
                let f: Fields = serde_json::from_value(raw).map_err(serde::de::Error::custom)?;
                Ok(Self::Edited {
                    message_id: f.message_id,
                    content: f.content,
                    edited_at: f.edited_at,
                })
            }
            "deleted" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Fields {
                    message_id: MessageId,
                }
                let f: Fields = serde_json::from_value(raw).map_err(serde::de::Error::custom)?;
                Ok(Self::Deleted {
                    message_id: f.message_id,
                })
            }
            "reaction_set" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Fields {
                    message_id: MessageId,
                    user_id: UserId,
                    emoji: String,
                    active: bool,
                }
                let f: Fields = serde_json::from_value(raw).map_err(serde::de::Error::custom)?;
                Ok(Self::ReactionSet {
                    message_id: f.message_id,
                    user_id: f.user_id,
                    emoji: f.emoji,
                    active: f.active,
                })
            }
            _ => Ok(Self::Unknown),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessRequestRemoved {
    pub id: AccessRequestId,
    pub outcome: AccessRequestOutcome,
    pub handled_by: UserId,
    pub handled_at: UnixMs,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemberRemoved {
    pub user_id: UserId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TypingStart {
    pub user_id: UserId,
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
