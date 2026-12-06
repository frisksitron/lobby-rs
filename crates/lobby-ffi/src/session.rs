use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex},
};

use lobby_client::{
    Client, DeviceChoice, DspControl, Intent, LobbyOrigin, LobbyState, MediaConfig, MediaPath,
    MicLevel, Older, Phase, SessionHandle, SignedOutWhy, Snapshot, StoredSession, SystemDevices,
    UiEffect, VoicePhase, day_label, local_stamp, today,
};
use lobby_protocol::{AccessRequestId, Presence};
use tokio::runtime::Handle;
use tokio_util::task::AbortOnDropHandle;

use crate::{PersistedStore, lock};

#[uniffi::export(with_foreign)]
pub trait SessionListener: Send + Sync {
    fn on_update(&self, snapshot: MobileSessionSnapshot);
}

#[derive(Debug, Clone, Copy, uniffi::Enum)]
pub enum MobilePhase {
    Connecting,
    Connected,
    Reconnecting,
    Offline,
    Unavailable,
    ProtocolMismatch,
    NeedsAuth,
    SessionReplaced,
}

#[derive(Debug, Clone, Copy, uniffi::Enum)]
pub enum MobilePresence {
    Online,
    Idle,
    Dnd,
    Offline,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct MobileMember {
    pub id: String,
    pub username: String,
    pub avatar_blob_id: Option<String>,
    pub presence: MobilePresence,
    pub in_voice: bool,
    pub muted: bool,
    pub deafened: bool,
    pub speaking: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct MobileAttachment {
    pub id: String,
    pub name: String,
    pub mime_type: String,
    pub size: u64,
    pub preview_width: Option<u32>,
    pub preview_height: Option<u32>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct MobileEmote {
    pub name: String,
    pub seven_tv_id: String,
    pub width: u32,
    pub height: u32,
    pub animated: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct MobileMessage {
    pub id: String,
    pub author_id: String,
    pub author_name: String,
    pub author_avatar_blob_id: Option<String>,
    pub content: String,
    pub created_at_ms: i64,
    pub time_label: String,
    pub day_label: Option<String>,
    pub edited: bool,
    pub attachment_count: u32,
    pub attachments: Vec<MobileAttachment>,
    pub reply_author: Option<String>,
    pub reply_preview: Option<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct MobilePendingMessage {
    pub nonce: String,
    pub content: String,
    pub queued: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct MobileAccessRequest {
    pub id: String,
    pub username: String,
    pub requester_label: String,
}

#[derive(Debug, Clone, Copy, uniffi::Enum)]
pub enum MobileVoicePhase {
    Idle,
    Joining,
    InVoice,
    Reconnecting,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct MobileVoiceState {
    pub phase: MobileVoicePhase,
    pub muted: bool,
    pub deafened: bool,
    pub speaking_ids: Vec<String>,
    pub rtt_ms: Option<u32>,
    pub media_path: Option<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct MobileSessionSnapshot {
    pub origin: String,
    pub phase: MobilePhase,
    pub phase_detail: String,
    pub lobby_name: Option<String>,
    pub lobby_icon_blob_id: Option<String>,
    pub me_id: Option<String>,
    pub me_username: Option<String>,
    pub in_voice: bool,
    pub voice: MobileVoiceState,
    pub members: Vec<MobileMember>,
    pub emotes: Vec<MobileEmote>,
    pub messages: Vec<MobileMessage>,
    pub pending_messages: Vec<MobilePendingMessage>,
    pub access_requests: Vec<MobileAccessRequest>,
    pub has_older: bool,
    pub loading_older: bool,
    pub needs_auth_reason: Option<String>,
    pub last_issue: Option<String>,
}

#[derive(uniffi::Object)]
pub struct MobileSession {
    origin: LobbyOrigin,
    rt: Handle,
    last_states: Arc<Mutex<HashMap<LobbyOrigin, Arc<LobbyState>>>>,
    handle: Mutex<Option<SessionHandle>>,
    latest: Arc<Mutex<MobileSessionSnapshot>>,
    _watcher: AbortOnDropHandle<()>,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn start(
    rt: &Handle,
    client: &Client,
    persisted: Arc<PersistedStore>,
    last_states: Arc<Mutex<HashMap<LobbyOrigin, Arc<LobbyState>>>>,
    origin: LobbyOrigin,
    stored: Option<StoredSession>,
    cached: Option<Arc<LobbyState>>,
    listener: Arc<dyn SessionListener>,
) -> Arc<MobileSession> {
    let (handle, mut updates) = match stored {
        Some(stored) => client.resume(stored, cached.as_deref()),
        None => client.connect(&origin),
    };
    let initial = project(&origin, &updates.newest(), &persisted, None, None);
    let latest = Arc::new(Mutex::new(initial.clone()));
    listener.on_update(initial);

    let origin_bg = origin.clone();
    let latest_bg = latest.clone();
    let last_states_bg = last_states.clone();
    let watcher = rt.spawn(async move {
        let mut needs_auth_reason: Option<String> = None;
        let mut last_issue: Option<String> = None;
        while updates.changed().await {
            let update = updates.take();
            for effect in update.news.0 {
                match effect {
                    UiEffect::PersistLobby(info) => {
                        let _ = persisted.update(|state| {
                            state.upsert(&origin_bg, &info);
                        });
                    }
                    UiEffect::NeedsAuth(why) => {
                        needs_auth_reason = Some(signed_out_text(why));
                    }
                    UiEffect::Issue(issue) => {
                        last_issue = Some(issue.message.into_owned());
                    }
                    UiEffect::SendFailed { issue, .. } => {
                        last_issue = Some(issue.message.into_owned());
                    }
                    UiEffect::Reconnected => {
                        last_issue = None;
                    }
                    _ => {}
                }
            }
            if update.snapshot.state.lobby.is_some() {
                lock(&last_states_bg).insert(origin_bg.clone(), update.snapshot.state.clone());
            }
            let projected = project(
                &origin_bg,
                &update.snapshot,
                &persisted,
                needs_auth_reason.clone(),
                last_issue.clone(),
            );
            *lock(&latest_bg) = projected.clone();
            listener.on_update(projected);
        }
    });

    Arc::new(MobileSession {
        origin,
        rt: rt.clone(),
        last_states,
        handle: Mutex::new(Some(handle)),
        latest,
        _watcher: AbortOnDropHandle::new(watcher),
    })
}

#[uniffi::export]
impl MobileSession {
    pub fn origin(&self) -> String {
        self.origin.as_str().to_owned()
    }

    pub fn current_snapshot(&self) -> MobileSessionSnapshot {
        lock(&self.latest).clone()
    }

    pub fn send_message(&self, content: String) {
        if let Some(handle) = lock(&self.handle).as_mut() {
            handle.dispatch(Intent::Send(content));
        }
    }

    pub fn join_voice(&self) {
        if let Some(handle) = lock(&self.handle).as_mut() {
            let media = MediaConfig::devices(
                DeviceChoice::SystemDefault,
                DeviceChoice::SystemDefault,
                Arc::new(SystemDevices),
                MicLevel::default(),
                DspControl::default(),
            );
            handle.dispatch(Intent::JoinVoice {
                media: Box::new(media),
                volumes: BTreeMap::new(),
            });
        }
    }

    pub fn leave_voice(&self) {
        if let Some(handle) = lock(&self.handle).as_mut() {
            handle.dispatch(Intent::LeaveVoice);
        }
    }

    pub fn toggle_mute(&self) {
        if let Some(handle) = lock(&self.handle).as_mut() {
            handle.dispatch(Intent::ToggleMute);
        }
    }

    pub fn toggle_deafen(&self) {
        if let Some(handle) = lock(&self.handle).as_mut() {
            handle.dispatch(Intent::ToggleDeafen);
        }
    }

    pub fn load_older(&self) {
        if let Some(handle) = lock(&self.handle).as_mut() {
            handle.dispatch(Intent::LoadOlder);
        }
    }

    pub fn retry_now(&self) {
        if let Some(handle) = lock(&self.handle).as_mut() {
            handle.dispatch(Intent::RetryNow);
        }
    }

    pub fn probe_now(&self) {
        if let Some(handle) = lock(&self.handle).as_mut() {
            handle.dispatch(Intent::ProbeNow);
        }
    }

    pub fn vouch(&self, request_id: String) {
        if let Ok(id) = request_id.parse::<AccessRequestId>()
            && let Some(handle) = lock(&self.handle).as_mut()
        {
            handle.dispatch(Intent::Vouch(id));
        }
    }

    pub fn decline(&self, request_id: String) {
        if let Ok(id) = request_id.parse::<AccessRequestId>()
            && let Some(handle) = lock(&self.handle).as_mut()
        {
            handle.dispatch(Intent::Decline(id));
        }
    }

    pub fn sign_out(&self) {
        lock(&self.last_states).remove(&self.origin);
        if let Some(handle) = lock(&self.handle).take() {
            let task = handle.sign_out();
            let _ = self.rt.block_on(task);
        }
    }

    pub fn disconnect(&self) {
        if let Some(handle) = lock(&self.handle).take() {
            let task = handle.shutdown();
            let _ = self.rt.block_on(task);
        }
    }
}

fn project(
    origin: &LobbyOrigin,
    snapshot: &Snapshot,
    persisted: &PersistedStore,
    needs_auth_reason: Option<String>,
    last_issue: Option<String>,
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

    let in_voice = !matches!(state.voice.phase, VoicePhase::Idle);
    let voice_phase = match state.voice.phase {
        VoicePhase::Idle => MobileVoicePhase::Idle,
        VoicePhase::Joining => MobileVoicePhase::Joining,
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

    let mut members: Vec<MobileMember> = state
        .members
        .values()
        .map(|m| {
            let is_me = state.me.as_ref() == Some(&m.id);
            let local_speaking = in_voice && state.voice.speaking.contains(&m.id);
            // Include `me` during `VoicePhase::Joining` so the Voice member list does not
            // jump when the server's VOICE_STATE broadcast arrives a beat after joining.
            let member_in_voice = m.voice.is_some() || (is_me && in_voice);
            let muted = m.voice.map_or(is_me && state.voice.muted, |v| v.muted);
            let deafened = m
                .voice
                .map_or(is_me && state.voice.deafened, |v| v.deafened);
            MobileMember {
                id: m.id.to_string(),
                username: m.username.as_str().to_owned(),
                avatar_blob_id: m.avatar.as_ref().map(|id| id.as_str().to_owned()),
                presence: match m.presence {
                    Presence::Online => MobilePresence::Online,
                    Presence::Idle => MobilePresence::Idle,
                    Presence::Dnd => MobilePresence::Dnd,
                    Presence::Offline => MobilePresence::Offline,
                },
                in_voice: member_in_voice,
                muted,
                deafened,
                speaking: local_speaking || m.voice.is_some_and(|v| v.speaking),
            }
        })
        .collect();
    members.sort_by(|a, b| {
        presence_rank(a.presence)
            .cmp(&presence_rank(b.presence))
            .then_with(|| a.username.to_lowercase().cmp(&b.username.to_lowercase()))
    });

    let current_day = today();
    let messages = state
        .chat
        .values()
        .map(|msg| {
            let (day, time_label, _) = local_stamp(msg.created_at);
            let day_label = day.map(|d| day_label(d, current_day));
            let (reply_author, reply_preview) = match msg.reply_to.as_deref() {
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
                    (Some(author), Some(preview))
                }
                None => (None, None),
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
                    name: att.name.clone(),
                    mime_type: att.mime_type.clone(),
                    size: att.size,
                    preview_width: att.preview.map(|p| p.width),
                    preview_height: att.preview.map(|p| p.height),
                })
                .collect();
            MobileMessage {
                id: msg.id.get().to_string(),
                author_id: msg.author.id.to_string(),
                author_name: msg.author.username.clone(),
                author_avatar_blob_id,
                content: msg.content.clone(),
                created_at_ms: msg.created_at.0,
                time_label,
                day_label,
                edited: msg.edited_at.is_some(),
                attachment_count: msg.attachments.len() as u32,
                attachments,
                reply_author,
                reply_preview,
            }
        })
        .collect();

    let pending_messages = state
        .pending
        .iter()
        .map(|p| MobilePendingMessage {
            nonce: p.nonce.clone(),
            content: p.content.clone(),
            queued: p.queued,
        })
        .collect();

    let access_requests = state
        .access_requests
        .iter()
        .map(|r| MobileAccessRequest {
            id: r.id.to_string(),
            username: r.username.as_str().to_owned(),
            requester_label: r.requester_label.clone(),
        })
        .collect();

    let saved_lobby = (state.lobby.is_none())
        .then(|| persisted.snapshot().lobby(origin).cloned())
        .flatten();
    let lobby_name = state
        .lobby
        .as_ref()
        .map(|l| l.name.clone())
        .or_else(|| saved_lobby.as_ref().map(|l| l.name.clone()));
    let lobby_icon_blob_id = state
        .lobby
        .as_ref()
        .and_then(|l| l.icon.as_ref())
        .or_else(|| saved_lobby.as_ref().and_then(|l| l.icon.as_ref()))
        .map(|id| id.as_str().to_owned());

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

    MobileSessionSnapshot {
        origin: origin.as_str().to_owned(),
        phase,
        phase_detail,
        lobby_name,
        lobby_icon_blob_id,
        me_id,
        me_username,
        in_voice,
        voice,
        members,
        emotes,
        messages,
        pending_messages,
        access_requests,
        has_older: matches!(state.older, Older::Available),
        loading_older: matches!(state.older, Older::Loading),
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

fn signed_out_text(why: SignedOutWhy) -> String {
    match why {
        SignedOutWhy::Expired => "Your session expired. Sign in again.".to_owned(),
        SignedOutWhy::Revoked => "This device was signed out. Sign in again.".to_owned(),
        SignedOutWhy::Removed => "You are no longer a Member of this Lobby.".to_owned(),
    }
}
