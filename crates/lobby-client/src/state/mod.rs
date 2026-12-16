//! `LobbyState`: the pure per-Lobby state, folded from server events. No IO
//! and no clock; `Session` owns it and decides the effects.

mod chat;
#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, BTreeSet},
    ops::{Deref, DerefMut},
    sync::Arc,
    time::Instant,
};

use lobby_protocol::{
    AccessRequest, AccessRequestId, DrawingEpoch, Email, Emote, LobbyInfo, Member, Message,
    MessageId, Presence, ReplyRef, ScreenShare, SevenTvId, ShareId, UnixMs, UserId, Username,
    VoiceSessionId, VoiceState,
};

pub use self::chat::ChatChanges;
use crate::{
    LoadedLobbyCache, Phase,
    connection::{LiveEvent, ReadySnapshot},
    drafts::{DraftAttachment, Drafts, SendBlock},
    ink::InkBoard,
    media::{ScreenSource, VoiceStats},
    message_text::{EmoteMap, MentionNames},
};

/// A part of the state that the snapshots the Session published share with it, copied on write:
/// a clone is a count, an untouched one compares by pointer, and the first change after a
/// publish copies it once.
#[derive(Debug, Default, Clone, Eq)]
pub struct Shared<T>(Arc<T>);

impl<T> Shared<T> {
    pub fn ptr_eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    pub fn downgrade(&self) -> std::sync::Weak<T> {
        Arc::downgrade(&self.0)
    }
}

impl<T: PartialEq> PartialEq for Shared<T> {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || *self.0 == *other.0
    }
}

impl<T> Deref for Shared<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T> From<T> for Shared<T> {
    fn from(v: T) -> Self {
        Self(Arc::new(v))
    }
}

impl<T: Clone> DerefMut for Shared<T> {
    fn deref_mut(&mut self) -> &mut T {
        Arc::make_mut(&mut self.0)
    }
}

