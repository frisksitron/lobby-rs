//! WebSocket frames. Server frames are `{"t","d"}`; client frames are `{"t","rid"?,"d"?}`.

use serde::{Deserialize, Serialize};

use crate::{
    AccessRequest, AccessRequestId, AccessRequestOutcome, AccessToken, BlobId, Email, Emote,
    EmoteName, ErrorBody, LobbyInfo, LobbyInstanceId, Member, Message, MessageId, MessagePage,
    Presence, Rid, UnixMs, UserId, VoiceSessionId,
    drawing::{DrawingSet, InkBatch, InkRelay},
    voice::{
        RtcAnswer, RtcOffer, RtcRestart, ShareSource, ShareStart, ShareWatch, VoiceEnded,
        VoiceFlags, VoiceSpeaking, WatchDropped,
    },
};

/// Defines `ALL_KINDS` and `kind()` from one list, so the exhaustive `match` in `kind()` stops
/// the build when a variant is added without its wire name (and therefore without a fixture).
macro_rules! wire_kinds {
    ($ty:ident { $($variant:ident => $name:literal),+ $(,)? }) => {
        impl $ty {
            pub const ALL_KINDS: &'static [&'static str] = &[$($name),+];

            pub fn kind(&self) -> &'static str {
                match self {
                    $(Self::$variant { .. } => $name),+
                }
            }
        }
    };
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Hello {
    pub protocol_version: u32,
    pub server_version: String,
    pub heartbeat_ms: u32,
    pub identify_timeout_ms: u32,
}

/// The snapshot after the first valid IDENTIFY. It is built atomically with the connection's
/// registration, so no event falls between snapshot and live stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ready {
    pub conn_id: String,
    pub me: UserId,
    /// Where this Member's Magic Codes go. Only their own READY carries it.
    pub email: Email,
    pub lobby: LobbyInfo,
    pub members: Vec<Member>,
    pub access_requests: Vec<AccessRequest>,
    /// Lobby-wide 7TV emotes, sorted by lowercase name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub emotes: Vec<Emote>,
    /// The Lobby's current chat event cursor (0 if no chat event has ever occurred). Live
    /// `CHAT_EVENT`s overlapping registration may carry a cursor `<=` this and are deduplicated.
    pub cursor: u64,
    /// Chat state chosen from what `IDENTIFY.sync` says the client holds.
    pub sync: ReadySync,
}

/// Chat catch-up payload carried inside `READY`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ReadySync {
    /// The newest page; the client replaces its local tail with it. Used when the client holds no
    /// cursor, holds a cursor from another Lobby instance, or fell behind the retained event log.
    Snapshot { page: MessagePage },
    /// Every chat event strictly after the client's cursor, oldest first.
    Delta { events: Vec<SequencedEvent> },
}

/// The chat sync cursor a client persists for a Lobby instance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncCursor {
    pub instance_id: LobbyInstanceId,
    pub cursor: u64,
}

/// One ordered mutation in a Lobby's chat log. Both live `CHAT_EVENT` frames and `ReadySync::Delta`
/// carry this exact type so live updates and reconnect catch-up share one fold path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SequencedEvent {
    pub cursor: u64,
    pub event: ChatEvent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ChatEvent {
    /// To everyone, the sender included: the copy whose `nonce` matches the sender's rid resolves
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
    #[serde(rename_all = "camelCase")]
    ReactionSet {
        message_id: MessageId,
        user_id: UserId,
        emoji: String,
        active: bool,
    },
}

/// A command's success outcome. The optional fields belong to specific commands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ack {
    pub rid: Rid,
    /// re-IDENTIFY: the new auth deadline of this connection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_expires_at: Option<UnixMs>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice_session_id: Option<VoiceSessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub muted: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deafened: Option<bool>,
}

