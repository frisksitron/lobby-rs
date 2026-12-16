//! `Session`: the whole per-Lobby logic without pixels, run by its one driver
//! ([`SessionHandle`]). A Member's action comes in as one [`Intent`]; the Session folds events
//! into `LobbyState`, keeps a deadline per outstanding command, and owns the IO it starts (REST
//! through its `IoRunner`, and the call's media), whose results come back as [`Completion`]s on
//! its event channel. It also owns this client's presence: what the person wants others to see
//! (Do Not Disturb, idle from the OS) goes with every IDENTIFY and is re-sent whenever the
//! server's snapshot says otherwise.

mod account;
mod admission;
mod cache_writer;
mod chat;
mod driver;
mod ink;
mod intent;
mod io;
mod owner;
mod presence;
mod recovery;
mod strain;
mod voice;
mod watch;

use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
    time::{Duration, Instant},
};

use lobby_protocol::{
    AccessRequest, AccessRequestId, ChatEvent, ErrorCode, Message, Presence, SequencedEvent,
    UserId, Username, VoiceFlags,
};
use tokio::{runtime::Handle, sync::mpsc};
use tracing::{debug, info, warn};

use crate::{
    ApiError, ApiKind, ClientStore, ClientTask, ConnError, Connection, LobbyOrigin, Phase,
    api::ApiClient,
    connection::{
        CmdId, CommandOk, ConnCommand, ConnEvent, LiveEvent, ReadySnapshot, SignedOutWhy,
    },
    copy,
    ink::InkPen,
    issues::{Issue, IssueKind},
    media::{ShareOpId, VideoFeed, VoiceCallId, VoiceEvent, sounds::Sound},
    state::{AccountOp, Applied, LobbyState},
    volume::Volume,
};

pub(crate) use self::driver::{RuntimeClock, drive};
use self::{
    account::Leave,
    cache_writer::{CacheOp, CacheWriter},
    chat::FailedSends,
    io::{Done, IoRunner, Op},
    voice::{Ended, VoiceCall},
};
pub use self::{
    account::PictureError,
    driver::{Clock, SessionHandle, SessionUpdate, Snapshot, Updates},
    intent::Intent,
    io::Completion,
};

pub const COMMAND_DEADLINE: Duration = Duration::from_secs(5);

const ANSWER_DEADLINE: Duration = Duration::from_secs(10);

