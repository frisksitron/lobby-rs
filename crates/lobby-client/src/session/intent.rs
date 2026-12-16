//! What a Member does to a Lobby: the one way into its Session.

use std::{collections::BTreeMap, path::PathBuf, sync::Arc};

use lobby_protocol::{
    AccessRequestId, Capability, EmoteAdd, EmoteName, MessageId, Quality, ShareId, UserId, Username,
};

use crate::{
    copy,
    drafts::{AttachError, DraftId, DraftSource},
    ink::PenPoint,
    issues::IssueKind,
    media::{DeviceChoice, DeviceKind, MediaConfig, ScreenSource},
    state::OwnerAction,
    volume::Volume,
};

/// A refusal is an Issue the Session raises; what changed is in its state.
#[derive(Debug)]
pub enum Intent {
    /// The composer's text, with the Ready drafts.
    Send(String),
    /// Reply to an existing Message with the composer's text and Ready drafts.
    Reply {
        content: String,
        to: MessageId,
    },
    /// New text for one of this Member's Messages; its attachments stay. The feed changes when
    /// the Lobby says so.
    EditMessage {
        id: MessageId,
        content: String,
    },
    DeleteMessage(MessageId),
    /// Idempotently add (`active: true`) or remove (`active: false`) an emoji reaction.
    SetReaction {
        message_id: MessageId,
        emoji: String,
        active: bool,
    },
    Typing,
    LoadOlder,
    /// Full-text search over Messages in this Lobby; empty query clears results.
    Search(String),
    /// Load the next page of matches for the current search query.
    SearchMore,
    /// Cancel any in-flight search and clear results.
    ClearSearch,
    /// A picked, dropped or pasted file.
    Attach(DraftSource),
    /// A pick that gave nothing to attach (a folder, an unreadable file, a picture that did not
    /// decode): the Session says why, as it does for a file it refuses itself.
    AttachFailed(AttachError),
    RetryAttachment(DraftId),
    RemoveAttachment(DraftId),
    /// `volumes` are how loud the person saved each other Member.
    JoinVoice {
        media: Box<MediaConfig>,
        volumes: BTreeMap<UserId, Volume>,
    },
    LeaveVoice,
    /// Mute or unmute (Deafen or Undeafen), from what the Session last asked: two clicks before
    /// the window hears back turn it on and off again.
    ToggleMute,
    ToggleDeafen,
    MemberVolume {
        user: UserId,
        volume: Volume,
    },
    /// Playback volume for a watched Screen Share's audio (0..=200 %).
    ShareVolume(Volume),
    /// The running call's microphone or speakers move to `choice` now; the next call takes the
    /// choice it joins with.
    ChooseDevice {
        kind: DeviceKind,
        choice: DeviceChoice,
    },
    StartShare {
        source: ScreenSource,
        quality: Quality,
        audio: bool,
    },
    /// Toggle audio capture on an active Screen Share without restarting video.
    SetShareAudio(bool),
    StopShare,
    /// Its feed comes with the next update, as [`SessionUpdate::watch_feed`](crate::SessionUpdate).
    Watch(UserId),
    Unwatch,
    /// The Sharer's "Let viewers draw".
    SetDrawing(bool),
    PenDown {
        share: ShareId,
        at: PenPoint,
    },
    PenTo(PenPoint),
    /// At `Some` point where the button came up, or where the pen last was.
    PenUp(Option<PenPoint>),
    SetDnd(bool),
    /// From the OS: the person stepped away or came back.
    SetIdle(bool),
    Vouch(AccessRequestId),
    Decline(AccessRequestId),
    Owner {
        user: UserId,
        action: OwnerAction,
    },
    Rename(Username),
    SetAvatar(PathBuf),
    SetAvatarBytes(Arc<[u8]>),
    RemoveAvatar,
    SetIcon(PathBuf),
    SetIconBytes(Arc<[u8]>),
    RemoveIcon,
    AddEmote(EmoteAdd),
    RemoveEmote(EmoteName),
    LeaveLobby,
    /// The owner's Leave: the Lobby makes this Member the owner, and once it confirms, the owner
    /// leaves. A refusal at either step is an Issue, and the owner stays.
    HandOverAndLeave(UserId),
    /// Reconnect now instead of at the next attempt.
    RetryNow,
    /// The network may have changed: check the connection now.
    ProbeNow,
}

impl Intent {
    /// Required capability for this intent, plus the optional user-facing refusal when absent.
    pub(crate) fn capability_gate(
        &self,
    ) -> Option<(Capability, Option<(IssueKind, &'static str)>)> {
        match self {
            Intent::JoinVoice { .. } | Intent::ToggleMute | Intent::ToggleDeafen => Some((
                Capability::Voice,
                Some((IssueKind::VoiceRefused, copy::CAP_VOICE_UNSUPPORTED)),
            )),
            Intent::LeaveVoice => Some((Capability::Voice, None)),
            Intent::StartShare { .. } | Intent::Watch(_) => Some((
                Capability::ScreenShare,
                Some((IssueKind::ShareFailed, copy::CAP_SHARE_UNSUPPORTED)),
            )),
            Intent::SetShareAudio(_) | Intent::StopShare | Intent::Unwatch => {
                Some((Capability::ScreenShare, None))
            }
            Intent::SetDrawing(_)
            | Intent::PenDown { .. }
            | Intent::PenTo(_)
            | Intent::PenUp(_) => Some((Capability::Ink, None)),
            Intent::AddEmote(_) | Intent::RemoveEmote(_) => Some((
                Capability::Emotes7tv,
                Some((IssueKind::EmoteFailed, copy::CAP_EMOTES_UNSUPPORTED)),
            )),
            _ => None,
        }
    }
}