/// What only the Lobby's owner does to another Member.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnerAction {
    MakeOwner,
    Remove,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingMessage {
    pub nonce: String,
    pub draft: String,
    pub content: String,
    /// Nothing went out yet: written while not connected (it goes when the connection is back),
    /// or waiting for the answer to the send before it.
    pub queued: bool,
    /// The Lobby refused it once for the send throttle and it was sent again; a second refusal
    /// is a failure.
    pub throttled: bool,
    pub at: UnixMs,
    /// What goes with it: the Ready drafts taken at Send. The row shows them from the
    /// first frame, so the confirmed Message replaces it at the same height.
    pub attachments: Vec<DraftAttachment>,
    pub reply_to: Option<ReplyRef>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum History {
    NotLoaded,
    Loading,
    Loaded,
    Failed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Older {
    #[default]
    Unknown,
    Available,
    Loading,
    Beginning,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Typist {
    pub since: Instant,
    pub until: Instant,
}

/// This client's side of Voice. Whether the Member is still connecting or In Voice, or muted, is
/// the server's snapshot (`me_voice`), shown the same on every client.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VoicePhase {
    #[default]
    Idle,
    Joining,
    InVoice {
        vsid: VoiceSessionId,
        /// The media path broke and ICE restarts are under way; Voice goes on meanwhile.
        reconnecting: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VoiceUi {
    pub phase: VoicePhase,
    /// `VOICE_LEAVE` is in flight from this device: hide our row from Voice before the roster
    /// catches up, without hiding a session active on another device while `Idle`.
    pub leaving: bool,
    pub muted: bool,
    /// Deafened plays nothing and implies muted.
    pub deafened: bool,
    /// Until then the server refuses an unmute or an undeafen.
    pub unmute_after: Option<Instant>,
    /// Until then the server refuses a Join. It outlives the call the refusal ended.
    pub join_after: Option<Instant>,
    /// The media connection over the last second, while In Voice.
    pub stats: Option<VoiceStats>,
    /// How many times the Member talked into a muted microphone in this call and was nudged. The
    /// mute button pulses once each time it grows.
    pub mute_nudges: u32,
    /// Who speaks in the call as this client has it: itself by its own VAD, the others by the V
    /// flag of the frames playing now. The rings of everyone in the call follow this, timed to
    /// the sound, not the Lobby's `VOICE_SPEAKING`.
    pub speaking: BTreeSet<UserId>,
}

/// This client's side of Screen Share. Whether a share is Streaming (public) is the server's
/// snapshot (`VoiceState.screenShare`), shown the same on every client.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ShareUi {
    pub sharing: Option<ScreenSource>,
    pub sharing_audio: bool,
    pub strain: Option<StrainWarning>,
    /// While a Watch is on: the one answer to whose share the viewer shows.
    pub watch: Option<WatchUi>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StrainRole {
    Viewer,
    Sharer,
}

/// What a link carries against what the share needs, in bits per second.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shortfall {
    pub reaching: u64,
    pub needs: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StrainCause {
    /// Packets are lost or arrive with holes. The shortfall is told when both numbers are known
    /// and the link carries less than the share needs.
    Network(Option<Shortfall>),
    /// The decoder or the encoder falls behind.
    Computer,
}

/// The one warning a share can show: a strain that held for a while and has not been healthy
/// since.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StrainWarning {
    pub role: StrainRole,
    pub cause: StrainCause,
}

/// What the viewer of another Member's share draws.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchUi {
    /// Whose pictures the viewer shows, or, before the first came, whom it connects to. A
    /// Watch of another Sharer keeps this until their first picture is in the feed.
    pub sharer: UserId,
    /// A picture of `sharer`'s share is in the feed.
    pub live: bool,
    /// The other Sharer asked for, whose first picture has not come. The server moves the
    /// Watch's Ink at its answer, so it takes none on `sharer`'s share meanwhile.
    pub coming: Option<UserId>,
    pub strain: Option<StrainWarning>,
}

/// The Member's own account operations: one of each kind at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum AccountOp {
    Rename,
    Avatar,
    Icon,
    Leave,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AccountUi {
    running: BTreeSet<AccountOp>,
    /// Where this Member's Magic Codes go, from READY: Settings → Account shows it.
    pub email: Option<Email>,
}

impl AccountUi {
    pub fn running(&self, op: AccountOp) -> bool {
        self.running.contains(&op)
    }

    pub(crate) fn start(&mut self, op: AccountOp) -> bool {
        self.running.insert(op)
    }

    pub(crate) fn finish(&mut self, op: AccountOp) {
        self.running.remove(&op);
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchState {
    pub query: String,
    pub results: Vec<Arc<Message>>,
    pub has_more: bool,
    pub loading: bool,
    pub loading_more: bool,
    pub error: Option<String>,
}

/// Capabilities resolved from `LobbyInfo.capabilities` with the strict dependency ladder
/// enforced (`voice` -> `screen_share` -> `ink`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Capabilities {
    pub emotes_7tv: bool,
    pub push: bool,
    pub voice: bool,
    pub screen_share: bool,
    pub ink: bool,
}

impl Capabilities {
    pub fn from_advertised(advertised: &[String]) -> Self {
        let has = |name: &str| advertised.iter().any(|c| c == name);
        let voice = has("voice");
        let screen_share = voice && has("screen_share");
        let ink = screen_share && has("ink");
        Self {
            emotes_7tv: has("emotes_7tv"),
            push: has("push"),
            voice,
            screen_share,
            ink,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LobbyState {
    pub phase: Phase,
    pub me: Option<UserId>,
    pub lobby: Option<LobbyInfo>,
    /// Resolved capabilities advertised by the Lobby (re-read on every `ready` and `lobby_update`).
    pub capabilities: Capabilities,
    /// Shared, so message, typing and media rounds neither compare nor copy the roster.
    pub members: Shared<BTreeMap<UserId, Member>>,
    /// Lobby-wide 7TV emotes, keyed by lowercase name.
    pub emotes: Shared<BTreeMap<String, Emote>>,
    /// Keyed by id, so REST pages and live `CHAT_EVENT`s merge without races. Shared and
    /// `Arc`-valued, so adding a Message copies the map's pointers rather than every Message body.
    pub chat: Shared<BTreeMap<MessageId, Arc<Message>>>,
    /// How many times a loaded Message's author name or avatar was rewritten by a rename or a new
    /// avatar: a view that keeps rows built from `chat` sees it move.
    pub author_changes: u64,
    /// How many times a loaded Message was edited, reacted to, or deleted.
    pub chat_changes: u64,
    /// Monotonic chat event cursor synced with the server for this Lobby instance.
    pub cursor: u64,
    pub pending: Vec<PendingMessage>,
    pub drafts: Drafts,
    pub history: History,
    pub older: Older,
    pub typing: BTreeMap<UserId, Typist>,
    pub voice: VoiceUi,
    pub share: ShareUi,
    /// The ink on each Screen Share this client sees with drawing on. A board lives while its
    /// share's drawing epoch holds, so a new epoch or the end of the share clears it.
    pub ink: BTreeMap<ShareId, InkBoard>,
    pub access_requests: Vec<AccessRequest>,
    /// Requests this client Vouched for or Declined, until the server says they are handled.
    pub deciding: BTreeSet<AccessRequestId>,
    /// The owner's actions sent and not yet answered, one per Member.
    pub owner_acting: BTreeMap<UserId, OwnerAction>,
    pub account: AccountUi,
    pub search: SearchState,
}

impl Default for LobbyState {
    fn default() -> Self {
        Self {
            phase: Phase::Connecting { attempt: 0 },
            me: None,
            lobby: None,
            capabilities: Capabilities::default(),
            members: Shared::default(),
            emotes: Shared::default(),
            chat: Shared::default(),
            author_changes: 0,
            chat_changes: 0,
            cursor: 0,
            pending: Vec::new(),
            drafts: Drafts::default(),
            history: History::NotLoaded,
            older: Older::Unknown,
            typing: BTreeMap::new(),
            voice: VoiceUi::default(),
            share: ShareUi::default(),
            ink: BTreeMap::new(),
            access_requests: Vec::new(),
            deciding: BTreeSet::new(),
            owner_acting: BTreeMap::new(),
            account: AccountUi::default(),
            search: SearchState::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Applied {
    Nothing,
    Ready,
    Confirmed { nonce: String },
    Typing(UserId),
}

impl LobbyState {
    fn apply_ready_meta(&mut self, ready: &ReadySnapshot) {
        // Another instance at the same origin: the Lobby was reset, and its Message ids start
        // over, so nothing local from before may mix with them.
        if self.was_reset(ready) {
            self.chat = Shared::default();
            self.cursor = 0;
            self.older = Older::Unknown;
        }
        self.typing.clear();
        self.me = Some(ready.me.clone());
        self.account.email = Some(ready.email.clone());
        self.capabilities = Capabilities::from_advertised(&ready.lobby.capabilities);
        self.lobby = Some(ready.lobby.clone());
        self.members = Shared::from(
            ready
                .members
                .iter()
                .map(|m| (m.id.clone(), m.clone()))
                .collect::<BTreeMap<_, _>>(),
        );
        self.emotes = Shared::from(
            ready
                .emotes
                .iter()
                .map(|e| (e.name.as_str().to_lowercase(), e.clone()))
                .collect::<BTreeMap<_, _>>(),
        );
        self.refresh_authors();
        self.sync_ink();
        self.access_requests = ready.access_requests.clone();
        self.deciding
            .retain(|id| ready.access_requests.iter().any(|r| &r.id == id));
    }

    pub fn apply(&mut self, ev: &LiveEvent) -> Applied {
        match ev {
            LiveEvent::ReadyReset { ready, .. } | LiveEvent::ReadyDelta { ready, .. } => {
                self.apply_ready_meta(ready);
                Applied::Ready
            }
            LiveEvent::AccessRequestUpsert(request) => {
                self.access_requests.retain(|r| r.id != request.id);
                let place = AccessRequest::list_order(request.created_at, &request.id);
                let at = self
                    .access_requests
                    .partition_point(|r| AccessRequest::list_order(r.created_at, &r.id) < place);
                self.access_requests.insert(at, request.clone());
                Applied::Nothing
            }
            LiveEvent::AccessRequestRemoved(removed) => {
                self.access_requests.retain(|r| r.id != removed.id);
                self.deciding.remove(&removed.id);
                Applied::Nothing
            }
            LiveEvent::MemberUpsert(member) => {
                if member.presence == Presence::Offline {
                    self.typing.remove(&member.id);
                }
                if self.members.get(&member.id) != Some(member) {
                    self.members.insert(member.id.clone(), member.clone());
                }
                self.set_deactivated(&member.id, false);
                self.refresh_authors();
                self.sync_ink();
                Applied::Nothing
            }
            LiveEvent::MemberRemoved(removed) => {
                self.members.remove(&removed.user_id);
                self.typing.remove(&removed.user_id);
                self.set_deactivated(&removed.user_id, true);
                self.sync_ink();
                Applied::Nothing
            }
            LiveEvent::TypingStart(t) => {
                let me = self.me.as_ref();
                if me == Some(&t.user_id) || !self.members.contains_key(&t.user_id) {
                    return Applied::Nothing;
                }
                Applied::Typing(t.user_id.clone())
            }
            LiveEvent::Chat(ev) => self.apply_chat_event(ev).0,
            LiveEvent::VoiceSpeaking(s) => {
                let changed = self
                    .members
                    .get(&s.user_id)
                    .and_then(|m| m.voice)
                    .is_some_and(|v| v.speaking != s.speaking);
                if changed
                    && let Some(voice) = self
                        .members
                        .get_mut(&s.user_id)
                        .and_then(|m| m.voice.as_mut())
                {
                    voice.speaking = s.speaking;
                }
                Applied::Nothing
            }
            LiveEvent::LobbyUpdate(lobby) => {
                self.capabilities = Capabilities::from_advertised(&lobby.capabilities);
                self.lobby = Some((**lobby).clone());
                Applied::Nothing
            }
            LiveEvent::EmoteUpsert(emote) => {
                self.emotes
                    .insert(emote.name.as_str().to_lowercase(), emote.clone());
                Applied::Nothing
            }
            LiveEvent::EmoteRemoved(name) => {
                self.emotes.remove(&name.as_str().to_lowercase());
                Applied::Nothing
            }
            LiveEvent::RtcOffer(_) | LiveEvent::VoiceEnded(_) | LiveEvent::WatchDropped(_) => {
                Applied::Nothing
            }
        }
    }

    /// Hydrates initial state from `<data_dir>/lobby.redb` before the WebSocket connects, so the
    /// UI renders cached history, roster, and emotes on the first frame.
    pub fn from_cache(cached: LoadedLobbyCache) -> LobbyState {
        let members = Shared::from(
            cached
                .members
                .into_iter()
                .map(|m| (m.id.clone(), m))
                .collect::<BTreeMap<_, _>>(),
        );
        let emotes = Shared::from(
            cached
                .emotes
                .into_iter()
                .map(|e| (e.name.as_str().to_lowercase(), e))
                .collect::<BTreeMap<_, _>>(),
        );
        let capabilities = Capabilities::from_advertised(&cached.info.capabilities);
        let mut state = LobbyState {
            me: Some(cached.me),
            lobby: Some(cached.info),
            capabilities,
            members,
            emotes,
            chat: Shared::from(cached.messages),
            cursor: cached.cursor,
            history: History::Loaded,
            older: if cached.has_older {
                Older::Available
            } else {
                Older::Beginning
            },
            ..LobbyState::default()
        };
        state.refresh_authors();
        state
    }

    pub fn was_reset(&self, ready: &ReadySnapshot) -> bool {
        self.lobby
            .as_ref()
            .is_some_and(|l| l.instance_id != ready.lobby.instance_id)
    }

    // Each of these looks before it writes: a write copies the Messages the last snapshot shares.
    fn set_deactivated(&mut self, author: &UserId, deactivated: bool) {
        let stale =
            |m: &Arc<Message>| &m.author.id == author && m.author.deactivated != deactivated;
        if !self.chat.values().any(stale) {
            return;
        }
        for m in self.chat.values_mut() {
            if &m.author.id == author && m.author.deactivated != deactivated {
                Arc::make_mut(m).author.deactivated = deactivated;
                self.author_changes += 1;
            }
        }
    }

    /// Messages carry their author's name, avatar, and deactivated flag as they were when stored;
    /// where the current roster says otherwise (a rename, new avatar, removal, or reactivation
    /// live or while offline), the Message follows it.
    fn refresh_authors(&mut self) {
        let check_deactivated = self.lobby.is_some();
        let stale = |m: &Arc<Message>| match self.members.get(&m.author.id) {
            Some(member) => {
                m.author.username != member.username.as_str()
                    || m.author.avatar != member.avatar
                    || (check_deactivated && m.author.deactivated)
            }
            None => check_deactivated && !m.author.deactivated,
        };
        if !self.chat.values().any(stale) {
            return;
        }
        let members = self.members.clone();
        for m in self.chat.values_mut() {
            match members.get(&m.author.id) {
                Some(member)
                    if m.author.username != member.username.as_str()
                        || m.author.avatar != member.avatar
                        || (check_deactivated && m.author.deactivated) =>
                {
                    let msg = Arc::make_mut(m);
                    msg.author.username = member.username.to_string();
                    msg.author.avatar = member.avatar.clone();
                    if check_deactivated {
                        msg.author.deactivated = false;
                    }
                    self.author_changes += 1;
                }
                None if check_deactivated && !m.author.deactivated => {
                    Arc::make_mut(m).author.deactivated = true;
                    self.author_changes += 1;
                }
                _ => {}
            }
        }
    }

    pub fn owner(&self) -> Option<&UserId> {
        self.lobby.as_ref()?.owner.as_ref()
    }

    pub fn is_owner(&self) -> bool {
        self.me.is_some() && self.owner() == self.me.as_ref()
    }

    /// The names `@name` can mention in this Lobby: its Members now.
    pub fn mention_names(&self) -> MentionNames {
        MentionNames::of(self.members.values().map(|m| &m.username))
    }

    /// The `:name:` emotes available in this Lobby now.
    pub fn emote_map(&self) -> EmoteMap {
        EmoteMap::of(self.emotes.values())
    }

    /// Looks up a Lobby emote by its 7TV id (for reaction tooltips and duplicate checks).
    pub fn emote_by_id(&self, id: &SevenTvId) -> Option<&Emote> {
        self.emotes.values().find(|e| &e.seven_tv_id == id)
    }

    pub fn my_username(&self) -> Option<&Username> {
        Some(&self.members.get(self.me.as_ref()?)?.username)
    }

    pub fn me_presence(&self) -> Option<Presence> {
        let me = self.me.as_ref()?;
        Some(self.members.get(me)?.presence)
    }

    pub fn me_voice(&self) -> Option<VoiceState> {
        let me = self.me.as_ref()?;
        self.members.get(me)?.voice
    }

    /// `user`'s Screen Share while it streams: the Lobby lists a share only once its video
    /// reached the SFU. The one read of whether a Member's share can be watched.
    pub fn share_of(&self, user: &UserId) -> Option<ScreenShare> {
        self.members.get(user)?.voice?.screen_share
    }

    /// The epoch of `share` while its Sharer has "Let viewers draw" on.
    pub fn drawing_epoch(&self, share: ShareId) -> Option<DrawingEpoch> {
        self.members
            .values()
            .filter_map(|m| m.voice?.screen_share)
            .find(|s| s.share_id == share)?
            .drawing
    }

    /// `watch` is the snapshot's, or the Session's own in the middle of a round: the snapshot's
    /// is written at its end.
    pub(crate) fn drawable_shares<'a>(
        &'a self,
        watch: Option<&'a WatchUi>,
    ) -> impl Iterator<Item = (ShareId, DrawingEpoch)> + 'a {
        let enabled = self.capabilities.ink;
        [
            watch.filter(|w| w.coming.is_none()).map(|w| &w.sharer),
            self.me.as_ref(),
        ]
        .into_iter()
        .flatten()
        .filter(move |_| enabled)
        .filter_map(|user| self.share_of(user))
        .filter_map(|s| Some((s.share_id, s.drawing?)))
    }

    pub fn may_draw(&self, share: ShareId) -> bool {
        self.drawable_shares(self.share.watch.as_ref())
            .any(|(id, _)| id == share)
    }

    /// The share a pen draws on when nothing else says: the one being watched, else the Member's
    /// own, while its drawing is on.
    pub fn pen_share(&self) -> Option<ShareId> {
        self.drawable_shares(self.share.watch.as_ref())
            .next()
            .map(|(share, _)| share)
    }

    fn sync_ink(&mut self) {
        let mut boards = std::mem::take(&mut self.ink);
        boards.retain(|share, board| self.drawing_epoch(*share) == Some(board.epoch()));
        self.ink = boards;
    }

    pub fn in_voice(&self) -> Vec<&Member> {
        let me = self.me.as_ref();
        let mut members: Vec<&Member> = self
            .members
            .values()
            .filter(|m| m.voice.is_some())
            .collect();
        members.sort_by_cached_key(|m| (Some(&m.id) != me, m.username.as_str().to_lowercase()));
        members
    }

    /// Why a Send of `draft` is not allowed right now, if it is not: the one answer for the Send
    /// button and for the Session's own check. A text the Lobby would refuse for what it is (too
    /// long, too nested) is allowed here and refused with its reason when sent.
    pub fn send_block(&self, draft: &str) -> Option<SendBlock> {
        self.drafts.send_block().or_else(|| {
            (draft.trim().is_empty() && self.drafts.is_empty()).then_some(SendBlock::Empty)
        })
    }

    /// Whether this Member may edit or delete Message `id`: it is loaded here and theirs. The
    /// Lobby checks it again.
    pub fn may_change(&self, id: MessageId) -> bool {
        self.chat
            .get(&id)
            .is_some_and(|m| self.me.as_ref() == Some(&m.author.id))
    }

    /// This Member's newest loaded Message.
    pub fn last_mine(&self) -> Option<MessageId> {
        let me = self.me.as_ref()?;
        self.chat
            .values()
            .rev()
            .find(|m| &m.author.id == me)
            .map(|m| m.id)
    }

    pub fn oldest_message(&self) -> Option<MessageId> {
        self.chat.keys().next().copied()
    }

    pub fn newest_message(&self) -> Option<MessageId> {
        self.chat.keys().next_back().copied()
    }

    pub fn typists(&self, now: Instant) -> Vec<&Member> {
        let mut typing: Vec<(&Typist, &Member)> = self
            .typing
            .iter()
            .filter(|(_, t)| t.until > now)
            .filter_map(|(id, t)| Some((t, self.members.get(id)?)))
            .collect();
        typing.sort_by_key(|(t, m)| (t.since, m.username.as_str().to_lowercase()));
        typing.into_iter().map(|(_, m)| m).collect()
    }

    /// Who is typing at `now`, in the chat's words.
    pub fn typing_line(&self, now: Instant) -> Option<String> {
        let names: Vec<String> = self
            .typists(now)
            .iter()
            .map(|m| m.username.to_string())
            .collect();
        crate::copy::typing_line(&names)
    }

    pub fn take_pending(&mut self, nonce: &str) -> Option<PendingMessage> {
        let i = self.pending.iter().position(|p| p.nonce == nonce)?;
        Some(self.pending.remove(i))
    }

    /// The sidebar order: me first, then online and idle, then offline,
    /// then by name case-insensitively.
    pub fn sidebar(&self) -> Vec<&Member> {
        let me = self.me.as_ref();
        let mut members: Vec<&Member> = self.members.values().collect();
        members.sort_by_cached_key(|m| {
            (
                Some(&m.id) != me,
                m.presence == Presence::Offline,
                m.username.as_str().to_lowercase(),
            )
        });
        members
    }
}