#[derive(Debug)]
pub enum SessionEvent {
    Conn(ConnEvent),
    Completed(Completion),
    Voice {
        call: VoiceCallId,
        event: VoiceEvent,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiEffect {
    /// The Session took the send of `draft`: the composer lets go of that text, and keeps what
    /// was typed after it.
    Sent {
        draft: String,
    },
    /// A send failed: put the text back in the composer and tell `issue`. Its kind is
    /// [`IssueKind::SendRefused`], which offers no "Send again", when the Lobby refused the
    /// Message for what it is (too long, too nested, invalid): the same text would be refused
    /// again. A send the Session refuses itself is an Issue of the same kind.
    SendFailed {
        draft: String,
        issue: Issue,
    },
    /// A send reported as failed was stored after all: take its text back out of the composer
    /// and drop the error.
    SendRecovered {
        draft: String,
    },
    NeedsAuth(SignedOutWhy),
    Issue(Issue),
    Reconnected,
    PersistLobby(Box<lobby_protocol::LobbyInfo>),
    /// The Lobby accepted an owner's action on `user`; what changed arrives as its event.
    OwnerActed {
        user: UserId,
    },
    /// A Message that arrived live and was not in the chat yet: never one from READY, a history
    /// page or a gap fill. The window decides whether it is worth an OS toast.
    MessageArrived(Message),
    /// An Ask to Join that arrived live: never one READY carries. The Center keeps those.
    AccessRequested(AccessRequest),
    /// A request that was waiting is gone: handled by a Member, or handled while this device was
    /// away (READY no longer carries it).
    AccessRequestGone(AccessRequestId),
    /// The Lobby confirmed a change to this Voice session, or another Member joined or left it.
    /// Never for an action it refused. The window decides whether sounds are on.
    Sound(Sound),
    /// The Lobby took the Member's new name: the name field shows it as the Lobby wrote it.
    Renamed(Username),
    /// The name asked for is someone else's: said under the field.
    NameTaken,
    /// The Lobby let this Member leave: the window shuts the Session down with
    /// [`SessionHandle::leave_lobby`] and goes on to the next Lobby.
    Left,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UiEffects(pub Vec<UiEffect>);

impl UiEffects {
    pub fn extend(&mut self, other: UiEffects) {
        self.0.extend(other.0);
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Which command a [`CmdId`] belongs to, so its terminal outcome is handled by the right logic.
/// Voice commands name their Voice session, and share and watch commands their share or watch: a
/// late outcome of an ended one is ignored, never applied to the next.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Command {
    MessageSend {
        nonce: String,
    },
    /// An edit, delete, or reaction: the SSE broadcast changes the state, so only failure matters.
    MessageChange,
    VoiceJoin {
        call: VoiceCallId,
    },
    VoiceLeave,
    /// `previous` is what the controls showed before the request: a refusal puts it back.
    VoiceStateSet {
        call: VoiceCallId,
        previous: VoiceFlags,
    },
    RtcAnswer {
        call: VoiceCallId,
    },
    RtcRestart,
    ShareStart {
        call: VoiceCallId,
        share: ShareOpId,
    },
    ShareStop,
    Watch {
        call: VoiceCallId,
        watch: ShareOpId,
    },
    Unwatch,
    DrawingSet,
    PresenceSet,
}

#[derive(Debug, Default)]
struct PendingCommands {
    /// Each command sent and not answered, with its deadline. A Watch past it stays, with none:
    /// the server may still take or refuse it, and its answer counts.
    deadlines: HashMap<CmdId, (Command, Option<Instant>)>,
}

impl PendingCommands {
    fn insert(&mut self, id: CmdId, command: Command, now: Instant) {
        let wait = match command {
            Command::RtcAnswer { .. } => ANSWER_DEADLINE,
            _ => COMMAND_DEADLINE,
        };
        self.deadlines.insert(id, (command, Some(now + wait)));
    }

    fn remove(&mut self, id: CmdId) -> Option<Command> {
        self.deadlines.remove(&id).map(|(c, _)| c)
    }

    fn remove_send_nonce(&mut self, nonce: &str) {
        let id = self.deadlines.iter().find_map(|(id, (c, _))| match c {
            Command::MessageSend { nonce: n } if n == nonce => Some(*id),
            _ => None,
        });
        if let Some(id) = id {
            self.deadlines.remove(&id);
        }
    }

    fn expired(&mut self, now: Instant) -> Vec<(CmdId, Command)> {
        let mut gone = Vec::new();
        self.deadlines.retain(|id, (command, deadline)| {
            if deadline.is_none_or(|d| d > now) {
                return true;
            }
            gone.push((*id, command.clone()));
            *deadline = None;
            matches!(command, Command::Watch { .. })
        });
        gone
    }

    fn drain(&mut self) -> Vec<(CmdId, Command)> {
        self.deadlines.drain().map(|(id, (c, _))| (id, c)).collect()
    }

    fn next_deadline(&self) -> Option<Instant> {
        self.deadlines.values().filter_map(|(_, d)| *d).min()
    }
}

pub struct Session {
    origin: LobbyOrigin,
    pub state: LobbyState,
    cache: CacheWriter,
    conn: Connection,
    io: IoRunner,
    pending: PendingCommands,
    failed: FailedSends,
    call: Option<VoiceCall>,
    /// This Member's pen on a Screen Share.
    pen: InkPen,
    share_volume: Volume,
    voice_calls: u64,
    cmd_ids: u64,
    share_ops: u64,
    dnd: bool,
    idle: bool,
    /// The presence this connection has reported to the Lobby (via `GET /events?presence=` or an
    /// accepted `PUT /presence`), so another device changing the Member's aggregate presence never
    /// triggers a presence loop.
    presence_reported: Option<Presence>,
    /// The latest `PUT /presence` without its outcome yet, so it is not sent twice.
    presence_sent: Option<(CmdId, Presence)>,
    presence_retry_at: Option<Instant>,
    /// `ready` arrived at least once: a later Connected is a reconnect.
    connected_once: bool,
    /// When catching up via `ReadyDelta`, suppress OS toasts for replayed `chat` events through
    /// this cursor.
    delta_through: Option<u64>,
    leave: Leave,
    /// The latest Watch's decoded pictures, until the viewer takes them.
    watch_feed: Option<VideoFeed>,
    /// Effects raised outside an event's handling (an intent's refusal, a media failure), for
    /// the driver's next [`Session::take_effects`].
    queued: Vec<UiEffect>,
    /// The queued sends wait until then: the Lobby's throttle asked for it.
    queued_next_at: Option<Instant>,
    typing_sent: Option<Instant>,
    /// Active Load Older request sequence id, cleared on completion or `ReadySync::Snapshot`.
    older_req: Option<u64>,
    older_seq: u64,
    /// Events buffered by cursor while a Load Older request is in flight so they replay in order
    /// over that page if their cursor is newer than the page's MVCC snapshot.
    older_buffer: BTreeMap<u64, ChatEvent>,
    /// How many pages of history came back, the dropped ones included.
    #[cfg(feature = "test-support")]
    history_pages: u64,
    #[cfg(feature = "test-support")]
    voice_ended_seen: Vec<lobby_protocol::VoiceEnded>,
    #[cfg(feature = "test-support")]
    watch_loads: Vec<(Instant, crate::media::WatchLoad)>,
}

fn ready_of(ev: &LiveEvent) -> Option<&ReadySnapshot> {
    match ev {
        LiveEvent::ReadyReset { ready, .. } | LiveEvent::ReadyDelta { ready, .. } => Some(ready),
        _ => None,
    }
}

/// The Issue for a refusal that names a retry instant (a cooldown or a budget): it expires then.
fn retry_issue(e: &ApiError, now: Instant) -> Option<Issue> {
    let retry_after = e.retry_after?;
    let ApiKind::Server(code) = e.kind else {
        return None;
    };
    let kind = match code {
        ErrorCode::VoiceStateCooldown => IssueKind::UnmuteCooldown,
        ErrorCode::VoiceJoinCooldown => IssueKind::JoinCooldown,
        ErrorCode::SignalingRateLimited => IssueKind::SignalingRateLimited,
        ErrorCode::RateLimited => IssueKind::PresenceRateLimited,
        _ => return None,
    };
    let message = copy::issue_copy(code);
    let ms = u64::try_from(retry_after.as_millis()).ok();
    Some(Issue::new(kind, message).expiring(now, ms))
}

impl Session {
    /// Its REST calls go through `api` and its media's events, like the connection's, to `events`.
    /// It starts from `state`: the default, or what an earlier Session of the Lobby left.
    pub(crate) fn new(
        origin: LobbyOrigin,
        state: LobbyState,
        store: ClientStore,
        conn: Connection,
        rt: Handle,
        api: Arc<ApiClient>,
        events: mpsc::Sender<SessionEvent>,
    ) -> Self {
        let cache = CacheWriter::start(&rt, store, origin.clone());
        Self {
            origin,
            state,
            cache,
            conn,
            io: IoRunner::new(rt, api, events),
            pending: PendingCommands::default(),
            failed: FailedSends::default(),
            call: None,
            pen: InkPen::default(),
            share_volume: Volume::DEFAULT,
            voice_calls: 0,
            cmd_ids: 0,
            share_ops: 0,
            dnd: false,
            idle: false,
            presence_reported: None,
            presence_sent: None,
            presence_retry_at: None,
            connected_once: false,
            delta_through: None,
            leave: Leave::No,
            watch_feed: None,
            queued: Vec::new(),
            queued_next_at: None,
            typing_sent: None,
            older_req: None,
            older_seq: 0,
            older_buffer: BTreeMap::new(),
            #[cfg(feature = "test-support")]
            history_pages: 0,
            #[cfg(feature = "test-support")]
            voice_ended_seen: Vec::new(),
            #[cfg(feature = "test-support")]
            watch_loads: Vec::new(),
        }
    }

    pub fn take_effects(&mut self) -> UiEffects {
        UiEffects(std::mem::take(&mut self.queued))
    }

    pub fn origin(&self) -> &LobbyOrigin {
        &self.origin
    }

    /// The one way a Member's action comes in. A refusal is an Issue among the next effects.
    pub fn dispatch(&mut self, intent: Intent, now: Instant) {
        match intent {
            Intent::Send(draft) => self.send(&draft, None, now),
            Intent::Reply { content, to } => self.send(&content, Some(to), now),
            Intent::EditMessage { id, content } => self.edit_message(id, content, now),
            Intent::DeleteMessage(id) => self.delete_message(id, now),
            Intent::SetReaction {
                message_id,
                emoji,
                active,
            } => self.set_reaction(message_id, emoji, active, now),
            Intent::Typing => self.typing(now),
            Intent::LoadOlder => self.load_older(),
            Intent::Search(query) => self.search(query),
            Intent::SearchMore => self.search_more(),
            Intent::ClearSearch => self.clear_search(),
            Intent::Attach(source) => self.attach(source),
            Intent::AttachFailed(e) => self.attach_refused(&e),
            Intent::RetryAttachment(id) => self.retry_attachment(id),
            Intent::RemoveAttachment(id) => self.remove_attachment(id),
            Intent::JoinVoice { media, volumes } => {
                if !self.state.capabilities.voice {
                    self.raise(IssueKind::VoiceRefused, "This Lobby doesn't support Voice.");
                } else {
                    self.join_voice(*media, volumes, now);
                }
            }
            Intent::LeaveVoice => {
                if self.state.capabilities.voice {
                    self.leave_voice(now);
                }
            }
            Intent::ToggleMute => {
                if !self.state.capabilities.voice {
                    self.raise(IssueKind::VoiceRefused, "This Lobby doesn't support Voice.");
                } else {
                    self.toggle_mute(now);
                }
            }
            Intent::ToggleDeafen => {
                if !self.state.capabilities.voice {
                    self.raise(IssueKind::VoiceRefused, "This Lobby doesn't support Voice.");
                } else {
                    self.toggle_deafen(now);
                }
            }
            Intent::MemberVolume { user, volume } => self.set_member_volume(user, volume),
            Intent::ShareVolume(volume) => self.set_share_volume(volume),
            Intent::ChooseDevice { kind, choice } => self.choose_device(kind, choice),
            Intent::StartShare {
                source,
                quality,
                audio,
            } => {
                if !self.state.capabilities.screen_share {
                    self.raise(
                        IssueKind::ShareFailed,
                        "This Lobby doesn't support Screen Share.",
                    );
                } else {
                    self.start_share(source, quality, audio, now);
                }
            }
            Intent::SetShareAudio(audio) => {
                if self.state.capabilities.screen_share {
                    self.set_share_audio(audio, now);
                }
            }
            Intent::StopShare => {
                if self.state.capabilities.screen_share {
                    self.stop_share(now);
                }
            }
            Intent::Watch(sharer) => {
                if !self.state.capabilities.screen_share {
                    self.raise(
                        IssueKind::ShareFailed,
                        "This Lobby doesn't support Screen Share.",
                    );
                } else {
                    self.watch(&sharer, now);
                }
            }
            Intent::Unwatch => {
                if self.state.capabilities.screen_share {
                    self.unwatch(now);
                }
            }
            Intent::SetDrawing(enabled) => {
                if self.state.capabilities.ink {
                    self.set_drawing(enabled, now);
                }
            }
            Intent::PenDown { share, at } => {
                if self.state.capabilities.ink {
                    self.pen_down(share, at, now);
                }
            }
            Intent::PenTo(at) => {
                if self.state.capabilities.ink {
                    self.pen_to(at, now);
                }
            }
            Intent::PenUp(at) => {
                if self.state.capabilities.ink {
                    self.pen_up(at, now);
                }
            }
            Intent::SetDnd(on) => self.set_dnd(on, now),
            Intent::SetIdle(idle) => self.set_idle(idle, now),
            Intent::Vouch(id) => self.decide(&id, true),
            Intent::Decline(id) => self.decide(&id, false),
            Intent::Owner { user, action } => self.owner_action(&user, action),
            Intent::Rename(username) => self.rename(username),
            Intent::SetAvatar(path) => self.set_avatar(path),
            Intent::SetAvatarBytes(bytes) => self.set_avatar_bytes(bytes),
            Intent::RemoveAvatar => self.remove_avatar(),
            Intent::SetIcon(path) => self.set_icon(path),
            Intent::SetIconBytes(bytes) => self.set_icon_bytes(bytes),
            Intent::RemoveIcon => self.remove_icon(),
            Intent::AddEmote(add) => {
                if !self.state.capabilities.emotes_7tv {
                    self.raise(
                        IssueKind::EmoteFailed,
                        "This Lobby doesn't support 7TV emotes.",
                    );
                } else {
                    self.request(Op::AddEmote(add));
                }
            }
            Intent::RemoveEmote(name) => {
                if !self.state.capabilities.emotes_7tv {
                    self.raise(
                        IssueKind::EmoteFailed,
                        "This Lobby doesn't support 7TV emotes.",
                    );
                } else {
                    self.request(Op::RemoveEmote(name));
                }
            }
            Intent::LeaveLobby => self.leave_lobby_request(),
            Intent::HandOverAndLeave(heir) => self.hand_over_and_leave(heir),
            Intent::RetryNow => self.conn.retry_now(),
            Intent::ProbeNow => self.conn.probe_now(),
        }
        self.show_call();
    }

    pub(super) fn raise(&mut self, kind: IssueKind, message: impl Into<String>) {
        let issue = Issue::new(kind, message.into());
        self.queued.push(UiEffect::Issue(issue));
    }

    fn request(&mut self, op: Op) {
        self.io.run(op);
    }

    pub(super) fn next_cmd_id(&mut self) -> CmdId {
        self.cmd_ids += 1;
        CmdId(self.cmd_ids)
    }

    /// Sends `cmd` over REST under a fresh local id and holds `command` to its deadline. A command
    /// the connection refuses is never held.
    fn command(
        &mut self,
        cmd: ConnCommand,
        command: Command,
        now: Instant,
    ) -> Result<CmdId, ConnError> {
        let id = self.next_cmd_id();
        self.conn.send(id, cmd)?;
        self.pending.insert(id, command, now);
        Ok(id)
    }

    pub fn handle(&mut self, ev: SessionEvent, now: Instant) -> UiEffects {
        let mut fx = self.handle_event(ev, now);
        self.show_call();
        fx.extend(self.take_effects());
        fx
    }

    fn handle_event(&mut self, ev: SessionEvent, now: Instant) -> UiEffects {
        match ev {
            SessionEvent::Voice { call, event } => {
                self.on_voice_event(call, event, now);
                UiEffects::default()
            }
            SessionEvent::Conn(ConnEvent::Phase(phase)) => self.on_phase(phase, now),
            SessionEvent::Conn(ConnEvent::Disconnected) => {
                debug!("disconnected");
                self.fail_all(copy::MESSAGE_NOT_DELIVERED, now)
            }
            SessionEvent::Conn(ConnEvent::SignedOut(why)) => self.on_signed_out(why, now),
            SessionEvent::Conn(ConnEvent::StreamBuffered) => {
                self.raise(IssueKind::EventStreamBuffered, copy::EVENT_STREAM_BUFFERED);
                UiEffects::default()
            }
            SessionEvent::Conn(ConnEvent::Event(ev)) => self.on_live(&ev, now),
            SessionEvent::Conn(ConnEvent::CommandResult { id, result }) => match result {
                Ok(ok) => self.on_command_ok(id, ok, now),
                Err(err) => self.on_command_err(id, &err, now),
            },
            SessionEvent::Conn(ConnEvent::CommandSuperseded(id)) => {
                self.pending.remove(id);
                self.forget_presence_sent(id);
                UiEffects::default()
            }
            SessionEvent::Completed(Completion(done)) => self.completed(done, now),
        }
    }

    fn completed(&mut self, done: Done, now: Instant) -> UiEffects {
        match done {
            Done::Messages { page, seq, result } => return self.on_history(page, seq, result, now),
            Done::Searched {
                query,
                before,
                result,
            } => self.on_searched(query, before, result),
            Done::Decided { id, vouch, result } => return self.decided(&id, vouch, result),
            Done::OwnerActed {
                user,
                action,
                result,
            } => return self.owner_acted(&user, action, result),
            Done::UploadProgress { key, sent } => {
                self.state.drafts.progress(key, sent);
            }
            // A failed upload raises no Issue: its card says it, with Retry.
            Done::Uploaded { key, result } => {
                match &result {
                    Ok(a) => info!(draft = %key.draft, blob = %a.id, "uploaded"),
                    Err(e) => warn!(draft = %key.draft, error = %e, "upload failed"),
                }
                if self.state.drafts.finish(key, result) {
                    self.pump_uploads();
                }
            }
            Done::Renamed(result) => self.renamed(result),
            Done::Avatar(result) => self.picture_done(AccountOp::Avatar, result),
            Done::Icon(result) => self.icon_done(result),
            Done::EmoteAdded(Err(e)) => self.raise(IssueKind::EmoteFailed, e.to_string()),
            Done::EmoteAdded(Ok(_)) => {}
            Done::EmoteRemoved(Err(e)) => self.raise(IssueKind::EmoteFailed, e.to_string()),
            Done::EmoteRemoved(Ok(_)) => {}
            Done::Left(result) => self.left(result),
        }
        UiEffects::default()
    }

    fn on_phase(&mut self, phase: Phase, now: Instant) -> UiEffects {
        let mut fx = UiEffects::default();
        // A Voice session that ended with the connection stays explained after the return: its
        // notification offers Rejoin until the person joins or dismisses it.
        if phase != Phase::Connected {
            fx.extend(self.fail_all(copy::MESSAGE_NOT_DELIVERED, now));
            // Voice ends with the WebSocket and is not rejoined by itself.
            self.end_call(Some(Ended::voice(copy::VOICE_DISCONNECTED)));
            self.state.voice.leaving = false;
            self.presence_reported = None;
        }
        let back = phase == Phase::Connected && self.state.phase != Phase::Connected;
        info!(?phase, "phase");
        self.state.phase = phase;
        if back {
            if self.connected_once {
                fx.0.push(UiEffect::Reconnected);
            }
            self.connected_once = true;
            // IDENTIFY said what others should see; if the wish changed during the handshake,
            // `presence_reported` disagrees and this sends the difference.
            self.presence_retry_at = None;
            self.init_presence_reported(now);
            self.send_queued(now);
        }
        fx
    }

    /// The connection gave up for good. The close of a Leave says nothing yet: the Leave's answer
    /// tells whether the Member left or was removed.
    fn on_signed_out(&mut self, why: SignedOutWhy, now: Instant) -> UiEffects {
        match why {
            SignedOutWhy::Revoked | SignedOutWhy::Removed => {
                self.cache.send(CacheOp::ClearAccount);
            }
            SignedOutWhy::Expired => {
                self.cache.send(CacheOp::ClearCache);
            }
        }
        let mut fx = self.on_phase(Phase::NeedsAuth, now);
        match (why, &self.leave) {
            (SignedOutWhy::Removed, Leave::Asked | Leave::Closed) => self.leave = Leave::Closed,
            _ => fx.0.push(UiEffect::NeedsAuth(why)),
        }
        fx
    }

    fn on_live(&mut self, ev: &LiveEvent, now: Instant) -> UiEffects {
        let mut fx = UiEffects::default();
        let was_active = self.voice_active();
        if let Some(ready) = ready_of(ev)
            && self.state.was_reset(ready)
        {
            // The old instance's nonces mean nothing to the new one.
            info!("the Lobby was reset: local chat discarded");
            self.failed = FailedSends::default();
        }
        let roster_changed = match ev {
            LiveEvent::MemberUpsert(member) => {
                self.state.members.get(&member.id).is_none_or(|old| {
                    old.username != member.username || old.avatar != member.avatar
                })
            }
            LiveEvent::MemberRemoved(removed) => self.state.members.contains_key(&removed.user_id),
            _ => false,
        };
        let news = self.news_of(ev);
        let (applied, chat_changes) = match ev {
            LiveEvent::Chat(ev) => {
                if self.older_req.is_some() {
                    self.older_buffer.insert(ev.cursor, ev.event.clone());
                }
                let (applied, changes) = self.state.apply_chat_event(ev);
                if self.delta_through.is_some_and(|t| self.state.cursor >= t) {
                    self.delta_through = None;
                }
                (applied, Some(changes))
            }
            other => (self.state.apply(other), None),
        };
        self.follow_roster(ev, was_active, now);
        self.follow_ink();
        match applied {
            Applied::Ready => match ev {
                LiveEvent::ReadyReset { ready, page } => {
                    if self.state.phase == Phase::Connected && self.presence_reported.is_none() {
                        self.init_presence_reported(now);
                    }
                    fx.0.push(UiEffect::PersistLobby(Box::new(ready.lobby.clone())));
                    fx.extend(self.on_ready_reset(ready, page, now));
                }
                LiveEvent::ReadyDelta { ready, through } => {
                    if self.state.phase == Phase::Connected && self.presence_reported.is_none() {
                        self.init_presence_reported(now);
                    }
                    fx.0.push(UiEffect::PersistLobby(Box::new(ready.lobby.clone())));
                    self.on_ready_delta(ready, *through);
                }
                _ => {}
            },
            Applied::Confirmed { nonce } => {
                self.pending.remove_send_nonce(&nonce);
            }
            Applied::Typing(user) => self.typing_seen(user, now),
            Applied::Nothing => {}
        }
        match ev {
            LiveEvent::LobbyUpdate(lobby) => {
                self.cache
                    .send(CacheOp::UpdateLobbyInfo(Box::new((**lobby).clone())));
                fx.0.push(UiEffect::PersistLobby(Box::new((**lobby).clone())));
            }
            LiveEvent::MemberUpsert(_) | LiveEvent::MemberRemoved(_) if roster_changed => {
                if let Some(info) = &self.state.lobby {
                    let members: Vec<_> = self.state.members.values().cloned().collect();
                    self.cache.send(CacheOp::UpdateMembers {
                        instance_id: info.instance_id.clone(),
                        members,
                    });
                }
            }
            LiveEvent::EmoteUpsert(_) | LiveEvent::EmoteRemoved(_) => {
                if let Some(info) = &self.state.lobby {
                    let emotes: Vec<_> = self.state.emotes.values().cloned().collect();
                    self.cache.send(CacheOp::UpdateEmotes {
                        instance_id: info.instance_id.clone(),
                        emotes,
                    });
                }
            }
            LiveEvent::Chat(ev) => {
                self.hold_sync();
                if let (Some(info), Some(changes)) = (&self.state.lobby, chat_changes) {
                    let upserted = changes
                        .upserted
                        .iter()
                        .filter_map(|id| self.state.chat.get(id).cloned())
                        .collect();
                    let deleted = changes.deleted.into_iter().collect();
                    self.cache.send(CacheOp::ChatChanges {
                        instance_id: info.instance_id.clone(),
                        cursor: self.state.cursor,
                        upserted,
                        deleted,
                    });
                }
                if let ChatEvent::Created { message } = &ev.event {
                    fx.extend(self.recovered(std::slice::from_ref(message), now));
                }
            }
            LiveEvent::RtcOffer(offer) => self.on_offer(offer, now),
            LiveEvent::WatchDropped(dropped) => self.on_watch_dropped(dropped),
            LiveEvent::VoiceEnded(ended) => {
                #[cfg(feature = "test-support")]
                self.voice_ended_seen.push(*ended);
                self.on_voice_ended(ended);
            }
            _ => {}
        }
        fx.0.extend(news);
        fx
    }

    /// What a live event announces that the state did not know yet, read before the state takes
    /// the event in.
    fn news_of(&self, ev: &LiveEvent) -> Vec<UiEffect> {
        let waiting = |id: &AccessRequestId| self.state.access_requests.iter().any(|r| &r.id == id);
        match ev {
            LiveEvent::Chat(SequencedEvent {
                cursor,
                event: ChatEvent::Created { message },
            }) if *cursor > self.state.cursor
                && self.delta_through.is_none_or(|t| *cursor > t)
                && !self.state.chat.contains_key(&message.id) =>
            {
                vec![UiEffect::MessageArrived((**message).clone())]
            }
            LiveEvent::AccessRequestUpsert(request) if !waiting(&request.id) => {
                vec![UiEffect::AccessRequested(request.clone())]
            }
            LiveEvent::AccessRequestRemoved(removed) if waiting(&removed.id) => {
                vec![UiEffect::AccessRequestGone(removed.id.clone())]
            }
            LiveEvent::MemberUpsert(_) | LiveEvent::MemberRemoved(_) => {
                self.roster_sound(ev).into_iter().collect()
            }
            LiveEvent::ReadyReset { ready, .. } | LiveEvent::ReadyDelta { ready, .. } => self
                .state
                .access_requests
                .iter()
                .filter(|r| !ready.access_requests.iter().any(|n| n.id == r.id))
                .map(|r| UiEffect::AccessRequestGone(r.id.clone()))
                .collect(),
            _ => Vec::new(),
        }
    }

    /// A REST command succeeded; what it means belongs to the command's feature.
    fn on_command_ok(&mut self, id: CmdId, ok: CommandOk, now: Instant) -> UiEffects {
        let mut fx = UiEffects::default();
        match self.pending.remove(id) {
            Some(Command::MessageSend { nonce }) => {
                if let CommandOk::Message(msg) = ok {
                    self.state.confirm_sent_message(&msg);
                    fx.extend(self.recovered(std::slice::from_ref(&*msg), now));
                } else {
                    self.send_acked(&nonce);
                }
                self.send_queued(now);
            }
            Some(Command::PresenceSet) => self.presence_acked(id, now),
            Some(
                command @ (Command::VoiceJoin { .. }
                | Command::VoiceStateSet { .. }
                | Command::VoiceLeave
                | Command::Watch { .. }),
            ) => self.voice_acked(command, ok, now),
            _ => {}
        }
        fx
    }

    /// A REST command failed, and the command's feature says what failed.
    fn on_command_err(&mut self, id: CmdId, e: &ApiError, now: Instant) -> UiEffects {
        let mut fx = UiEffects::default();
        let Some(command) = self.pending.remove(id) else {
            warn!(error = %e, "late command error ignored");
            return fx;
        };
        let is_send = matches!(command, Command::MessageSend { .. });
        let countdown = (!is_send).then(|| retry_issue(e, now)).flatten();
        let retry_at = countdown.as_ref().and_then(|i| i.expires_at);
        let counted = countdown.is_some();
        fx.0.extend(countdown.map(UiEffect::Issue));
        let before = self.queued.len();
        match command {
            Command::MessageSend { nonce } => {
                fx.extend(self.send_failed(&nonce, e, now));
                self.send_queued(now);
            }
            Command::MessageChange => {
                self.raise(IssueKind::ChangeFailed, e.message.clone());
            }
            Command::PresenceSet => self.presence_refused(id, e, now),
            other => self.voice_refused(other, e, retry_at, now),
        }
        if counted {
            let mut at = 0;
            self.queued.retain(|effect| {
                at += 1;
                at <= before || !matches!(effect, UiEffect::Issue(_))
            });
        }
        fx
    }

    pub fn tick(&mut self, now: Instant) -> UiEffects {
        let mut fx = self.tick_deadlines(now);
        self.show_call();
        fx.extend(self.take_effects());
        fx
    }

    fn tick_deadlines(&mut self, now: Instant) -> UiEffects {
        let mut fx = UiEffects::default();
        for (id, command) in self.pending.expired(now) {
            match command {
                Command::MessageSend { nonce } => {
                    warn!(?id, nonce, "no terminal outcome within the deadline");
                    if let Some(p) = self.state.take_pending(&nonce) {
                        fx.0.push(self.failed_without_answer(p, copy::MESSAGE_NOT_DELIVERED, now));
                    }
                }
                Command::MessageChange => {
                    warn!(?id, "message change had no outcome within the deadline");
                    self.raise(IssueKind::ChangeFailed, copy::CHANGE_NOT_CONFIRMED);
                }
                Command::VoiceJoin { call } | Command::RtcAnswer { call }
                    if self.is_current(call) =>
                {
                    warn!(?id, "voice join/answer had no outcome within the deadline");
                    self.leave_with(Ended::voice(copy::VOICE_TIMED_OUT), now);
                }
                Command::VoiceStateSet { call, previous } if self.is_current(call) => {
                    warn!(?id, "voice state set had no outcome within the deadline");
                    self.apply_flags(previous);
                    self.raise(IssueKind::VoiceRefused, copy::VOICE_NOT_CONFIRMED);
                }
                Command::ShareStart { call, share } if self.is_current_share(call, share) => {
                    warn!(?id, "share start had no outcome within the deadline");
                    self.send_share_stop(now);
                    self.end_share(Some(copy::SHARE_NOT_CONFIRMED.to_owned()));
                }
                // The server may have switched all the same: the picture follows its media.
                Command::Watch { call, watch } => self.watch_timed_out(call, watch),
                // Leaving needs no outcome, and an ended session's commands no longer matter.
                Command::PresenceSet => {
                    warn!(?id, "presence update had no outcome");
                    self.forget_presence_sent(id);
                }
                Command::VoiceLeave
                | Command::VoiceJoin { .. }
                | Command::RtcAnswer { .. }
                | Command::RtcRestart
                | Command::VoiceStateSet { .. }
                | Command::ShareStart { .. }
                | Command::ShareStop
                | Command::Unwatch
                | Command::DrawingSet => {}
            }
        }
        self.state.typing.retain(|_, t| t.until > now);
        if self.presence_retry_at.is_some_and(|at| at <= now) {
            self.presence_retry_at = None;
            self.sync_presence(now);
        }
        self.send_queued(now);
        self.tick_call(now);
        self.tick_ink(now);
        fx
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        [
            self.pending.next_deadline(),
            self.call.as_ref().and_then(VoiceCall::next_deadline),
            self.presence_retry_at,
            // Kept while disconnected for the wait left at the next Connected, which sends the
            // queue itself: a deadline past then would be due on every round.
            self.queued_next_at
                .filter(|_| self.state.phase == Phase::Connected),
            self.pen.deadline(),
            self.state.typing.values().map(|t| t.until).min(),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    fn fail_all(&mut self, reason: &str, now: Instant) -> UiEffects {
        let mut fx = UiEffects::default();
        for (_id, command) in self.pending.drain() {
            if let Command::MessageSend { nonce } = command
                && let Some(p) = self.state.take_pending(&nonce)
            {
                fx.0.push(self.failed_without_answer(p, reason, now));
            }
        }
        // Re-sent after `ready` if the server's snapshot still disagrees.
        self.presence_sent = None;
        fx
    }

    /// Sign Out of this Lobby on this device, local-first: this Lobby's
    /// tokens are cleared at once (with the access token taken first, so the process dying now
    /// still leaves the device signed out), while Voice and the connection close; then, with the
    /// socket gone (so the server's 4005 never reaches a Session that is going anyway), the
    /// Lobby is told, at most 5 s, and a failure there changes nothing here.
    pub fn sign_out(self) -> ClientTask<()> {
        self.cache.send(CacheOp::ClearAccount);
        let (rt, api) = (self.io.rt.clone(), self.io.api.clone());
        let closing = self.shutdown_with_sync(false);
        ClientTask::spawn(&rt, async move {
            let token = api.forget().await;
            let _ = closing.await;
            api.tell_signed_out(token, false).await;
        })
    }

    /// After the Lobby let this Member leave: Voice and the connection close, then this Lobby's
    /// tokens are forgotten, in memory and in the store. Nothing is told to the Lobby, which has
    /// ended every session already.
    pub fn leave_lobby(self) -> ClientTask<()> {
        self.cache.send(CacheOp::ClearAccount);
        let (rt, api) = (self.io.rt.clone(), self.io.api.clone());
        let closing = self.shutdown_with_sync(false);
        ClientTask::spawn(&rt, async move {
            let _ = closing.await;
            api.clear().await;
        })
    }

    /// Stops Voice media, closes the WebSocket (1000), drains queued cache writes, and aborts
    /// HTTP; resolves once the media threads (bounded at 1.5 s) and the actor have exited. The
    /// server ends Voice when the socket closes.
    pub fn shutdown(self) -> ClientTask<()> {
        self.shutdown_with_sync(true)
    }

    fn shutdown_with_sync(self, sync_durable: bool) -> ClientTask<()> {
        let Session {
            conn, io, cache, ..
        } = self;
        let (rt, stopping) = io.shutdown();
        ClientTask::spawn(&rt, async move {
            for task in stopping {
                let _ = task.await;
            }
            let _ = conn.shutdown().await;
            cache.finish(sync_durable).await;
        })
    }
}
