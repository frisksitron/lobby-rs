mod project;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use lobby_client::{
    AttachError, Capabilities, Client, ClientStore, DeviceChoice, DraftId, DraftSource, DspControl,
    Intent, LobbyOrigin, MediaConfig, MicLevel, OwnerAction, SessionHandle, StoredSession,
    SystemDevices, UiEffect, Volume,
    banner::{BannerFraming, BannerSource},
    os_toast,
};
use lobby_protocol::{
    AccessRequestId, EmoteAdd, EmoteName, MessageId, SevenTvId, UserId, Username, limits,
};
use tokio::runtime::Handle;
use tokio_util::task::AbortOnDropHandle;

use self::project::{me_mention_filter, mentions_user, project, signed_out_text};
use crate::{FfiError, lock};

#[uniffi::export(with_foreign)]
pub trait SessionListener: Send + Sync {
    fn on_update(&self, snapshot: MobileSessionSnapshot);
    fn on_event(&self, event: MobileSessionEvent);
}

#[derive(Debug, Clone, uniffi::Enum)]
pub enum MobileSessionEvent {
    MessageArrived {
        message_id: String,
        author_name: String,
        content: String,
        mentions_me: bool,
        replied_to_me: bool,
        has_attachments: bool,
        is_from_me: bool,
    },
    AccessRequested {
        request_id: String,
        username: String,
    },
    SendFailed {
        draft: String,
        reason: String,
    },
    SendRecovered {
        draft: String,
    },
    AccessRequestGone {
        request_id: String,
    },
    OwnerActed {
        user_id: String,
    },
    Renamed {
        username: String,
    },
    NameTaken,
    LeftLobby,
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
    pub created_at_ms: i64,
    pub presence: MobilePresence,
    pub is_owner: bool,
    pub in_voice: bool,
    pub muted: bool,
    pub deafened: bool,
    pub speaking: bool,
    pub sharing_screen: bool,
    pub volume_percent: u16,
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
pub struct MobileReaction {
    pub emoji: String,
    pub seven_tv_id: Option<String>,
    pub emote_name: Option<String>,
    pub emote_width: Option<u32>,
    pub emote_height: Option<u32>,
    pub count: u32,
    pub reacted: bool,
    pub reactors: Vec<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct MobileMessage {
    pub id: String,
    pub author_id: String,
    pub author_name: String,
    pub author_avatar_blob_id: Option<String>,
    pub author_deactivated: bool,
    pub content: String,
    pub created_at_ms: i64,
    pub time_label: String,
    pub day_label: Option<String>,
    pub edited: bool,
    pub mentions_me: bool,
    pub attachment_count: u32,
    pub attachments: Vec<MobileAttachment>,
    pub reply_to_id: Option<String>,
    pub reply_author: Option<String>,
    pub reply_preview: Option<String>,
    pub reply_deleted: bool,
    pub reactions: Vec<MobileReaction>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct MobilePendingAttachment {
    pub name: String,
    pub size: u64,
    pub preview_blob_id: Option<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct MobilePendingMessage {
    pub nonce: String,
    pub content: String,
    pub queued: bool,
    pub reply_to_id: Option<String>,
    pub reply_author: Option<String>,
    pub reply_preview: Option<String>,
    pub attachments: Vec<MobilePendingAttachment>,
}

#[derive(Debug, Clone, uniffi::Enum)]
pub enum MobileHistoryStatus {
    NotLoaded,
    Loading,
    Loaded,
    Failed { reason: String },
}

#[derive(Debug, Clone, Copy, uniffi::Enum)]
pub enum MobileDraftStatus {
    Queued,
    Uploading,
    Ready,
    Failed,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct MobileDraftAttachment {
    pub id: String,
    pub name: String,
    pub size: u64,
    pub status: MobileDraftStatus,
    pub progress: f32,
    pub error: Option<String>,
    pub retryable: bool,
    pub preview_blob_id: Option<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct MobileSearchState {
    pub query: String,
    pub results: Vec<MobileMessage>,
    pub has_more: bool,
    pub loading: bool,
    pub error: Option<String>,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, uniffi::Record)]
pub struct MobileCapabilities {
    pub emotes_7tv: bool,
    pub push: bool,
    pub voice: bool,
    pub screen_share: bool,
    pub ink: bool,
}

impl From<Capabilities> for MobileCapabilities {
    fn from(caps: Capabilities) -> Self {
        Self {
            emotes_7tv: caps.emotes_7tv,
            push: caps.push,
            voice: caps.voice,
            screen_share: caps.screen_share,
            ink: caps.ink,
        }
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct MobileSessionSnapshot {
    pub origin: String,
    pub phase: MobilePhase,
    pub phase_detail: String,
    pub lobby_name: Option<String>,
    pub lobby_icon_blob_id: Option<String>,
    pub upload_max_bytes: u64,
    pub capabilities: MobileCapabilities,
    pub me_id: Option<String>,
    pub me_username: Option<String>,
    pub me_email: Option<String>,
    pub me_is_owner: bool,
    pub me_dnd: bool,
    pub in_voice: bool,
    pub voice: MobileVoiceState,
    pub members: Vec<MobileMember>,
    pub emotes: Vec<MobileEmote>,
    pub messages: Vec<MobileMessage>,
    pub pending_messages: Vec<MobilePendingMessage>,
    pub draft_attachments: Vec<MobileDraftAttachment>,
    pub access_requests: Vec<MobileAccessRequest>,
    pub typing_line: Option<String>,
    pub search: MobileSearchState,
    pub has_older: bool,
    pub loading_older: bool,
    pub history_beginning: bool,
    pub history_status: MobileHistoryStatus,
    pub owner_acting: bool,
    pub needs_auth_reason: Option<String>,
    pub last_issue: Option<String>,
}

#[derive(uniffi::Object)]
pub struct MobileSession {
    origin: LobbyOrigin,
    rt: Handle,
    store: ClientStore,
    dsp: DspControl,
    handle: Mutex<Option<SessionHandle>>,
    latest: Arc<Mutex<MobileSessionSnapshot>>,
    draft_ids: Arc<Mutex<HashMap<String, DraftId>>>,
    _watcher: AbortOnDropHandle<()>,
}

pub(crate) fn start(
    rt: &Handle,
    client: &Client,
    store: ClientStore,
    dsp: DspControl,
    origin: LobbyOrigin,
    stored: Option<StoredSession>,
    listener: Arc<dyn SessionListener>,
) -> Arc<MobileSession> {
    let (handle, mut updates) = match stored {
        Some(stored) => client.resume(stored),
        None => client.connect(&origin),
    };
    let draft_ids = Arc::new(Mutex::new(HashMap::new()));
    let initial = project(&origin, &updates.newest(), &store, None, None, &draft_ids);
    let latest = Arc::new(Mutex::new(initial.clone()));
    listener.on_update(initial);

    let origin_bg = origin.clone();
    let store_bg = store.clone();
    let latest_bg = latest.clone();
    let draft_ids_bg = draft_ids.clone();
    let watcher = rt.spawn(async move {
        let mut needs_auth_reason: Option<String> = None;
        let mut last_issue: Option<String> = None;
        while updates.changed().await {
            let update = updates.take();
            let mut events: Vec<MobileSessionEvent> = Vec::new();
            let me_id = update.snapshot.state.me.as_ref();
            let me_mentions = me_mention_filter(update.snapshot.state.my_username());

            for effect in update.news.0 {
                match effect {
                    UiEffect::PersistLobby(info) => {
                        let _ = store_bg.upsert_lobby(&origin_bg, &info);
                    }
                    UiEffect::NeedsAuth(why) => {
                        needs_auth_reason = Some(signed_out_text(why));
                    }
                    UiEffect::Issue(issue) => {
                        last_issue = Some(issue.message.into_owned());
                    }
                    UiEffect::SendFailed { draft, issue } => {
                        let reason = issue.message.into_owned();
                        last_issue = Some(reason.clone());
                        events.push(MobileSessionEvent::SendFailed { draft, reason });
                    }
                    UiEffect::SendRecovered { draft } => {
                        events.push(MobileSessionEvent::SendRecovered { draft });
                    }
                    UiEffect::Reconnected => {
                        last_issue = None;
                    }
                    UiEffect::MessageArrived(msg) => {
                        let is_from_me = me_id == Some(&msg.author.id);
                        let mentions_me = !is_from_me && mentions_user(&msg.content, &me_mentions);
                        let replied_to_me = !is_from_me
                            && me_id.is_some_and(|me| {
                                msg.reply_to
                                    .as_deref()
                                    .and_then(|r| r.author.as_ref())
                                    .is_some_and(|a| a.id == *me)
                            });
                        let body = os_toast::message_body(&msg);
                        events.push(MobileSessionEvent::MessageArrived {
                            message_id: msg.id.get().to_string(),
                            author_name: msg.author.username,
                            content: body,
                            mentions_me,
                            replied_to_me,
                            has_attachments: !msg.attachments.is_empty(),
                            is_from_me,
                        });
                    }
                    UiEffect::AccessRequested(req) => {
                        events.push(MobileSessionEvent::AccessRequested {
                            request_id: req.id.to_string(),
                            username: req.username.as_str().to_owned(),
                        });
                    }
                    UiEffect::AccessRequestGone(req_id) => {
                        events.push(MobileSessionEvent::AccessRequestGone {
                            request_id: req_id.to_string(),
                        });
                    }
                    UiEffect::OwnerActed { user } => {
                        events.push(MobileSessionEvent::OwnerActed {
                            user_id: user.to_string(),
                        });
                    }
                    UiEffect::Renamed(name) => {
                        events.push(MobileSessionEvent::Renamed {
                            username: name.as_str().to_owned(),
                        });
                    }
                    UiEffect::NameTaken => {
                        events.push(MobileSessionEvent::NameTaken);
                    }
                    UiEffect::Left => {
                        events.push(MobileSessionEvent::LeftLobby);
                    }
                    _ => {}
                }
            }
            let projected = project(
                &origin_bg,
                &update.snapshot,
                &store_bg,
                needs_auth_reason.clone(),
                last_issue.clone(),
                &draft_ids_bg,
            );
            *lock(&latest_bg) = projected.clone();
            listener.on_update(projected);
            for event in events {
                listener.on_event(event);
            }
        }
    });

    Arc::new(MobileSession {
        origin,
        rt: rt.clone(),
        store,
        dsp,
        handle: Mutex::new(Some(handle)),
        latest,
        draft_ids,
        _watcher: AbortOnDropHandle::new(watcher),
    })
}

fn parse_message_id(raw: &str) -> Option<MessageId> {
    raw.parse::<i64>().ok().and_then(|n| MessageId::new(n).ok())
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

    pub fn reply_message(&self, to_message_id: String, content: String) {
        if let Some(to) = parse_message_id(&to_message_id)
            && let Some(handle) = lock(&self.handle).as_mut()
        {
            handle.dispatch(Intent::Reply { content, to });
        }
    }

    pub fn edit_message(&self, message_id: String, content: String) {
        if let Some(id) = parse_message_id(&message_id)
            && let Some(handle) = lock(&self.handle).as_mut()
        {
            handle.dispatch(Intent::EditMessage { id, content });
        }
    }

    pub fn delete_message(&self, message_id: String) {
        if let Some(id) = parse_message_id(&message_id)
            && let Some(handle) = lock(&self.handle).as_mut()
        {
            handle.dispatch(Intent::DeleteMessage(id));
        }
    }

    pub fn set_reaction(&self, message_id: String, emoji: String, active: bool) {
        if let Some(id) = parse_message_id(&message_id)
            && let Some(handle) = lock(&self.handle).as_mut()
        {
            handle.dispatch(Intent::SetReaction {
                message_id: id,
                emoji,
                active,
            });
        }
    }

    pub fn notify_typing(&self) {
        if let Some(handle) = lock(&self.handle).as_mut() {
            handle.dispatch(Intent::Typing);
        }
    }

    pub fn search(&self, query: String) {
        if let Some(handle) = lock(&self.handle).as_mut() {
            handle.dispatch(Intent::Search(query));
        }
    }

    pub fn search_more(&self) {
        if let Some(handle) = lock(&self.handle).as_mut() {
            handle.dispatch(Intent::SearchMore);
        }
    }

    pub fn clear_search(&self) {
        if let Some(handle) = lock(&self.handle).as_mut() {
            handle.dispatch(Intent::ClearSearch);
        }
    }

    pub fn attach_bytes(&self, name: String, bytes: Vec<u8>) {
        if let Some(handle) = lock(&self.handle).as_mut() {
            handle.dispatch(Intent::Attach(DraftSource::Bytes {
                name,
                bytes: Arc::from(bytes),
            }));
        }
    }

    pub fn report_attach_too_large(&self) {
        if let Some(handle) = lock(&self.handle).as_mut() {
            handle.dispatch(Intent::AttachFailed(AttachError::TooLarge));
        }
    }

    pub fn report_attach_unreadable(&self) {
        if let Some(handle) = lock(&self.handle).as_mut() {
            handle.dispatch(Intent::AttachFailed(AttachError::Unreadable));
        }
    }

    pub fn retry_attachment(&self, draft_id: String) {
        let id = lock(&self.draft_ids).get(&draft_id).copied();
        if let Some(id) = id
            && let Some(handle) = lock(&self.handle).as_mut()
        {
            handle.dispatch(Intent::RetryAttachment(id));
        }
    }

    pub fn remove_attachment(&self, draft_id: String) {
        let id = lock(&self.draft_ids).get(&draft_id).copied();
        if let Some(id) = id
            && let Some(handle) = lock(&self.handle).as_mut()
        {
            handle.dispatch(Intent::RemoveAttachment(id));
        }
    }

    pub fn set_dnd(&self, dnd: bool) {
        if let Some(handle) = lock(&self.handle).as_mut() {
            handle.dispatch(Intent::SetDnd(dnd));
        }
    }

    pub fn rename(&self, username: String) -> Result<(), FfiError> {
        let parsed = Username::parse(&username).map_err(|e| FfiError::Client {
            detail: e.to_string(),
        })?;
        if let Some(handle) = lock(&self.handle).as_mut() {
            handle.dispatch(Intent::Rename(parsed));
        }
        Ok(())
    }

    pub fn leave_lobby(&self) {
        if let Some(handle) = lock(&self.handle).as_mut() {
            handle.dispatch(Intent::LeaveLobby);
        }
    }

    pub fn hand_over_and_leave(&self, user_id: String) -> Result<(), FfiError> {
        let user: UserId =
            user_id
                .parse()
                .map_err(|e: lobby_protocol::IdError| FfiError::Client {
                    detail: e.to_string(),
                })?;
        if let Some(handle) = lock(&self.handle).as_mut() {
            handle.dispatch(Intent::HandOverAndLeave(user));
        }
        Ok(())
    }

    pub fn make_owner(&self, user_id: String) -> Result<(), FfiError> {
        let user: UserId =
            user_id
                .parse()
                .map_err(|e: lobby_protocol::IdError| FfiError::Client {
                    detail: e.to_string(),
                })?;
        if let Some(handle) = lock(&self.handle).as_mut() {
            handle.dispatch(Intent::Owner {
                user,
                action: OwnerAction::MakeOwner,
            });
        }
        Ok(())
    }

    pub fn remove_member(&self, user_id: String) -> Result<(), FfiError> {
        let user: UserId =
            user_id
                .parse()
                .map_err(|e: lobby_protocol::IdError| FfiError::Client {
                    detail: e.to_string(),
                })?;
        if let Some(handle) = lock(&self.handle).as_mut() {
            handle.dispatch(Intent::Owner {
                user,
                action: OwnerAction::Remove,
            });
        }
        Ok(())
    }

    pub fn set_avatar_bytes(
        &self,
        bytes: Vec<u8>,
        zoom: f32,
        pan_x: f32,
        pan_y: f32,
    ) -> Result<(), FfiError> {
        let source = BannerSource::from_bytes("banner".to_owned(), &bytes).map_err(|e| {
            FfiError::Client {
                detail: e.to_string(),
            }
        })?;
        let encoded = source
            .encode_jpeg(BannerFraming { zoom, pan_x, pan_y })
            .map_err(|e| FfiError::Client {
                detail: e.to_string(),
            })?;
        if let Some(handle) = lock(&self.handle).as_mut() {
            handle.dispatch(Intent::SetAvatarBytes(encoded));
        }
        Ok(())
    }

    pub fn remove_avatar(&self) {
        if let Some(handle) = lock(&self.handle).as_mut() {
            handle.dispatch(Intent::RemoveAvatar);
        }
    }

    pub fn set_icon_bytes(
        &self,
        bytes: Vec<u8>,
        zoom: f32,
        pan_x: f32,
        pan_y: f32,
    ) -> Result<(), FfiError> {
        let source = BannerSource::from_bytes("banner".to_owned(), &bytes).map_err(|e| {
            FfiError::Client {
                detail: e.to_string(),
            }
        })?;
        let encoded = source
            .encode_jpeg(BannerFraming { zoom, pan_x, pan_y })
            .map_err(|e| FfiError::Client {
                detail: e.to_string(),
            })?;
        if let Some(handle) = lock(&self.handle).as_mut() {
            handle.dispatch(Intent::SetIconBytes(encoded));
        }
        Ok(())
    }

    pub fn remove_icon(&self) {
        if let Some(handle) = lock(&self.handle).as_mut() {
            handle.dispatch(Intent::RemoveIcon);
        }
    }

    pub fn add_emote(
        &self,
        name: String,
        seven_tv_id: String,
        width: u32,
        height: u32,
        animated: bool,
    ) -> Result<(), FfiError> {
        let name = EmoteName::parse(&name).map_err(|e| FfiError::Client {
            detail: e.to_string(),
        })?;
        let seven_tv_id = SevenTvId::parse(&seven_tv_id).map_err(|e| FfiError::Client {
            detail: e.to_string(),
        })?;
        let add = EmoteAdd {
            name,
            seven_tv_id,
            width: (width.min(u32::from(limits::EMOTE_MAX_EDGE)) as u16).max(1),
            height: (height.min(u32::from(limits::EMOTE_MAX_EDGE)) as u16).max(1),
            animated,
        };
        if let Some(handle) = lock(&self.handle).as_mut() {
            handle.dispatch(Intent::AddEmote(add));
        }
        Ok(())
    }

    pub fn remove_emote(&self, name: String) -> Result<(), FfiError> {
        let name = EmoteName::parse(&name).map_err(|e| FfiError::Client {
            detail: e.to_string(),
        })?;
        if let Some(handle) = lock(&self.handle).as_mut() {
            handle.dispatch(Intent::RemoveEmote(name));
        }
        Ok(())
    }

    pub fn set_member_volume(&self, user_id: String, percent: u16) -> Result<(), FfiError> {
        let user: UserId =
            user_id
                .parse()
                .map_err(|e: lobby_protocol::IdError| FfiError::Client {
                    detail: e.to_string(),
                })?;
        let volume = Volume::new(percent);
        let mut settings = self.store.load_persisted().unwrap_or_default().settings;
        settings.set_member_volume(&self.origin, &user, volume);
        let _ = self.store.set_settings(&settings);
        if let Some(handle) = lock(&self.handle).as_mut() {
            handle.dispatch(Intent::MemberVolume { user, volume });
        }
        Ok(())
    }

    pub fn finish_leave_lobby(&self) {
        if let Some(handle) = lock(&self.handle).take() {
            let task = handle.leave_lobby();
            let _ = self.rt.block_on(task);
        }
    }

    pub fn join_voice(&self) {
        if let Some(handle) = lock(&self.handle).as_mut() {
            let settings = self.store.load_persisted().unwrap_or_default().settings;
            let media = MediaConfig::devices(
                DeviceChoice::SystemDefault,
                DeviceChoice::SystemDefault,
                Arc::new(SystemDevices),
                MicLevel::default(),
                self.dsp.clone(),
            );
            handle.dispatch(Intent::JoinVoice {
                media: Box::new(media),
                volumes: settings.volumes_of(&self.origin),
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
