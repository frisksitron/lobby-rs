//! Push notifications and per-Lobby notification preferences.
//!
//! `lobby-server` never sends chat text, usernames or attachments over push: a push carries only
//! a [`PushWakeup`] signal so the device wakes up and fetches the Message directly from its Lobby.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::{LobbyInstanceId, MessageId};

/// Which events in a Lobby raise an OS notification or push alert on this device.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationLevel {
    /// `@you`, `@everyone`, direct replies to your Messages, and Ask to Join requests.
    #[default]
    Mentions,
    /// Every Message from another Member and Ask to Join requests.
    All,
    /// No OS notifications or push alerts; in-app unread state still updates.
    Muted,
}

/// Body of `PUT /api/v1/push/subscription`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushSubscriptionRequest {
    pub device_id: String,
    pub endpoint: String,
    pub token: String,
    pub level: NotificationLevel,
}

impl fmt::Debug for PushSubscriptionRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PushSubscriptionRequest")
            .field("device_id", &self.device_id)
            .field("endpoint", &self.endpoint)
            .field("token", &"***")
            .field("level", &self.level)
            .finish()
    }
}

/// Why a Lobby woke a device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PushWakeupKind {
    Mention,
    Reply,
    Message,
    AccessRequest,
}

impl PushWakeupKind {
    pub fn as_str(self) -> &'static str {
        match self {
            PushWakeupKind::Mention => "mention",
            PushWakeupKind::Reply => "reply",
            PushWakeupKind::Message => "message",
            PushWakeupKind::AccessRequest => "access_request",
        }
    }
}

/// Opaque wake-up payload POSTed by `lobby-server` to a device's registered push endpoint.
/// Carries no Message content, usernames or attachments.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushWakeup {
    pub token: String,
    pub lobby_instance_id: LobbyInstanceId,
    pub kind: PushWakeupKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<MessageId>,
}

impl fmt::Debug for PushWakeup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PushWakeup")
            .field("token", &"***")
            .field("lobby_instance_id", &self.lobby_instance_id)
            .field("kind", &self.kind)
            .field("message_id", &self.message_id)
            .finish()
    }
}

/// Body of `POST /api/v1/messages` (REST Message send, e.g. from a background inline reply).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RestMessageSend {
    pub nonce: crate::Rid,
    pub content: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachment_ids: Vec<crate::BlobId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<MessageId>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notification_level_defaults_to_mentions_and_roundtrips() {
        assert_eq!(NotificationLevel::default(), NotificationLevel::Mentions);
        for (level, wire) in [
            (NotificationLevel::Mentions, "\"mentions\""),
            (NotificationLevel::All, "\"all\""),
            (NotificationLevel::Muted, "\"muted\""),
        ] {
            let encoded = serde_json::to_string(&level).unwrap();
            assert_eq!(encoded, wire);
            let decoded: NotificationLevel = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded, level);
        }
    }

    #[test]
    fn wakeup_payload_is_camel_case_and_omits_absent_message_id() {
        let wakeup = PushWakeup {
            token: "tok".into(),
            lobby_instance_id: "lby_0123456789abcdef01234567".parse().unwrap(),
            kind: PushWakeupKind::AccessRequest,
            message_id: None,
        };
        let json = serde_json::to_string(&wakeup).unwrap();
        assert!(json.contains("\"lobbyInstanceId\""));
        assert!(json.contains("\"access_request\""));
        assert!(!json.contains("messageId"));
        let decoded: PushWakeup = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, wakeup);
    }
}