impl Ack {
    pub fn new(rid: Rid) -> Self {
        Self {
            rid,
            access_expires_at: None,
            voice_session_id: None,
            muted: None,
            deafened: None,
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", content = "d", rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ServerMsg {
    Hello(Hello),
    Ready(Box<Ready>),
    Ack(Ack),
    Error(ErrorBody),
    MemberUpsert {
        member: Member,
    },
    /// To everyone but the removed Member, whose connection closes with 4006 instead.
    MemberRemoved(MemberRemoved),
    /// To everyone: an ordered chat mutation (send, edit, delete, or reaction).
    ChatEvent(SequencedEvent),
    /// To everyone; kept apart from `MEMBER_UPSERT` because it is the hottest event.
    VoiceSpeaking(VoiceSpeaking),
    RtcOffer(RtcOffer),
    VoiceEnded(VoiceEnded),
    WatchDropped(WatchDropped),
    AccessRequestUpsert {
        request: AccessRequest,
    },
    /// To everyone: an Ask to Join was Vouched in (its `MEMBER_UPSERT` follows) or Declined.
    AccessRequestRemoved(AccessRequestRemoved),
    LobbyUpdate {
        lobby: LobbyInfo,
    },
    /// To everyone: a 7TV emote added to the Lobby.
    EmoteUpsert {
        emote: Emote,
    },
    /// To everyone: a 7TV emote removed from the Lobby.
    EmoteRemoved {
        name: EmoteName,
    },
    /// To everyone but the typist. Clients expire it after `TYPING_EXPIRY` and clear it on that
    /// author's `MESSAGE_CREATE` (there is no `TYPING_STOP`).
    TypingStart(TypingStart),
    /// To the Sharer and the Watchers of a share with drawing on, never to the author. Lossy:
    /// the server drops it before it kicks anyone.
    Ink(InkRelay),
}

wire_kinds!(ServerMsg {
    Hello => "HELLO",
    Ready => "READY",
    Ack => "ACK",
    Error => "ERROR",
    MemberUpsert => "MEMBER_UPSERT",
    MemberRemoved => "MEMBER_REMOVED",
    ChatEvent => "CHAT_EVENT",
    VoiceSpeaking => "VOICE_SPEAKING",
    RtcOffer => "RTC_OFFER",
    VoiceEnded => "VOICE_ENDED",
    WatchDropped => "WATCH_DROPPED",
    AccessRequestUpsert => "ACCESS_REQUEST_UPSERT",
    AccessRequestRemoved => "ACCESS_REQUEST_REMOVED",
    TypingStart => "TYPING_START",
    LobbyUpdate => "LOBBY_UPDATE",
    EmoteUpsert => "EMOTE_UPSERT",
    EmoteRemoved => "EMOTE_REMOVED",
    Ink => "INK",
});

#[derive(Debug, thiserror::Error)]
pub enum DecodeError {
    #[error("frame is not a JSON object with a string \"t\": {0}")]
    Malformed(#[source] serde_json::Error),
    #[error("unknown frame type {0:?}")]
    UnknownType(String),
    #[error("invalid payload for {t}: {source}")]
    BadPayload {
        t: String,
        #[source]
        source: serde_json::Error,
    },
}

impl ServerMsg {
    /// One serialization per frame; these types cannot fail to serialize.
    pub fn encode(&self) -> String {
        serde_json::to_string(self).expect("ServerMsg serializes")
    }

    /// An unknown `t` is an error: client and server versions are checked for equality at HELLO.
    pub fn decode(text: &str) -> Result<ServerMsg, DecodeError> {
        #[derive(Deserialize)]
        struct Head<'a> {
            #[serde(borrow)]
            t: std::borrow::Cow<'a, str>,
        }
        let head: Head<'_> = serde_json::from_str(text).map_err(DecodeError::Malformed)?;
        if !Self::ALL_KINDS.contains(&head.t.as_ref()) {
            return Err(DecodeError::UnknownType(head.t.into_owned()));
        }
        serde_json::from_str(text).map_err(|source| DecodeError::BadPayload {
            t: head.t.into_owned(),
            source,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Identify {
    pub token: AccessToken,
    /// The presence others see once this connection registers: `online`, `idle` or `dnd`;
    /// never `offline`. Only the first IDENTIFY of a socket uses it, so a reconnect shows no
    /// flash of the wrong presence.
    pub presence: Presence,
    /// The client's persisted chat sync cursor; only the first IDENTIFY of a socket reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync: Option<SyncCursor>,
}

/// `MESSAGE_SEND`; the rid is required, 16–64 chars, and becomes `Message.nonce`. A rid stored
/// before is answered with that Message again, to the sender only, or with an `ACK` if it was
/// deleted since.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageSend {
    /// Markdown (see [`crate::content`]), at most 8000 chars and nested at most
    /// `MESSAGE_NESTING_MAX` deep.
    pub content: String,
    #[serde(default)]
    pub attachment_ids: Vec<BlobId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<MessageId>,
}

/// `REACTION_SET`: idempotently add (`active: true`) or remove (`active: false`) this Member's
/// emoji reaction on a Message. Answered with `ACK` after `CHAT_EVENT`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReactionSet {
    pub message_id: MessageId,
    pub emoji: String,
    pub active: bool,
}

/// `MESSAGE_EDIT`: new content for one of the sender's own Messages; its attachments stay.
/// Answered with `ACK` after the `CHAT_EVENT`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageEdit {
    pub message_id: MessageId,
    /// The same rules as [`MessageSend::content`].
    pub content: String,
}

/// `MESSAGE_DELETE`: one of the sender's own Messages. Answered with `ACK` after the `CHAT_EVENT`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageDelete {
    pub message_id: MessageId,
}

/// `PRESENCE_SET`: `idle` comes from the OS idle time, `dnd` is Do Not Disturb; `offline` is
/// refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PresenceSet {
    pub presence: Presence,
}

/// Client commands. Encoded through [`ClientFrame`], decoded through [`RawClientFrame`]. A
/// command without a payload has no `d` (or `null`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", content = "d", rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ClientMsg {
    Identify(Identify),
    PresenceSet(PresenceSet),
    MessageSend(MessageSend),
    MessageEdit(MessageEdit),
    MessageDelete(MessageDelete),
    ReactionSet(ReactionSet),
    VoiceJoin(VoiceFlags),
    VoiceLeave,
    VoiceStateSet(VoiceFlags),
    RtcAnswer(RtcAnswer),
    RtcRestart(RtcRestart),
    ScreenShareStart(ShareStart),
    ScreenShareStop,
    ScreenShareWatch(ShareWatch),
    ScreenShareUnwatch,
    /// Sent without a rid by the Sharer, first for the share's source and again when it changes.
    ScreenShareSource(ShareSource),
    DrawingSet(DrawingSet),
    /// Sent without a rid, like `TYPING`: never ACKed, and dropped silently when refused.
    Ink(InkBatch),
    /// No payload; sent without a rid, at most every `TYPING_SEND_INTERVAL` while composing.
    Typing,
}

