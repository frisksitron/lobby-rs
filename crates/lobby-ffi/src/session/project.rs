use std::{
    collections::{HashMap, HashSet},
    sync::Mutex,
    time::Instant,
};

use lobby_client::{
    Capabilities, ClientStore, DraftId, DraftState, History, LobbyOrigin, MediaPath, Older, Phase,
    SignedOutWhy, Snapshot, VoicePhase, day_label, local_stamp, today,
};
use lobby_protocol::{EVERYONE, Message, Presence, Username, content, parse_seventv_reaction};

use super::{
    MobileAccessRequest, MobileAttachment, MobileCapabilities, MobileDraftAttachment,
    MobileDraftStatus, MobileEmote, MobileHistoryStatus, MobileMember, MobileMessage,
    MobilePendingAttachment, MobilePendingMessage, MobilePhase, MobilePresence, MobileReaction,
    MobileSearchState, MobileSessionSnapshot, MobileVoicePhase, MobileVoiceState,
};
use crate::lock;

/// Fast mention check for `me` (or `@everyone`) without re-serializing Markdown or emotes.
pub(super) fn mentions_user(text: &str, allowed: &HashSet<String>) -> bool {
    text.contains('@') && !content::mentioned_names(text, allowed).is_empty()
}

/// Builds the two-entry mention filter (`@everyone` + `me`'s lowercase username).
pub(super) fn me_mention_filter(me_username: Option<&Username>) -> HashSet<String> {
    let mut allowed = HashSet::with_capacity(2);
    allowed.insert(EVERYONE.to_owned());
    if let Some(me) = me_username {
        allowed.insert(me.as_str().to_lowercase());
    }
    allowed
}

fn project_message(
    msg: &Message,
    snapshot: &Snapshot,
    time_label: String,
    day_label: Option<String>,
    me_mentions: &HashSet<String>,
) -> MobileMessage {
    let state = &snapshot.state;
    let (reply_to_id, reply_author, reply_preview, reply_deleted) = match msg.reply_to.as_deref() {
        Some(reply) => {
            let author = reply
                .author
                .as_ref()
                .map(|a| a.username.clone())
                .unwrap_or_else(|| "Member".to_owned());
            let preview = if reply.deleted {
                "Original message was deleted".to_owned()
            } else {
                reply
                    .content
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("Attachment")
                    .to_owned()
            };
            (
                Some(reply.id.get().to_string()),
                Some(author),
                Some(preview),
                reply.deleted,
            )
        }
        None => (None, None, None, false),
    };
    let author_avatar_blob_id = msg
        .author
        .avatar
        .as_ref()
        .or_else(|| {
            state
                .members
                .get(&msg.author.id)
                .and_then(|m| m.avatar.as_ref())
        })
        .map(|id| id.as_str().to_owned());
    let attachments = msg
        .attachments
        .iter()
        .map(|att| MobileAttachment {
            id: att.id.as_str().to_owned(),
            name: att.name.as_str().to_owned(),
            mime_type: att.mime_type.as_str().to_owned(),
            size: att.size,
            preview_width: att.preview.map(|p| p.width),
            preview_height: att.preview.map(|p| p.height),
        })
        .collect();
    let reactions = msg
        .reactions
        .iter()
        .map(|r| {
            let reacted = state.me.as_ref().is_some_and(|me| r.users.contains(me));
            let reactors = r
                .users
                .iter()
                .map(|uid| {
                    state
                        .members
                        .get(uid)
                        .map(|mem| mem.username.as_str().to_owned())
                        .unwrap_or_else(|| "Member".to_owned())
                })
                .collect();
            let (seven_tv_id, emote_name, emote_width, emote_height) =
                match parse_seventv_reaction(&r.emoji) {
                    Some(id) => match state.emote_by_id(&id) {
                        Some(e) => (
                            Some(id.as_str().to_owned()),
                            Some(e.name.as_str().to_owned()),
                            Some(u32::from(e.width)),
                            Some(u32::from(e.height)),
                        ),
                        None => (Some(id.as_str().to_owned()), None, Some(64), Some(64)),
                    },
                    None => (None, None, None, None),
                };
            MobileReaction {
                emoji: r.emoji.as_str().to_owned(),
                seven_tv_id,
                emote_name,
                emote_width,
                emote_height,
                count: r.users.len() as u32,
                reacted,
                reactors,
            }
        })
        .collect();
    let is_from_me = state.me.as_ref() == Some(&msg.author.id);
    let mentions_me = !is_from_me && mentions_user(&msg.content, me_mentions);
    MobileMessage {
        id: msg.id.get().to_string(),
        author_id: msg.author.id.to_string(),
        author_name: msg.author.username.clone(),
        author_avatar_blob_id,
        author_deactivated: msg.author.deactivated,
        content: msg.content.clone(),
        created_at_ms: msg.created_at.0,
        time_label,
        day_label,
        edited: msg.edited_at.is_some(),
        mentions_me,
        attachment_count: msg.attachments.len() as u32,
        attachments,
        reply_to_id,
        reply_author,
        reply_preview,
        reply_deleted,
        reactions,
    }
}

