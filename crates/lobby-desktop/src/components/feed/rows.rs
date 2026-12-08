//! The feed's rows as plain data: built from the Lobby state, grouped by author and time, with
//! day dividers and the New divider. The scroller view diffs them frame to frame.

use std::{
    collections::BTreeMap,
    ops::{Bound, Range},
    rc::Rc,
    sync::{Arc, Weak},
};

use rustc_hash::FxHashMap;

use chrono::NaiveDate;
use gpui_kit::SharedString;
use lobby_client::{
    LobbyState, Older, Phase, day_label, local_stamp,
    message_text::{EmoteMap, MentionNames, MessageText},
};
use lobby_protocol::{
    Attachment, BlobId, Emote, Member, Message, MessageId, ReplyRef, SevenTvId, UnixMs, UserId,
    Username, parse_seventv_reaction,
};

use super::super::emote_images::{SnippetPart, snippet_parts};

pub const GROUP_WITHIN_MS: i64 = 5 * 60 * 1000;
/// A group ends once a Message comes this long after its first, however steady the trickle: one
/// time then stands for at most ten minutes, long enough for a burst and short enough to place
/// a Message by the header above it.
const GROUP_SPAN_MS: i64 = 10 * 60 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pending {
    Sending,
    Waiting,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReactionRow {
    pub emoji: SharedString,
    /// Present when this reaction is a 7TV emote (`7tv:<id>`): `(id, width, height)`.
    pub emote: Option<(SevenTvId, u16, u16)>,
    pub count: usize,
    pub reacted: bool,
    pub names: SharedString,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplyRow {
    pub id: MessageId,
    pub author: SharedString,
    pub deleted: bool,
    pub snippet: Vec<SnippetPart>,
}

impl ReplyRow {
    fn of(reply: &ReplyRef, emotes: &EmoteMap) -> Self {
        let author: SharedString = reply
            .author
            .as_ref()
            .map(|a| a.username.as_str())
            .unwrap_or("Member")
            .to_owned()
            .into();
        let snippet = if reply.deleted {
            Vec::new()
        } else {
            let text = reply
                .content
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("Attachment");
            snippet_parts(text, emotes)
        };
        Self {
            id: reply.id,
            author,
            deleted: reply.deleted,
            snippet,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageRow {
    pub key: SharedString,
    /// `None` while it is on its way.
    pub id: Option<MessageId>,
    pub author: SharedString,
    pub avatar: Option<BlobId>,
    pub mine: bool,
    pub first: bool,
    pub time: SharedString,
    pub full_time: SharedString,
    pub markdown: SharedString,
    pub inline_meta: bool,
    pub emote_only: bool,
    pub text: SharedString,
    /// Someone else's Message that names this Member with `@name`.
    pub mentions_me: bool,
    pub pending: Option<Pending>,
    pub edited: bool,
    pub deactivated: bool,
    pub attachments: Vec<Attachment>,
    pub reply_to: Option<Box<ReplyRow>>,
    pub reactions: Vec<ReactionRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeedRow {
    History,
    Day {
        key: SharedString,
        label: SharedString,
    },
    New,
    Message(MessageRow),
}

impl FeedRow {
    pub fn as_message(&self) -> Option<&MessageRow> {
        match self {
            FeedRow::Message(m) => Some(m),
            _ => None,
        }
    }
}

/// What a Message's row needs that never changes for one version of it, made once. On Windows the
/// local-time calls cost about 2 microseconds a Message, so redoing them on every change of 5000
/// Messages took a whole frame.
#[derive(Clone)]
pub struct Converted {
    key: SharedString,
    markdown: SharedString,
    inline_meta: bool,
    emote_only: bool,
    text: SharedString,
    /// It names `mentioned` with `@name`.
    mentions_me: bool,
    day: Option<NaiveDate>,
    time: SharedString,
    full_time: SharedString,
}

impl Converted {
    /// `mentioned`: this Member, for someone else's Message.
    fn of(
        key: SharedString,
        content: &str,
        at: UnixMs,
        names: &MentionNames,
        emotes: &EmoteMap,
        mentioned: Option<&Username>,
    ) -> Self {
        let text = MessageText::of_in_with_emotes(content, names, emotes);
        let inline_meta = text.ends_in_paragraph();
        let emote_only = text.is_emote_only();
        let mut markdown = text.markdown.clone();
        if inline_meta {
            markdown.push_str(super::super::meta_room::MARKER);
        }
        let (day, time, full_time) = local_stamp(at);
        Self {
            key,
            mentions_me: mentioned.is_some_and(|me| text.mentions(me)),
            markdown: markdown.into(),
            inline_meta,
            emote_only,
            text: text.plain.into(),
            day,
            time: time.into(),
            full_time: full_time.into(),
        }
    }
}

/// Each Message's [`Converted`], by its id and when it was last edited.
pub(super) type Conversions = FxHashMap<(MessageId, Option<UnixMs>), Converted>;

/// Grouping state right after the last confirmed Message, so live tail appends and pending-row
/// updates rebuild only the tail instead of walking every loaded Message.
#[derive(Clone)]
pub(super) struct TailGroup {
    pub(super) last_confirmed_id: Option<MessageId>,
    pub(super) confirmed_len: usize,
    pub(super) confirmed_row_end: usize,
    author_id: Option<UserId>,
    at: UnixMs,
    day: Option<NaiveDate>,
    group_start: UnixMs,
    has_prev: bool,
}

impl TailGroup {
    fn empty() -> Self {
        Self {
            last_confirmed_id: None,
            confirmed_len: 0,
            confirmed_row_end: 0,
            author_id: None,
            at: UnixMs(0),
            day: None,
            group_start: UnixMs(0),
            has_prev: false,
        }
    }
}

struct RowItem<'a> {
    id: Option<MessageId>,
    author_id: Option<&'a UserId>,
    author: SharedString,
    avatar: Option<BlobId>,
    at: UnixMs,
    converted: Converted,
    pending: Option<Pending>,
    edited: bool,
    deactivated: bool,
    attachments: Vec<Attachment>,
    reply_to: Option<Box<ReplyRow>>,
    reactions: Vec<ReactionRow>,
}

fn push_row_item(
    rows: &mut Vec<Rc<FeedRow>>,
    item: RowItem<'_>,
    me: Option<&UserId>,
    today: NaiveDate,
    group: &mut TailGroup,
) {
    let Converted {
        key,
        markdown,
        inline_meta,
        emote_only,
        text,
        mentions_me,
        day,
        time,
        full_time,
    } = item.converted;
    let new_day = !group.has_prev || group.day != day;
    if new_day && let Some(d) = day {
        rows.push(Rc::new(FeedRow::Day {
            key: format!("d{d}").into(),
            label: day_label(d, today).into(),
        }));
    }
    let first = if group.has_prev {
        new_day
            || group.author_id.as_ref() != item.author_id
            || item.author_id.is_none()
            || item.at.0 < group.at.0
            || item.at.0 - group.at.0 >= GROUP_WITHIN_MS
            || item.at.0 - group.group_start.0 >= GROUP_SPAN_MS
    } else {
        true
    };
    if first {
        group.group_start = item.at;
    }
    group.has_prev = true;
    group.author_id = item.author_id.cloned();
    group.at = item.at;
    group.day = day;
    rows.push(Rc::new(FeedRow::Message(MessageRow {
        key,
        id: item.id,
        mine: item.author_id.is_some() && item.author_id == me,
        author: item.author,
        avatar: item.avatar,
        first,
        time,
        full_time,
        markdown,
        inline_meta,
        emote_only,
        text,
        mentions_me,
        pending: item.pending,
        edited: item.edited,
        deactivated: item.deactivated,
        attachments: item.attachments,
        reply_to: item.reply_to,
        reactions: item.reactions,
    })));
}

fn confirmed_item<'a>(
    m: &'a Message,
    state: &'a LobbyState,
    names: &MentionNames,
    emotes: &EmoteMap,
    cache: &mut Conversions,
) -> RowItem<'a> {
    RowItem {
        id: Some(m.id),
        author_id: Some(&m.author.id),
        author: m.author.username.clone().into(),
        avatar: m.author.avatar.clone(),
        at: m.created_at,
        converted: cache
            .entry((m.id, m.edited_at))
            .or_insert_with(|| {
                let mentioned = state
                    .my_username()
                    .filter(|_| Some(&m.author.id) != state.me.as_ref());
                let key = message_key(m.id);
                Converted::of(key, &m.content, m.created_at, names, emotes, mentioned)
            })
            .clone(),
        pending: None,
        edited: m.edited_at.is_some(),
        deactivated: m.author.deactivated,
        attachments: m.attachments.clone(),
        reply_to: m
            .reply_to
            .as_deref()
            .map(|r| Box::new(ReplyRow::of(r, emotes))),
        reactions: m
            .reactions
            .iter()
            .map(|r| {
                let reacted = state.me.as_ref().is_some_and(|me| r.users.contains(me));
                let who = r
                    .users
                    .iter()
                    .map(|uid| {
                        state
                            .members
                            .get(uid)
                            .map(|mem| mem.username.as_str())
                            .unwrap_or("Member")
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                let (emote, tooltip) = match parse_seventv_reaction(&r.emoji) {
                    Some(id) => match state.emote_by_id(&id) {
                        Some(e) => (
                            Some((id, e.width, e.height)),
                            format!(":{}: — {who}", e.name),
                        ),
                        None => (Some((id, 64, 64)), who),
                    },
                    None => (None, who),
                };
                ReactionRow {
                    emoji: r.emoji.clone().into(),
                    emote,
                    count: r.users.len(),
                    reacted,
                    names: tooltip.into(),
                }
            })
            .collect(),
    }
}

fn push_pending_rows(
    rows: &mut Vec<Rc<FeedRow>>,
    state: &LobbyState,
    names: &MentionNames,
    emotes: &EmoteMap,
    today: NaiveDate,
    group: &mut TailGroup,
) {
    let me = state.me.as_ref();
    let connected = state.phase == Phase::Connected;
    for p in &state.pending {
        let key = format!("p{}", p.nonce).into();
        let mut converted = Converted::of(key, &p.content, p.at, names, emotes, None);
        converted.text = p.draft.trim().to_owned().into();
        let item = RowItem {
            id: None,
            author_id: me,
            author: state
                .my_username()
                .map(ToString::to_string)
                .unwrap_or_default()
                .into(),
            avatar: me
                .and_then(|me| state.members.get(me))
                .and_then(|m| m.avatar.clone()),
            at: p.at,
            converted,
            pending: Some(if p.queued && !connected {
                Pending::Waiting
            } else {
                Pending::Sending
            }),
            edited: false,
            deactivated: false,
            attachments: p
                .attachments
                .iter()
                .filter_map(|d| d.attachment().cloned())
                .collect(),
            reply_to: p
                .reply_to
                .as_ref()
                .map(|r| Box::new(ReplyRow::of(r, emotes))),
            reactions: Vec::new(),
        };
        push_row_item(rows, item, me, today, group);
    }
}

pub(super) fn feed_rows_shared(
    state: &LobbyState,
    today: NaiveDate,
    names: &MentionNames,
    emotes: &EmoteMap,
    new_divider: Option<MessageId>,
    cache: &mut Conversions,
) -> (Vec<Rc<FeedRow>>, TailGroup) {
    if !state.search.query.is_empty() {
        return search_rows_shared(state, today, names, emotes, cache);
    }
    cache.retain(|(id, edited_at), _| {
        state
            .chat
            .get(id)
            .is_some_and(|m| m.edited_at == *edited_at)
    });
    let me = state.me.as_ref();
    let total = state.chat.len() + state.pending.len();
    let mut rows = Vec::with_capacity(total + 8);
    if total > 0 && state.older != Older::Unknown {
        rows.push(Rc::new(FeedRow::History));
    }
    let mut group = TailGroup::empty();
    for m in state.chat.values() {
        let item = confirmed_item(m, state, names, emotes, cache);
        push_row_item(&mut rows, item, me, today, &mut group);
        group.last_confirmed_id = Some(m.id);
    }
    group.confirmed_len = state.chat.len();
    group.confirmed_row_end = rows.len();
    let mut tail_group = group.clone();
    push_pending_rows(&mut rows, state, names, emotes, today, &mut group);
    if let Some(ix) = new_divider_index(&rows, new_divider) {
        if let FeedRow::Message(m) = Rc::make_mut(&mut rows[ix]) {
            m.first = true;
        }
        rows.insert(ix, Rc::new(FeedRow::New));
        if ix <= tail_group.confirmed_row_end {
            tail_group.confirmed_row_end += 1;
        }
    }
    (rows, tail_group)
}

fn search_rows_shared(
    state: &LobbyState,
    today: NaiveDate,
    names: &MentionNames,
    emotes: &EmoteMap,
    cache: &mut Conversions,
) -> (Vec<Rc<FeedRow>>, TailGroup) {
    let terms = super::highlight::search_terms(&state.search.query);
    let tag = query_tag(&state.search.query);
    let me = state.me.as_ref();
    let total = state.search.results.len();
    let mut rows = Vec::with_capacity(total + 8);
    if total > 0 && (state.search.has_more || state.search.loading_more) {
        rows.push(Rc::new(FeedRow::History));
    }
    let mut group = TailGroup::empty();
    // Server returns matches newest-first; show chronologically like the main feed.
    for m in state.search.results.iter().rev() {
        let mut item = confirmed_item(m, state, names, emotes, cache);
        item.converted.key = format!("s{}-{tag:08x}", m.id.get()).into();
        if !terms.is_empty() {
            item.converted.markdown =
                super::highlight::highlight_markdown(&item.converted.markdown, &terms).into();
        }
        push_row_item(&mut rows, item, me, today, &mut group);
        group.last_confirmed_id = Some(m.id);
    }
    group.confirmed_len = total;
    group.confirmed_row_end = rows.len();
    (rows, group)
}

fn query_tag(query: &str) -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    for b in query.as_bytes() {
        hash ^= u32::from(*b);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

/// Appends confirmed Messages strictly after `prev.last_confirmed_id` plus current pending rows
/// onto `rows` truncated at `prev.confirmed_row_end`.
pub(super) fn append_tail_rows(
    rows: &mut Vec<Rc<FeedRow>>,
    state: &LobbyState,
    today: NaiveDate,
    names: &MentionNames,
    emotes: &EmoteMap,
    cache: &mut Conversions,
    prev: &TailGroup,
) -> TailGroup {
    rows.truncate(prev.confirmed_row_end);
    let me = state.me.as_ref();
    let mut group = prev.clone();
    if let Some(last_id) = prev.last_confirmed_id {
        for (_, m) in state
            .chat
            .range((Bound::Excluded(last_id), Bound::Unbounded))
        {
            let item = confirmed_item(m, state, names, emotes, cache);
            push_row_item(rows, item, me, today, &mut group);
            group.last_confirmed_id = Some(m.id);
        }
    }
    group.confirmed_len = state.chat.len();
    group.confirmed_row_end = rows.len();
    let tail_group = group.clone();
    push_pending_rows(rows, state, names, emotes, today, &mut group);
    tail_group
}

fn new_divider_index(rows: &[Rc<FeedRow>], from: Option<MessageId>) -> Option<usize> {
    from.and_then(|from| {
        rows.iter().position(|r| {
            r.as_message()
                .is_some_and(|m| !m.mine && m.id.is_some_and(|id| id >= from))
        })
    })
}

pub fn feed_rows(state: &LobbyState, today: NaiveDate, cache: &mut Conversions) -> Vec<FeedRow> {
    let names = state.mention_names();
    let emotes = state.emote_map();
    let (rows, _) = feed_rows_shared(state, today, &names, &emotes, None, cache);
    rows.into_iter().map(|r| (*r).clone()).collect()
}

fn message_key(id: MessageId) -> SharedString {
    format!("m{}", id.get()).into()
}

/// The first Message from another Member after `seen`, the newest one the Member had in front of
/// them, which may have been deleted since. `None` when the loaded page does not reach back to
/// `seen`: the Messages before it are not here to compare with, so nothing is marked rather than
/// the whole page.
pub fn first_unread(state: &LobbyState, seen: MessageId) -> Option<MessageId> {
    let reaches_seen =
        state.chat.range(..=seen).next().is_some() || state.older == Older::Beginning;
    if !reaches_seen {
        return None;
    }
    state
        .chat
        .range((Bound::Excluded(seen), Bound::Unbounded))
        .find(|(_, m)| Some(&m.author.id) != state.me.as_ref())
        .map(|(id, _)| *id)
}

/// The New divider goes before `from`, or the next Message from another Member if `from` was
/// deleted.
pub fn with_new_divider(mut rows: Vec<FeedRow>, from: Option<MessageId>) -> Vec<FeedRow> {
    let at = from.and_then(|from| {
        rows.iter().position(|r| {
            r.as_message()
                .is_some_and(|m| !m.mine && m.id.is_some_and(|id| id >= from))
        })
    });
    if let Some(ix) = at {
        // The divider cuts the author's group: what follows it carries its own name and time.
        if let FeedRow::Message(m) = &mut rows[ix] {
            m.first = true;
        }
        rows.insert(ix, FeedRow::New);
    }
    rows
}

/// O(1) guard checked before walking `state.chat` or rebuilding `MentionNames`.
pub(super) struct FastPrint {
    chat: Weak<BTreeMap<MessageId, Arc<Message>>>,
    members: Weak<BTreeMap<UserId, Member>>,
    emotes: Weak<BTreeMap<String, Emote>>,
    pending: Vec<(String, bool, Vec<BlobId>)>,
    author_changes: u64,
    chat_changes: u64,
    connected: bool,
    history: bool,
    today: NaiveDate,
    me: Option<UserId>,
    new_divider: Option<MessageId>,
    search_query: String,
    search_len: usize,
    search_first: Option<MessageId>,
    search_last: Option<MessageId>,
    search_has_more: bool,
}

pub(super) fn pending_key(state: &LobbyState) -> Vec<(String, bool, Vec<BlobId>)> {
    state
        .pending
        .iter()
        .map(|p| {
            let ids = p
                .attachments
                .iter()
                .filter_map(|d| d.attachment().map(|a| a.id.clone()))
                .collect();
            (p.nonce.clone(), p.queued, ids)
        })
        .collect()
}

impl FastPrint {
    pub(super) fn of(state: &LobbyState, today: NaiveDate, new_divider: Option<MessageId>) -> Self {
        Self {
            chat: state.chat.downgrade(),
            members: state.members.downgrade(),
            emotes: state.emotes.downgrade(),
            pending: pending_key(state),
            author_changes: state.author_changes,
            chat_changes: state.chat_changes,
            connected: state.phase == Phase::Connected,
            history: state.older != Older::Unknown,
            today,
            me: state.me.clone(),
            new_divider,
            search_query: state.search.query.clone(),
            search_len: state.search.results.len(),
            search_first: state.search.results.first().map(|m| m.id),
            search_last: state.search.results.last().map(|m| m.id),
            search_has_more: state.search.has_more || state.search.loading_more,
        }
    }

    pub(super) fn same(&self, other: &Self) -> bool {
        self.chat.ptr_eq(&other.chat)
            && self.members.ptr_eq(&other.members)
            && self.emotes.ptr_eq(&other.emotes)
            && self.pending == other.pending
            && self.author_changes == other.author_changes
            && self.chat_changes == other.chat_changes
            && self.connected == other.connected
            && self.history == other.history
            && self.today == other.today
            && self.me == other.me
            && self.new_divider == other.new_divider
            && self.search_query == other.search_query
            && self.search_len == other.search_len
            && self.search_first == other.search_first
            && self.search_last == other.search_last
            && self.search_has_more == other.search_has_more
    }

    pub(super) fn same_chat(&self, other: &Self) -> bool {
        self.chat.ptr_eq(&other.chat)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Fingerprint {
    pub(super) len: usize,
    pub(super) first: Option<MessageId>,
    pub(super) last: Option<MessageId>,
    pub(super) pending: Vec<(String, bool, Vec<BlobId>)>,
    pub(super) attachments: usize,
    pub(super) deactivated: usize,
    pub(super) author_changes: u64,
    pub(super) chat_changes: u64,
    pub(super) connected: bool,
    pub(super) history: bool,
    pub(super) today: NaiveDate,
    pub(super) me: Option<UserId>,
    /// The names a mention resolves against: rows built with other ones are built again.
    pub(super) names: MentionNames,
    /// The `:name:` emotes available in this Lobby: rows built with other ones are built again.
    pub(super) emotes: EmoteMap,
    pub(super) new_divider: Option<MessageId>,
    pub(super) search_query: String,
    pub(super) search_len: usize,
    pub(super) search_first: Option<MessageId>,
    pub(super) search_last: Option<MessageId>,
    pub(super) search_has_more: bool,
}

impl Fingerprint {
    pub(super) fn of(
        state: &LobbyState,
        today: NaiveDate,
        new_divider: Option<MessageId>,
        names: MentionNames,
        emotes: EmoteMap,
    ) -> Self {
        Self {
            len: state.chat.len(),
            first: state.oldest_message(),
            last: state.newest_message(),
            pending: pending_key(state),
            attachments: state.chat.values().map(|m| m.attachments.len()).sum(),
            deactivated: state.chat.values().filter(|m| m.author.deactivated).count(),
            author_changes: state.author_changes,
            chat_changes: state.chat_changes,
            connected: state.phase == Phase::Connected,
            history: state.older != Older::Unknown,
            today,
            me: state.me.clone(),
            names,
            emotes,
            new_divider,
            search_query: state.search.query.clone(),
            search_len: state.search.results.len(),
            search_first: state.search.results.first().map(|m| m.id),
            search_last: state.search.results.last().map(|m| m.id),
            search_has_more: state.search.has_more || state.search.loading_more,
        }
    }

    /// True when only confirmed Messages strictly after `last_id` and/or pending sends changed.
    pub(super) fn can_append_tail(
        &self,
        state: &LobbyState,
        today: NaiveDate,
        new_divider: Option<MessageId>,
        names: &MentionNames,
        emotes: &EmoteMap,
        tail: &TailGroup,
    ) -> bool {
        if !state.search.query.is_empty() || !self.search_query.is_empty() {
            return false;
        }
        let Some(last_id) = tail.last_confirmed_id else {
            return false;
        };
        if state.chat.len() < tail.confirmed_len {
            return false;
        }
        if self.first != state.oldest_message()
            || self.author_changes != state.author_changes
            || self.chat_changes != state.chat_changes
            || self.connected != (state.phase == Phase::Connected)
            || self.history != (state.older != Older::Unknown)
            || self.today != today
            || self.me != state.me
            || self.new_divider != new_divider
            || &self.names != names
            || &self.emotes != emotes
            || new_divider.is_some_and(|from| from > last_id)
        {
            return false;
        }
        let added = state.chat.len() - tail.confirmed_len;
        state
            .chat
            .range((Bound::Excluded(last_id), Bound::Unbounded))
            .count()
            == added
    }

    pub(super) fn with_tail(&self, state: &LobbyState, last_id: MessageId) -> Self {
        let mut attachments = self.attachments;
        let mut deactivated = self.deactivated;
        for (_, m) in state
            .chat
            .range((Bound::Excluded(last_id), Bound::Unbounded))
        {
            attachments += m.attachments.len();
            if m.author.deactivated {
                deactivated += 1;
            }
        }
        Self {
            len: state.chat.len(),
            first: self.first,
            last: state.newest_message(),
            pending: pending_key(state),
            attachments,
            deactivated,
            author_changes: self.author_changes,
            chat_changes: self.chat_changes,
            connected: self.connected,
            history: self.history,
            today: self.today,
            me: self.me.clone(),
            names: self.names.clone(),
            emotes: self.emotes.clone(),
            new_divider: self.new_divider,
            search_query: self.search_query.clone(),
            search_len: self.search_len,
            search_first: self.search_first,
            search_last: self.search_last,
            search_has_more: self.search_has_more,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Change {
    Reset(usize),
    Splice(Range<usize>, usize),
    ToEnd,
    ToItem(usize),
}
