//! `SessionEntity`: the window's view of the running Session. It holds the Session's handle and
//! the newest snapshot its driver published, turns each update into narrow GPUI topic
//! notifications and its news into a `SessionUiEvent`. It owns no rule, timer or IO: views act
//! through [`SessionEntity::dispatch`] and read the snapshot. Dropping it drops the handle, which
//! ends the Session with its call and its connection.

use std::{sync::Arc, time::Instant};

use futures_lite::future::yield_now;
use gpui_kit::{App, AppContext as _, Context, Entity, EventEmitter, Task};
use lobby_client::{
    ClientTask, Intent, LobbyState, Phase, SessionHandle, SessionUpdate, Snapshot, UiEffects,
    Updates, VideoFeed,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionUiEvent(pub UiEffects);

/// Narrow GPUI notification entities owned by [`SessionEntity`]. Views observe only the topic they
/// render so GPUI's observer graph skips unrelated repaints without view-side diffing caches.
pub struct MembersTopic;
pub struct EmotesTopic;
pub struct DraftsTopic;
pub struct SearchTopic;
pub struct VoiceStatsTopic;
pub struct AccountTopic;

pub struct SessionEntity {
    session: Option<SessionHandle>,
    snapshot: Arc<Snapshot>,
    dispatched: u64,
    watch_feed: Option<VideoFeed>,
    members_topic: Entity<MembersTopic>,
    emotes_topic: Entity<EmotesTopic>,
    drafts_topic: Entity<DraftsTopic>,
    search_topic: Entity<SearchTopic>,
    voice_stats_topic: Entity<VoiceStatsTopic>,
    account_topic: Entity<AccountTopic>,
    _updates: Task<()>,
    /// The Session left to sign out (the view says "Signing out…" while it closes).
    pub signing_out: bool,
}

impl EventEmitter<SessionUiEvent> for SessionEntity {}

impl SessionEntity {
    pub fn new(session: SessionHandle, mut updates: Updates, cx: &mut Context<Self>) -> Self {
        // What the Session starts from, for the first frame. Its news wait for the subscribers.
        let snapshot = updates.newest();
        let members_topic = cx.new(|_| MembersTopic);
        let emotes_topic = cx.new(|_| EmotesTopic);
        let drafts_topic = cx.new(|_| DraftsTopic);
        let search_topic = cx.new(|_| SearchTopic);
        let voice_stats_topic = cx.new(|_| VoiceStatsTopic);
        let account_topic = cx.new(|_| AccountTopic);
        // Awaiting the wake needs no reactor, so this runs on the GPUI executor. One update a
        // turn: under a flood the next wake is ready at once, and the window's input and frames
        // must get theirs in between.
        let task = cx.spawn(async move |this, cx| {
            while updates.changed().await {
                let update = updates.take();
                if this
                    .update(cx, |entity, cx| entity.install(update, cx))
                    .is_err()
                {
                    break;
                }
                yield_now().await;
            }
        });
        Self {
            session: Some(session),
            snapshot,
            dispatched: 0,
            watch_feed: None,
            members_topic,
            emotes_topic,
            drafts_topic,
            search_topic,
            voice_stats_topic,
            account_topic,
            _updates: task,
            signing_out: false,
        }
    }

    pub fn members_topic(&self) -> Entity<MembersTopic> {
        self.members_topic.clone()
    }

    pub fn emotes_topic(&self) -> Entity<EmotesTopic> {
        self.emotes_topic.clone()
    }

    pub fn drafts_topic(&self) -> Entity<DraftsTopic> {
        self.drafts_topic.clone()
    }

    pub fn search_topic(&self) -> Entity<SearchTopic> {
        self.search_topic.clone()
    }

    pub fn voice_stats_topic(&self) -> Entity<VoiceStatsTopic> {
        self.voice_stats_topic.clone()
    }

    pub fn account_topic(&self) -> Entity<AccountTopic> {
        self.account_topic.clone()
    }

    fn install(&mut self, update: SessionUpdate, cx: &mut Context<Self>) {
        if self.session.is_none() {
            return;
        }
        // A round that changed nothing a view reads (a Typing, a pen move the stroke already had)
        // costs no frame.
        let prev = std::mem::replace(&mut self.snapshot, update.snapshot);
        let next = &self.snapshot;
        let same =
            prev.shows_the_same(next) && update.news.is_empty() && update.watch_feed.is_none();
        if update.watch_feed.is_some() {
            self.watch_feed = update.watch_feed;
        }
        if !update.news.is_empty() {
            cx.emit(SessionUiEvent(update.news));
        }
        if !same {
            self.notify_changed_topics(&prev, next, cx);
            cx.notify();
        }
    }

    fn notify_changed_topics(&self, prev: &Snapshot, next: &Snapshot, cx: &mut App) {
        let a = &prev.state;
        let b = &next.state;
        let members_ptr_changed = !a.members.ptr_eq(&b.members);
        if members_ptr_changed
            || (a.phase == Phase::Connected) != (b.phase == Phase::Connected)
            || a.me != b.me
            || a.owner() != b.owner()
            || a.voice.phase != b.voice.phase
            || a.voice.muted != b.voice.muted
            || a.voice.deafened != b.voice.deafened
            || a.voice.speaking != b.voice.speaking
            || a.share.sharing.is_some() != b.share.sharing.is_some()
            || watch_key(a) != watch_key(b)
            || prev.dnd != next.dnd
            || a.owner_acting.len() != b.owner_acting.len()
            || !a.owner_acting.keys().eq(b.owner_acting.keys())
        {
            cx.notify(self.members_topic.entity_id());
        }
        if !a.emotes.ptr_eq(&b.emotes) {
            cx.notify(self.emotes_topic.entity_id());
        }
        if a.drafts.items() != b.drafts.items() {
            cx.notify(self.drafts_topic.entity_id());
        }
        if a.search != b.search {
            cx.notify(self.search_topic.entity_id());
        }
        if a.voice.stats != b.voice.stats {
            cx.notify(self.voice_stats_topic.entity_id());
        }
        if a.account != b.account || a.me != b.me || members_ptr_changed {
            cx.notify(self.account_topic.entity_id());
        }
    }

    fn notify_all_topics(&self, cx: &mut App) {
        cx.notify(self.members_topic.entity_id());
        cx.notify(self.emotes_topic.entity_id());
        cx.notify(self.drafts_topic.entity_id());
        cx.notify(self.search_topic.entity_id());
        cx.notify(self.voice_stats_topic.entity_id());
        cx.notify(self.account_topic.entity_id());
    }

    pub fn origin(&self) -> Option<&lobby_client::LobbyOrigin> {
        self.session.as_ref().map(SessionHandle::origin)
    }

    pub fn state(&self) -> Option<&LobbyState> {
        self.session.as_ref().map(|_| &*self.snapshot.state)
    }

    /// The state with its `Arc`, which stays the same while the state does.
    pub fn shared_state(&self) -> Option<&Arc<LobbyState>> {
        self.session.as_ref().map(|_| &self.snapshot.state)
    }

    /// The one way a view acts on the Lobby. A refusal comes back as an Issue among the news of
    /// an update; what changed is in its snapshot. Returns the Intent's number for
    /// [`SessionEntity::taken`].
    pub fn dispatch(&mut self, intent: Intent, _: &mut Context<Self>) -> u64 {
        let Some(session) = self.session.as_mut() else {
            return 0;
        };
        self.dispatched = session.dispatch(intent);
        self.dispatched
    }

    /// Whether the snapshot shown has taken the Intent `dispatch` numbered `n`.
    pub fn taken(&self, n: u64) -> bool {
        self.snapshot.intents >= n
    }

    /// Whether the snapshot shown has taken every Intent dispatched so far.
    pub fn caught_up(&self) -> bool {
        self.session.is_none() || self.taken(self.dispatched)
    }

    /// The pictures of the newest Watch the Session took, once.
    pub fn take_watch_feed(&mut self) -> Option<VideoFeed> {
        self.watch_feed.take()
    }

    /// What this Member's running share sends, drawn without the network.
    pub fn own_share_feed(&self) -> Option<VideoFeed> {
        self.snapshot.own_share_feed()
    }

    pub fn pen_is_down(&self) -> bool {
        self.snapshot.pen_down
    }

    pub fn typing_line(&self, now: Instant) -> Option<String> {
        self.snapshot.typing_line(now)
    }

    pub fn dnd(&self) -> bool {
        self.snapshot.dnd
    }

    pub fn idle(&self) -> bool {
        self.snapshot.idle
    }

    pub fn sign_out(&mut self, cx: &mut Context<Self>) -> ClientTask<()> {
        self.signing_out = true;
        self.notify_all_topics(cx);
        cx.notify();
        match self.session.take() {
            Some(session) => session.sign_out(),
            None => ClientTask::ready(()),
        }
    }

    /// The Lobby let this Member leave: the Session is shut down and the Lobby's tokens forgotten.
    pub fn leave_lobby(&mut self, cx: &mut Context<Self>) -> ClientTask<()> {
        self.signing_out = true;
        self.notify_all_topics(cx);
        cx.notify();
        match self.session.take() {
            Some(session) => session.leave_lobby(),
            None => ClientTask::ready(()),
        }
    }

    pub fn shutdown(&mut self, cx: &mut Context<Self>) -> ClientTask<()> {
        self.notify_all_topics(cx);
        cx.notify();
        match self.session.take() {
            Some(session) => session.shutdown(),
            None => ClientTask::ready(()),
        }
    }
}

fn watch_key(
    state: &LobbyState,
) -> Option<(&lobby_protocol::UserId, Option<&lobby_protocol::UserId>)> {
    state
        .share
        .watch
        .as_ref()
        .map(|w| (&w.sharer, w.coming.as_ref()))
}
