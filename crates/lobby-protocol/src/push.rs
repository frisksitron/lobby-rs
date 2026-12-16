//! Push notifications and per-Lobby notification preferences.
//!
//! `lobby-server` never sends chat text, usernames or attachments over push: a push carries only
//! a [`PushWakeup`] signal so the device wakes up and fetches the Message directly from its Lobby.

pub use crate::generated::{
    DeviceId, NotificationLevel, PushEndpoint, PushSubscriptionRequest, PushToken, PushWakeup,
    PushWakeupKind,
};

// Enum lives in generated.rs, so Default cannot be derived inline here.
#[allow(clippy::derivable_impls)]
impl Default for NotificationLevel {
    fn default() -> Self {
        Self::Mentions
    }
}

impl PushWakeupKind {
    pub fn as_str(self) -> &'static str {
        match self {
            PushWakeupKind::Mention => "mention",
            PushWakeupKind::Reply => "reply",
            PushWakeupKind::Message => "message",
            PushWakeupKind::AccessRequest => "access_request",
            PushWakeupKind::Unknown => "unknown",
        }
    }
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
            token: PushToken::new("tok"),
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