wire_kinds!(ClientMsg {
    Identify => "IDENTIFY",
    PresenceSet => "PRESENCE_SET",
    MessageSend => "MESSAGE_SEND",
    MessageEdit => "MESSAGE_EDIT",
    MessageDelete => "MESSAGE_DELETE",
    ReactionSet => "REACTION_SET",
    VoiceJoin => "VOICE_JOIN",
    VoiceLeave => "VOICE_LEAVE",
    VoiceStateSet => "VOICE_STATE_SET",
    RtcAnswer => "RTC_ANSWER",
    RtcRestart => "RTC_RESTART",
    ScreenShareStart => "SCREEN_SHARE_START",
    ScreenShareStop => "SCREEN_SHARE_STOP",
    ScreenShareWatch => "SCREEN_SHARE_WATCH",
    ScreenShareUnwatch => "SCREEN_SHARE_UNWATCH",
    ScreenShareSource => "SCREEN_SHARE_SOURCE",
    DrawingSet => "DRAWING_SET",
    Ink => "INK",
    Typing => "TYPING",
});

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientFrame {
    pub rid: Option<Rid>,
    pub msg: ClientMsg,
}

impl ClientFrame {
    pub fn new(msg: ClientMsg) -> Self {
        Self { rid: None, msg }
    }

    pub fn with_rid(rid: Rid, msg: ClientMsg) -> Self {
        Self {
            rid: Some(rid),
            msg,
        }
    }

    pub fn encode(&self) -> String {
        let mut value = serde_json::to_value(&self.msg).expect("ClientMsg serializes");
        if let Some(rid) = &self.rid {
            let obj = value
                .as_object_mut()
                .expect("ClientMsg serializes as an object");
            obj.insert("rid".into(), rid.as_str().into());
        }
        value.to_string()
    }
}

/// The server's decode in two stages: the head (`t` and `rid`) first, so an unknown type or a
/// bad `d` becomes a precise `ERROR` that still carries the rid, then the command itself.
#[derive(Debug)]
pub struct RawClientFrame<'a> {
    pub t: String,
    pub rid: Option<Rid>,
    text: &'a str,
}

impl<'a> RawClientFrame<'a> {
    pub fn parse(text: &'a str) -> Result<Self, DecodeError> {
        #[derive(Deserialize)]
        struct Head {
            t: String,
            #[serde(default)]
            rid: Option<Rid>,
        }
        let Head { t, rid } = serde_json::from_str(text).map_err(DecodeError::Malformed)?;
        Ok(Self { t, rid, text })
    }

    pub fn decode(self) -> Result<ClientFrame, DecodeError> {
        if !ClientMsg::ALL_KINDS.contains(&self.t.as_str()) {
            return Err(DecodeError::UnknownType(self.t));
        }
        match serde_json::from_str(self.text) {
            Ok(msg) => Ok(ClientFrame { rid: self.rid, msg }),
            Err(source) => Err(DecodeError::BadPayload { t: self.t, source }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bad_or_missing_payload_is_bad_payload() {
        for text in [
            r#"{"t":"IDENTIFY","d":{"token":5,"presence":"online"}}"#,
            r#"{"t":"IDENTIFY"}"#,
        ] {
            let err = RawClientFrame::parse(text).unwrap().decode().unwrap_err();
            assert!(
                matches!(&err, DecodeError::BadPayload { t, .. } if t == "IDENTIFY"),
                "{text}: {err:?}"
            );
        }
    }
}