pub(super) fn project(
    origin: &LobbyOrigin,
    snapshot: &Snapshot,
    store: &ClientStore,
    needs_auth_reason: Option<String>,
    last_issue: Option<String>,
    draft_ids_out: &Mutex<HashMap<String, DraftId>>,
) -> MobileSessionSnapshot {
    let state = &snapshot.state;
    let (phase, phase_detail) = match state.phase {
        Phase::Connecting { attempt } => (
            MobilePhase::Connecting,
            if attempt == 0 {
                "Connecting…".to_owned()
            } else {
                format!("Connecting (attempt {})…", attempt + 1)
            },
        ),
        Phase::Connected => (MobilePhase::Connected, "Connected".to_owned()),
        Phase::Reconnecting {
            attempt,
            max,
            retry_in,
        } => (
            MobilePhase::Reconnecting,
            format!(
                "Reconnecting ({attempt}/{max}) in {}s…",
                retry_in.as_secs().max(1)
            ),
        ),
        Phase::Offline { retry_in } => (
            MobilePhase::Offline,
            format!("Offline — retrying in {}s", retry_in.as_secs().max(1)),
        ),
        Phase::Unavailable { attempts } => (
            MobilePhase::Unavailable,
            format!("Lobby unavailable after {attempts} attempts"),
        ),
        Phase::ProtocolMismatch => (
            MobilePhase::ProtocolMismatch,
            "App update required for this Lobby".to_owned(),
        ),
        Phase::NeedsAuth => (MobilePhase::NeedsAuth, "Sign in again".to_owned()),
        Phase::SessionReplaced => (
            MobilePhase::SessionReplaced,
            "Signed in elsewhere".to_owned(),
        ),
    };

    let me_id = state.me.as_ref().map(ToString::to_string);
    let me_username = state
        .me
        .as_ref()
        .and_then(|id| state.members.get(id))
        .map(|m| m.username.as_str().to_owned());
    let me_email = state.account.email.as_ref().map(|e| e.as_str().to_owned());
    let owner_id = state.lobby.as_ref().and_then(|l| l.owner.as_ref());
    let me_is_owner = owner_id.is_some() && owner_id == state.me.as_ref();

    let in_voice = !matches!(state.voice.phase, VoicePhase::Idle);
    // Match desktop `voice_bar_model`: stay in `Joining` until the server confirms media connected.
    let media_active = state.me_voice().is_some_and(|v| !v.joining);
    let voice_phase = match state.voice.phase {
        VoicePhase::Idle => MobileVoicePhase::Idle,
        VoicePhase::Joining => MobileVoicePhase::Joining,
        VoicePhase::InVoice { .. } if !media_active => MobileVoicePhase::Joining,
        VoicePhase::InVoice {
            reconnecting: false,
            ..
        } => MobileVoicePhase::InVoice,
        VoicePhase::InVoice {
            reconnecting: true, ..
        } => MobileVoicePhase::Reconnecting,
    };
    let speaking_ids = state
        .voice
        .speaking
        .iter()
        .map(ToString::to_string)
        .collect();
    let rtt_ms = state
        .voice
        .stats
        .as_ref()
        .and_then(|s| s.rtt)
        .map(|d| d.as_millis().min(u128::from(u32::MAX)) as u32);
    let media_path = state.voice.stats.as_ref().map(|s| match s.path {
        MediaPath::Udp => "UDP".to_owned(),
        MediaPath::Tcp => "TCP".to_owned(),
    });
    let voice = MobileVoiceState {
        phase: voice_phase,
        muted: state.voice.muted,
        deafened: state.voice.deafened,
        speaking_ids,
        rtt_ms,
        media_path,
    };

    let persisted = store.load_persisted().unwrap_or_default();
    let mut members: Vec<MobileMember> = state
        .members
        .values()
        .map(|m| {
            let is_me = state.me.as_ref() == Some(&m.id);
            let local_speaking = in_voice && state.voice.speaking.contains(&m.id);
            // Include `me` during `VoicePhase::Joining` so the Voice member list does not
            // jump when the server's VOICE_STATE broadcast arrives a beat after joining, and hide
            // `me` immediately while a local `VOICE_LEAVE` is in flight.
            let member_in_voice = if is_me && state.voice.leaving {
                false
            } else {
                m.voice.is_some() || (is_me && in_voice)
            };
            let muted = m.voice.map_or(is_me && state.voice.muted, |v| v.muted);
            let deafened = m
                .voice
                .map_or(is_me && state.voice.deafened, |v| v.deafened);
            let sharing_screen = m.voice.is_some_and(|v| v.screen_share.is_some());
            let volume_percent = persisted.settings.member_volume(origin, &m.id).percent();
            MobileMember {
                id: m.id.to_string(),
                username: m.username.as_str().to_owned(),
                avatar_blob_id: m.avatar.as_ref().map(|id| id.as_str().to_owned()),
                created_at_ms: m.created_at.0,
                presence: match m.presence {
                    Presence::Online => MobilePresence::Online,
                    Presence::Idle => MobilePresence::Idle,
                    Presence::Dnd => MobilePresence::Dnd,
                    Presence::Offline => MobilePresence::Offline,
                },
                is_owner: owner_id == Some(&m.id),
                in_voice: member_in_voice,
                muted,
                deafened,
                speaking: local_speaking || m.voice.is_some_and(|v| v.speaking),
                sharing_screen,
                volume_percent,
            }
        })
        .collect();
    members.sort_by(|a, b| {
        presence_rank(a.presence)
            .cmp(&presence_rank(b.presence))
            .then_with(|| a.username.to_lowercase().cmp(&b.username.to_lowercase()))
    });

    let current_day = today();
    let me_mentions = me_mention_filter(state.my_username());
    let map_msg = |msg: &std::sync::Arc<Message>| {
        let (day, time_label, _) = local_stamp(msg.created_at);
        let day_label = day.map(|d| day_label(d, current_day));
        project_message(msg, snapshot, time_label, day_label, &me_mentions)
    };
    let messages = state.chat.values().map(&map_msg).collect();

    let pending_messages = state
        .pending
        .iter()
        .map(|p| {
            let (reply_to_id, reply_author, reply_preview) = match p.reply_to.as_ref() {
                Some(reply) => {
                    let author = reply
                        .author
                        .as_ref()
                        .map(|a| a.username.clone())
                        .unwrap_or_else(|| "Member".to_owned());
                    let preview = if reply.deleted {
                        "Original message was deleted".to_owned()
                    } else {
                        reply
                            .content
                            .as_deref()
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or("Attachment")
                            .to_owned()
                    };
                    (
                        Some(reply.id.get().to_string()),
                        Some(author),
                        Some(preview),
                    )
                }
                None => (None, None, None),
            };
            let attachments = p
                .attachments
                .iter()
                .map(|att| {
                    let preview_blob_id = match &att.state {
                        DraftState::Ready(ready) => {
                            ready.preview.map(|_| ready.id.as_str().to_owned())
                        }
                        _ => None,
                    };
                    MobilePendingAttachment {
                        name: att.name.clone(),
                        size: att.size,
                        preview_blob_id,
                    }
                })
                .collect();
            MobilePendingMessage {
                nonce: p.nonce.clone(),
                content: p.content.clone(),
                queued: p.queued,
                reply_to_id,
                reply_author,
                reply_preview,
                attachments,
            }
        })
        .collect();

    let mut next_draft_ids = HashMap::new();
    let draft_attachments = state
        .drafts
        .items()
        .iter()
        .map(|d| {
            let key = d.id.to_string();
            next_draft_ids.insert(key.clone(), d.id);
            let (status, progress, error, retryable, preview_blob_id) = match &d.state {
                DraftState::Queued => (MobileDraftStatus::Queued, 0.0, None, false, None),
                DraftState::Uploading { sent, .. } => {
                    let frac = if d.size == 0 {
                        0.0
                    } else {
                        (*sent as f32 / d.size as f32).clamp(0.0, 1.0)
                    };
                    (MobileDraftStatus::Uploading, frac, None, false, None)
                }
                DraftState::Ready(att) => (
                    MobileDraftStatus::Ready,
                    1.0,
                    None,
                    false,
                    att.preview.map(|_| att.id.as_str().to_owned()),
                ),
                DraftState::Failed { reason, retryable } => (
                    MobileDraftStatus::Failed,
                    0.0,
                    Some(reason.clone()),
                    *retryable,
                    None,
                ),
            };
            MobileDraftAttachment {
                id: key,
                name: d.name.clone(),
                size: d.size,
                status,
                progress,
                error,
                retryable,
                preview_blob_id,
            }
        })
        .collect();
    *lock(draft_ids_out) = next_draft_ids;

    let search = MobileSearchState {
        query: state.search.query.clone(),
        results: state.search.results.iter().map(&map_msg).collect(),
        has_more: state.search.has_more,
        loading: state.search.loading || state.search.loading_more,
        error: state.search.error.clone(),
    };

    let access_requests = state
        .access_requests
        .iter()
        .map(|r| MobileAccessRequest {
            id: r.id.to_string(),
            username: r.username.as_str().to_owned(),
            requester_label: r.requester_label.as_str().to_owned(),
        })
        .collect();

    let saved_lobby = (state.lobby.is_none())
        .then(|| persisted.lobby(origin).cloned())
        .flatten();
    let lobby_name = state
        .lobby
        .as_ref()
        .map(|l| l.name.as_str().to_owned())
        .or_else(|| saved_lobby.as_ref().map(|l| l.name.clone()));
    let lobby_icon_blob_id = state
        .lobby
        .as_ref()
        .and_then(|l| l.icon.as_ref())
        .or_else(|| saved_lobby.as_ref().and_then(|l| l.icon.as_ref()))
        .map(|id| id.as_str().to_owned());
    let upload_max_bytes = state
        .lobby
        .as_ref()
        .map(|l| l.upload_max_bytes)
        .or_else(|| saved_lobby.as_ref().map(|l| l.upload_max_bytes))
        .unwrap_or(0);
    let capabilities: MobileCapabilities = if state.lobby.is_some() {
        state.capabilities.into()
    } else if let Some(saved) = saved_lobby.as_ref() {
        Capabilities::from_advertised(&saved.capabilities).into()
    } else {
        MobileCapabilities::default()
    };

    let emotes = state
        .emotes
        .values()
        .map(|e| MobileEmote {
            name: e.name.as_str().to_owned(),
            seven_tv_id: e.seven_tv_id.as_str().to_owned(),
            width: u32::from(e.width),
            height: u32::from(e.height),
            animated: e.animated,
        })
        .collect();

    let typing_line = snapshot.typing_line(Instant::now());

    let history_status = match &state.history {
        History::NotLoaded => MobileHistoryStatus::NotLoaded,
        History::Loading => MobileHistoryStatus::Loading,
        History::Loaded => MobileHistoryStatus::Loaded,
        History::Failed(reason) => MobileHistoryStatus::Failed {
            reason: reason.clone(),
        },
    };
    let owner_acting = !state.owner_acting.is_empty();

    MobileSessionSnapshot {
        origin: origin.as_str().to_owned(),
        phase,
        phase_detail,
        lobby_name,
        lobby_icon_blob_id,
        upload_max_bytes,
        capabilities,
        me_id,
        me_username,
        me_email,
        me_is_owner,
        me_dnd: snapshot.dnd,
        in_voice,
        voice,
        members,
        emotes,
        messages,
        pending_messages,
        draft_attachments,
        access_requests,
        typing_line,
        search,
        has_older: matches!(state.older, Older::Available),
        loading_older: matches!(state.older, Older::Loading),
        history_beginning: matches!(state.older, Older::Beginning),
        history_status,
        owner_acting,
        needs_auth_reason,
        last_issue,
    }
}

fn presence_rank(p: MobilePresence) -> u8 {
    match p {
        MobilePresence::Online => 0,
        MobilePresence::Idle => 1,
        MobilePresence::Dnd => 2,
        MobilePresence::Offline => 3,
    }
}

pub(super) fn signed_out_text(why: SignedOutWhy) -> String {
    match why {
        SignedOutWhy::Expired => "Your session expired. Sign in again.".to_owned(),
        SignedOutWhy::Revoked => "This device was signed out. Sign in again.".to_owned(),
        SignedOutWhy::Removed => "You are no longer a Member of this Lobby.".to_owned(),
    }
}
