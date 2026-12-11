//! The Chat feed: group-chat rows (author banner pills and Message bubbles with Markdown), day
//! dividers, "Load Older Messages" at the top, and the typing line, "Jump to latest" and "New
//! latest" and "New Messages" pill floating over the foot, so nothing moves when they come and
//! go. Each text Message stands on its own surface; attachments stand beside it on the same side.
//!
//! The list is gpui-kit's `MessageScroller`. Rows are diffed against the last frame's (common
//! prefix and suffix), so a Message arriving, a pending one confirmed or a page prepended
//! re-measures only what changed. The scroller's list is top-aligned, so a blank first row fills
//! what a short chat leaves above it, keeping its Messages on the composer.

mod highlight;
mod rows;

use std::{
    cell::Cell,
    collections::BTreeMap,
    rc::Rc,
    sync::{Arc, Weak},
    time::{Duration, Instant},
};

use rustc_hash::{FxHashMap, FxHashSet};

use chrono::NaiveDate;
use gpui_kit::{
    Animation, AnimationExt as _, AnyElement, App, AppContext as _, Context, Corners, Entity,
    FontWeight, HighlightStyle, Hsla, ImageSource, InteractiveElement as _, IntoElement,
    ParentElement as _, RenderOnce, Role, SharedString, StatefulInteractiveElement as _,
    StyleRefinement, Styled as _, Subscription, TestSupportExt as _, Window,
    assets::IconName,
    base::{SelectionFormat, TextSelection, TextView, TextViewStyle, spring, v_flex},
    div,
    prelude::FluentBuilder as _,
    pulsating_between, px, rems,
};
use lobby_client::{
    History, LobbyState, Older, Phase, copy,
    message_text::{EmoteMap, MentionNames},
};
use lobby_protocol::{Emote, Member, MessageId, UserId};

use rows::{
    Change, Conversions, FastPrint, Fingerprint, TailGroup, append_tail_rows, feed_rows_shared,
    first_unread, pending_key,
};
pub use rows::{FeedRow, GROUP_WITHIN_MS, MessageRow, Pending, feed_rows, with_new_divider};

use super::{
    BORDER, ICON_SM, ICON_XS, PULSE_FPS, SURFACE_PAD,
    attachment_card::{Cards, attachment_cards_with_radius},
    banner::{BANNER_RIM_ALPHA, banner_backdrop, banner_rim, banner_shadowed},
    context_menu::{menu_frame, menu_item},
    emote_chip::EmoteChip,
    emote_images::{
        EmoteSlot, FeedEmoteLayer, REPLY_EMOTE_HEIGHT, emote_box, render_emote_snippet,
        synced_emote_img,
    },
    mention_chip::MentionChip,
    meta_room::MetaRoom,
};
use crate::{
    clipboard,
    kit::{
        ActiveTheme as _,
        menu::{ContextMenuExt as _, PopupMenu},
        message_scroller::{MessageScroller, MessageScrollerState},
    },
    scale::{device_in, u},
    ui::{self, Icon, Spinner, Surface, motion},
};

/// Author label above the first Message of a run by another Member; wears a banner pill when
/// they have a banner, or stays plain text in the same slot so banners never shift layout.
const AUTHOR_PILL_H: f32 = 24.;
/// Matches the default 248 x 42 Member row's inner banner ratio (`246:40` vs `136:22`).
const AUTHOR_PILL_MIN_W: f32 = 138.;
const AUTHOR_PILL_PAD_X: f32 = 9.;
/// Above the first Message of a run by one author.
pub const GROUP_GAP: f32 = 14.;
const GROUP_GAP_AFTER_DIVIDER: f32 = 4.;
/// Above a later Message of the same run.
const LATER_ROW_GAP: f32 = 5.;
pub(crate) const BUBBLE_PAD_X: f32 = 13.;
pub(crate) const BUBBLE_PAD_Y: f32 = 7.;
const BUBBLE_MEDIA_PAD_X: f32 = 6.;
const BUBBLE_RADIUS: f32 = ui::CHAT_RADIUS;
const JOINED_RADIUS: f32 = ui::filled_radius(BUBBLE_RADIUS, BORDER + BUBBLE_PAD_X);
const BUBBLE_MAX: f32 = 0.76;

pub const ROW_INSET: f32 = SURFACE_PAD + BORDER;
pub(crate) const AVATAR_GAP: f32 = 9.;
const PAGE_SCROLLBAR_INSET: f32 = 2.;
use super::tokens::{BODY_LINE_HEIGHT, BODY_TEXT_SIZE};
/// Only a Message still on its way after this long gets a spinner; before that
/// its colour says it, so a quick send never flickers.
pub const SENDING_MARK_AFTER: Duration = Duration::from_secs(1);
/// How long a jumped-to Message softly pulses so the eye finds it even when no scroll happened.
const JUMP_HIGHLIGHT: Duration = Duration::from_millis(900);
/// Load Older, Loading and Beginning share one height, so the feed never shifts.
pub const HISTORY_ROW: f32 = 44.;
/// The longest line of a Message.
const MEASURE: f32 = 720.;

fn scrollbar_lane(column: ContentColumn) -> f32 {
    column.visible_inset() - ROW_INSET - PAGE_SCROLLBAR_INSET
}
/// Room under the last row for the typing line, which floats there.
pub(crate) const PAGE_FOOT_ROOM: f32 = 15.;
const PILL_BAND: f32 = 44.;

/// The chat column in design pixels. The rows pad themselves into it because list padding would
/// break the scroll extent.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ContentColumn {
    width: f32,
}

impl ContentColumn {
    pub(crate) fn in_page(main_w: f32) -> Self {
        Self { width: main_w }
    }

    pub fn width(self) -> f32 {
        self.width
    }

    pub fn margin(self) -> f32 {
        0.
    }

    pub fn visible_inset(self) -> f32 {
        ui::PAGE_INSET
    }

    /// The widest an attachment card gets: the text's room in a row.
    pub fn card_max_w(self) -> f32 {
        self.bubble_max_w() - 2. * (BORDER + BUBBLE_MEDIA_PAD_X)
    }

    fn bubble_max_w(self) -> f32 {
        let content_w = self.width - 2. * ui::PAGE_INSET;
        (BUBBLE_MAX * content_w).min(MEASURE + 2. * (BORDER + BUBBLE_PAD_X))
    }

    fn foot_room(self) -> f32 {
        PAGE_FOOT_ROOM
    }
}

pub type FeedAction = Rc<dyn Fn(&mut Window, &mut App)>;

/// Actions triggered from a Message row (hover bar, reaction pills, reply quote, context menu).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MessageChange {
    Edit,
    Delete,
    Reply,
    React { emoji: String, active: bool },
    OpenReactionPicker(gpui_kit::Point<gpui_kit::Pixels>),
    JumpTo(MessageId),
}

const QUICK_REACTIONS: &[(&str, &str, &str)] = &[
    ("menu-react-0", "👍", "👍 ✓"),
    ("menu-react-1", "❤️", "❤️ ✓"),
    ("menu-react-2", "😂", "😂 ✓"),
    ("menu-react-3", "🔥", "🔥 ✓"),
    ("menu-react-4", "🎉", "🎉 ✓"),
    ("menu-react-5", "👀", "👀 ✓"),
];
const HOVER_REACTIONS: &[&str] = &["👍", "❤️", "😂"];

pub type ChangeMessage = Rc<dyn Fn(MessageId, MessageChange, &mut Window, &mut App)>;

pub struct Feed {
    scroller: Entity<MessageScrollerState>,
    _scrolled: Subscription,
    rows: Rc<Vec<Rc<FeedRow>>>,
    print: Option<Fingerprint>,
    fast: Option<FastPrint>,
    names_cache: Option<(Weak<BTreeMap<UserId, Member>>, MentionNames)>,
    emotes_cache: Option<(Weak<BTreeMap<String, Emote>>, EmoteMap)>,
    tail: Option<TailGroup>,
    /// The state last synced. Weak, so it keeps no old state alive, and its allocation is never
    /// reused for another state that would compare equal.
    synced: Option<(Weak<LobbyState>, NaiveDate, Option<MessageId>)>,
    cache: Conversions,
    changes: Vec<Change>,
    unseen: Rc<Cell<usize>>,
    first_unseen: Rc<Cell<Option<MessageId>>>,
    /// The Message the New divider goes before; [`with_new_divider`] says where if it was deleted.
    new_divider: Option<MessageId>,
    /// The newest Message the Member had seen when this Lobby was opened, until the first page
    /// has been laid out and the New divider placed after it.
    seen_before: Option<MessageId>,
    spacer: Rc<Cell<f32>>,
    /// When each Message that came in while the feed followed its end arrived, by row key, until
    /// its row has risen into place.
    arrivals: FxHashMap<SharedString, Instant>,
    /// The Message jumped to from a reply quote or search result, while its highlight pulse fades.
    highlighted: Option<(MessageId, Instant)>,
    /// The rows or the window changed: the blank row grows back while the feed follows the tail,
    /// then is trimmed to what the rows leave free.
    refill: bool,
    window_h: f32,
    rem: f32,
    cards_max_w: Cell<f32>,
    emote_layer: FeedEmoteLayer,
}

impl Feed {
    /// `seen_before` is the newest Message the Member had in front of them the last time they
    /// had this Lobby open: what came after it gets the New divider.
    pub fn new<V: 'static>(seen_before: Option<MessageId>, cx: &mut Context<V>) -> Self {
        let scroller = cx.new(|cx| MessageScrollerState::new(1, cx));
        let unseen = Rc::new(Cell::new(0));
        let first_unseen = Rc::new(Cell::new(None));
        let (count, first) = (unseen.clone(), first_unseen.clone());
        let _scrolled = cx.observe(&scroller, move |_, scroller, cx| {
            if !scroller.read(cx).is_scrolled_up() {
                count.set(0);
                first.set(None);
            }
            cx.notify();
        });
        Self {
            scroller,
            _scrolled,
            rows: Rc::new(Vec::new()),
            print: None,
            fast: None,
            names_cache: None,
            emotes_cache: None,
            tail: None,
            synced: None,
            cache: FxHashMap::default(),
            changes: Vec::new(),
            unseen,
            first_unseen,
            new_divider: None,
            seen_before,
            spacer: Rc::new(Cell::new(0.)),
            arrivals: FxHashMap::default(),
            highlighted: None,
            refill: true,
            window_h: 0.,
            rem: 0.,
            cards_max_w: Cell::new(0.),
            emote_layer: FeedEmoteLayer::new(cx),
        }
    }

    pub fn rows(&self) -> &[Rc<FeedRow>] {
        &self.rows
    }

    pub fn emote_layer_element(&self) -> AnyElement {
        self.emote_layer.element()
    }

    pub fn scroller(&self) -> &Entity<MessageScrollerState> {
        &self.scroller
    }

    pub fn unseen(&self) -> usize {
        self.unseen.get()
    }

    pub fn at_bottom(&self, cx: &App) -> bool {
        !self.scroller.read(cx).is_scrolled_up()
    }

    pub fn scroll_to_end(&mut self, cx: &mut App) {
        self.scroller.update(cx, |s, cx| s.scroll_to_end(cx));
        self.unseen.set(0);
        self.first_unseen.set(None);
    }

    pub fn jump(&mut self, cx: &mut App) {
        let first = self.first_unseen.get();
        if self.unseen.get() > 0
            && let Some(first) = first
        {
            self.new_divider = Some(first);
        }
        self.scroll_to_end(cx);
    }

    pub fn scroll_to_message(&mut self, id: MessageId, cx: &mut App) -> bool {
        let Some(ix) = self
            .rows
            .iter()
            .position(|r| r.as_message().is_some_and(|m| m.id == Some(id)))
        else {
            return false;
        };
        let target = ix + 1;
        let already_visible = {
            let s = self.scroller.read(cx);
            let top = s.logical_scroll_top();
            // When at the bottom, every row at or below `top` is already visible. Calling
            // `scroll_to_item` on one would drop tail-following for one frame and flash "Jump to
            // latest" before layout clamps it back.
            !s.is_scrolled_up()
                && top.item_ix < s.item_count()
                && (target > top.item_ix
                    || (target == top.item_ix && top.offset_in_item <= gpui_kit::Pixels::ZERO))
        };
        if !already_visible {
            self.scroller
                .update(cx, |s, cx| s.scroll_to_item(target, cx));
        }
        self.highlighted = Some((id, cx.background_executor().now()));
        true
    }

    pub fn sent(&mut self, cx: &mut App) {
        self.new_divider = None;
        self.scroll_to_end(cx);
    }

    pub fn cards_max_w(&self) -> f32 {
        self.cards_max_w.get()
    }

    fn mention_names(&mut self, state: &LobbyState) -> MentionNames {
        let members = state.members.downgrade();
        if let Some((cached_members, names)) = &self.names_cache
            && cached_members.ptr_eq(&members)
        {
            return names.clone();
        }
        let names = state.mention_names();
        self.names_cache = Some((members, names.clone()));
        names
    }

    fn emote_map(&mut self, state: &LobbyState) -> EmoteMap {
        let emotes = state.emotes.downgrade();
        if let Some((cached_emotes, map)) = &self.emotes_cache
            && cached_emotes.ptr_eq(&emotes)
        {
            return map.clone();
        }
        let map = state.emote_map();
        self.emotes_cache = Some((emotes, map.clone()));
        map
    }

    /// The rows for `state`. The same `Arc` on the same day, with the same "New" divider, is a
    /// state already synced: nothing is walked. Returns whether the rows changed.
    pub fn sync(&mut self, state: &Arc<LobbyState>, today: NaiveDate, cx: &App) -> bool {
        // Once READY's Messages are in: a Lobby switched back to first shows the feed it kept.
        let caught_up = state.phase == Phase::Connected && state.history == History::Loaded;
        if caught_up
            && !state.chat.is_empty()
            && let Some(seen) = self.seen_before.take()
        {
            self.new_divider = first_unread(state, seen);
        }
        let synced = (Arc::downgrade(state), today, self.new_divider);
        if self
            .synced
            .as_ref()
            .is_some_and(|(s, d, n)| s.ptr_eq(&synced.0) && *d == synced.1 && *n == synced.2)
        {
            return false;
        }
        self.synced = Some(synced);
        let fast = FastPrint::of(state, today, self.new_divider);
        if self.fast.as_ref().is_some_and(|prev| prev.same(&fast)) {
            return false;
        }
        let was_searching = self
            .print
            .as_ref()
            .is_some_and(|p| !p.search_query.is_empty());
        let now_searching = !state.search.query.is_empty();
        let names = self.mention_names(state);
        let emotes = self.emote_map(state);
        let can_tail = !self.rows.is_empty()
            && self
                .print
                .as_ref()
                .zip(self.tail.as_ref())
                .is_some_and(|(p, t)| {
                    p.can_append_tail(state, today, self.new_divider, &names, &emotes, t)
                });
        let (new, prefix_hint) = if can_tail {
            let tail = self.tail.as_ref().expect("checked above").clone();
            let last_id = tail.last_confirmed_id.expect("checked above");
            let prev_print = self.print.as_ref().expect("checked above");
            let next_print = prev_print.with_tail(state, last_id);
            if *prev_print == next_print {
                self.fast = Some(fast);
                return false;
            }
            self.print = Some(next_print);
            self.fast = Some(fast);
            let mut next_rows = (*self.rows).clone();
            let next_tail = append_tail_rows(
                &mut next_rows,
                state,
                today,
                &names,
                &emotes,
                &mut self.cache,
                &tail,
            );
            self.tail = Some(next_tail);
            (Rc::new(next_rows), tail.confirmed_row_end)
        } else {
            let same_chat = self.fast.as_ref().is_some_and(|prev| prev.same_chat(&fast));
            let print = if same_chat && let Some(prev) = &self.print {
                // `state.chat` is the exact same Arc: skip walking it for attachment and
                // deactivated counts.
                Fingerprint {
                    len: prev.len,
                    first: prev.first,
                    last: prev.last,
                    pending: pending_key(state),
                    attachments: prev.attachments,
                    deactivated: prev.deactivated,
                    author_changes: state.author_changes,
                    chat_changes: state.chat_changes,
                    connected: state.phase == Phase::Connected,
                    history: state.older != Older::Unknown,
                    today,
                    me: state.me.clone(),
                    names: names.clone(),
                    emotes: emotes.clone(),
                    new_divider: self.new_divider,
                    search_query: state.search.query.clone(),
                    search_len: state.search.results.len(),
                    search_first: state.search.results.first().map(|m| m.id),
                    search_last: state.search.results.last().map(|m| m.id),
                    search_has_more: state.search.has_more || state.search.loading_more,
                }
            } else {
                Fingerprint::of(
                    state,
                    today,
                    self.new_divider,
                    names.clone(),
                    emotes.clone(),
                )
            };
            if self.print.as_ref() == Some(&print) {
                self.fast = Some(fast);
                return false;
            }
            if self.print.as_ref().is_some_and(|p| {
                p.me != print.me || p.names != print.names || p.emotes != print.emotes
            }) || state.chat.is_empty()
            {
                self.cache.clear();
            }
            self.print = Some(print);
            self.fast = Some(fast);
            let (rows, tail) = feed_rows_shared(
                state,
                today,
                &names,
                &emotes,
                self.new_divider,
                &mut self.cache,
            );
            self.tail = Some(tail);
            (Rc::new(rows), 0)
        };
        let old = std::mem::replace(&mut self.rows, new.clone());
        self.refill = true;
        if old.is_empty() || new.is_empty() || was_searching != now_searching {
            self.changes.push(Change::Reset(new.len() + 1));
            self.changes.push(Change::ToEnd);
            self.unseen.set(0);
            self.first_unseen.set(None);
            return true;
        }
        let scroller = self.scroller.read(cx);
        let following = scroller.is_following_tail();
        let near = !scroller.is_scrolled_up();
        let top = scroller.logical_scroll_top();
        let prefix = prefix_hint
            + old[prefix_hint..]
                .iter()
                .zip(new[prefix_hint..].iter())
                .take_while(|(a, b)| Rc::ptr_eq(a, b) || a == b)
                .count();
        let suffix = old[prefix..]
            .iter()
            .rev()
            .zip(new[prefix..].iter().rev())
            .take_while(|(a, b)| Rc::ptr_eq(a, b) || a == b)
            .count();
        let removed = prefix + 1..old.len() - suffix + 1;
        let added = new.len() - prefix - suffix;
        let (gone, came) = (
            &old[prefix..old.len() - suffix],
            &new[prefix..new.len() - suffix],
        );
        let before: FxHashSet<&SharedString> = gone
            .iter()
            .filter_map(|r| r.as_message().map(|m| &m.key))
            .collect();
        let fresh: Vec<&MessageRow> = came
            .iter()
            .filter_map(|r| r.as_message())
            .filter(|m| !before.contains(&m.key))
            .collect();
        let sent = fresh.iter().any(|m| m.mine && m.pending.is_some());
        // Below a Message already in the feed they came in; a page of older ones lands above.
        let below = prefix_hint > 0 || old[..prefix].iter().any(|r| r.as_message().is_some());
        if (near || sent) && below && !cx.reduce_motion() {
            self.arrived(gone, came, &fresh, cx.background_executor().now());
        }
        // News is what came after the newest Message the Lobby had confirmed, not a changed last
        // row: sends on their way stay under it, and a page of older Messages can regroup every
        // row under it, the newest too (a new day or a group's ten minutes now start elsewhere).
        let id = |r: &Rc<FeedRow>| r.as_message().and_then(|m| m.id);
        let (oldest, newest) = (old.iter().find_map(id), old.iter().rev().find_map(id));
        let older = fresh
            .iter()
            .any(|m| m.id.zip(oldest).is_some_and(|(id, oldest)| id < oldest));
        let news: Vec<&MessageRow> = fresh
            .iter()
            .copied()
            .filter(|m| m.id.zip(newest).is_none_or(|(id, newest)| id > newest))
            .collect();
        let tail = !news.is_empty() || (suffix == 0 && !older);
        let to_end = tail && (near || sent);
        if to_end {
            self.unseen.set(0);
            self.first_unseen.set(None);
        } else if tail {
            let mut others = news.iter().filter(|m| !m.mine);
            if let Some(first) = others.next() {
                if self.unseen.get() == 0 {
                    self.first_unseen.set(first.id);
                }
                self.unseen.set(self.unseen.get() + 1 + others.count());
            }
        }
        // What the Member is reading stays in sight: the Message at the top of the view, or,
        // above the first Message (at the History row), the first Message in view. The kit
        // scrolls to a row's top only, and a splice over the top row drops its offset.
        let (mut held, mut to) = (None, None);
        if !to_end
            && !following
            && top.item_ix < removed.end
            && (top.item_ix >= removed.start || older)
        {
            let row = top.item_ix.saturating_sub(1);
            let reading = old.iter().enumerate().skip(row).find_map(|(ix, r)| {
                let key = &r.as_message()?.key;
                let at = new
                    .iter()
                    .position(|n| n.as_message().is_some_and(|m| &m.key == key))?;
                Some((ix, at))
            });
            match reading {
                Some((ix, at)) if ix == row && top.item_ix > 0 => {
                    held = (top.item_ix >= removed.start).then_some((ix, at));
                }
                Some((_, at)) if at > 0 && matches!(*new[at - 1], FeedRow::Day { .. }) => {
                    to = Some(at - 1);
                }
                Some((_, at)) => to = Some(at),
                None => to = Some(new.len() - suffix),
            }
        }
        match held {
            // The rows above and below the one at the top are spliced apart, so the list keeps
            // it and its offset. The kit measures it again as the second splice's neighbour.
            Some((ix, at)) => {
                let below = old.len() - suffix - ix - 1;
                let (above, after) = (at - prefix, new.len() - suffix - at - 1);
                self.changes.push(Change::Splice(prefix + 1..ix + 1, above));
                self.changes
                    .push(Change::Splice(at + 2..at + 2 + below, after));
            }
            None => self.changes.push(Change::Splice(removed, added)),
        }
        if to_end {
            self.changes.push(Change::ToEnd);
        }
        if let Some(at) = to {
            self.changes.push(Change::ToItem(at + 1));
        }
        true
    }

    /// Notes `now` for the `fresh` rows of a change that replaced `gone` with `came`. A sent
    /// Message's row takes a new key once the Lobby has it: that row goes on from its pending
    /// row's instant, so it rises once. Your own Message sent from elsewhere has none and stays.
    fn arrived(
        &mut self,
        gone: &[Rc<FeedRow>],
        came: &[Rc<FeedRow>],
        fresh: &[&MessageRow],
        now: Instant,
    ) {
        let kept: FxHashSet<&SharedString> = came
            .iter()
            .filter_map(|r| r.as_message().map(|m| &m.key))
            .collect();
        let mut sending = gone
            .iter()
            .filter_map(|r| r.as_message())
            .filter(|m| m.pending.is_some() && !kept.contains(&m.key))
            .filter_map(|m| self.arrivals.remove(&m.key))
            .collect::<Vec<Instant>>()
            .into_iter();
        for m in fresh {
            let at = if m.mine && m.pending.is_none() {
                sending.next()
            } else {
                Some(now)
            };
            if let Some(at) = at {
                self.arrivals.insert(m.key.clone(), at);
            }
        }
    }

    /// Sizes the blank row: grown back to the window's height after a change while the feed follows
    /// the tail, then trimmed by whatever of it scrolled out above, so a short chat fills the view
    /// exactly.
    fn settle(&mut self, window: &Window, cx: &mut App) {
        let window_h = f32::from(window.viewport_size().height);
        if window_h != self.window_h {
            self.window_h = window_h;
            self.refill = true;
        }
        // A new UI scale changes every row's height.
        let rem = f32::from(window.rem_size());
        let rescaled = self.rem != 0. && rem != self.rem;
        self.rem = rem;
        self.refill |= rescaled;
        let changes = std::mem::take(&mut self.changes);
        let spacer = self.spacer.clone();
        let refill = self.refill;
        let refilled = self.scroller.update(cx, |s, cx| {
            if rescaled {
                s.remeasure(cx);
            }
            for change in changes {
                match change {
                    Change::Reset(count) => s.reset(count, cx),
                    Change::Splice(range, count) => {
                        s.splice(range, count, cx);
                    }
                    Change::ToEnd => s.scroll_to_end(cx),
                    Change::ToItem(ix) => {
                        s.scroll_to_item(ix, cx);
                    }
                }
            }
            let following = s.is_following_tail();
            let top = s.logical_scroll_top();
            let now = spacer.get();
            let next = if refill && following {
                window_h
            } else if top.item_ix >= 1 && top.item_ix < s.item_count() {
                0.
            } else if following && top.item_ix == 0 {
                (now - f32::from(top.offset_in_item)).max(0.)
            } else {
                now
            };
            if next != now {
                spacer.set(next);
                s.remeasure_items(0..1, cx);
            }
            refill && following
        });
        if refilled {
            self.refill = false;
        }
    }

    /// The floating "Jump to latest" pill, rendered by `LobbyView` above the animated emote layer
    /// so scrolled emotes never paint over it.
    pub fn jump_pill(
        unseen: usize,
        on_jump: FeedAction,
        column: ContentColumn,
        cx: &App,
    ) -> AnyElement {
        let pill = ui::Button::new("feed-jump")
            .debug_selector(|| "feed-jump".into())
            .size(ui::Size::Bar)
            .variant(ui::Variant::Other)
            .icon(IconName::ArrowDown)
            .label(if unseen > 0 {
                copy::new_messages(unseen)
            } else {
                copy::JUMP_TO_LATEST.into()
            })
            .on_click(move |_, window, cx| on_jump(window, cx));
        div()
            .absolute()
            .bottom_0()
            .left_0()
            .right_0()
            .h(u(column.foot_room() + PILL_BAND))
            .pb(u(column.foot_room() + 4.))
            .flex()
            .items_end()
            .justify_center()
            // The pill takes its own clicks so an attachment under it does not open too.
            .child(
                div()
                    .occlude()
                    .rounded(u(crate::scale::CONTROL_RADIUS))
                    .bg(cx.theme().background)
                    .shadow_sm()
                    .child(pill),
            )
            .into_any_element()
    }

    /// The rows. The typing line and jump pill float over them from the view around the feed, so
    /// their updates do not render the rows again and animated emotes stay behind them.
    #[allow(clippy::too_many_arguments)]
    pub fn render<V: 'static>(
        &mut self,
        older: Older,
        on_load_older: FeedAction,
        on_link: fn(&str, &mut App),
        cards: Cards,
        column: ContentColumn,
        window: &mut Window,
        cx: &mut Context<V>,
    ) -> AnyElement {
        self.settle(window, cx);
        self.emote_layer.begin_render(cx);
        let emote_layer = self.emote_layer.clone();
        self.cards_max_w.set(cards.max_w);
        let rows = self.rows.clone();
        let spacer = self.spacer.clone();
        let load = on_load_older;
        let now = cx.background_executor().now();
        let rising: FxHashMap<SharedString, f32> = self
            .arrivals
            .iter()
            .filter_map(|(key, at)| {
                motion::arrived(now.saturating_duration_since(*at)).map(|came| (key.clone(), came))
            })
            .collect();
        self.arrivals.retain(|key, _| rising.contains_key(key));
        let highlight = self.highlighted.and_then(|(id, at)| {
            if cx.reduce_motion() {
                return None;
            }
            let elapsed = now.saturating_duration_since(at);
            if elapsed >= JUMP_HIGHLIGHT {
                return None;
            }
            let t = elapsed.as_secs_f32() / JUMP_HIGHLIGHT.as_secs_f32();
            Some((id, 1. - motion::ease_out(t)))
        });
        if highlight.is_none() {
            self.highlighted = None;
        }
        if !rising.is_empty() || highlight.is_some() {
            window.request_animation_frame();
        }
        // The room above and below is in the first and last rows, not the list's padding: the
        // wheel stops where the rows end, so it never reached the list's bottom padding.
        let scroller = MessageScroller::new("feed-scroller", self.scroller.clone(), {
            move |ix, _window, cx| match ix.checked_sub(1) {
                Some(ix) => {
                    let row =
                        render_row_shared(&rows, ix, older, &load, on_link, &cards, column, cx);
                    let row = match rows[ix].as_message().and_then(|m| rising.get(&m.key)) {
                        Some(&came) => motion::arriving(div().child(row), came).into_any_element(),
                        None => row,
                    };
                    let row_scope = rows[ix].as_message().map(|m| {
                        emote_layer.track_row((
                            &m.key,
                            &m.markdown,
                            m.reactions.len(),
                            m.reply_to.as_ref().map(|r| r.snippet.len()),
                        ))
                    });
                    let row = div()
                        .pl(u(column.visible_inset() - ROW_INSET))
                        .pr(u(scrollbar_lane(column)))
                        .when_some(
                            highlight.filter(|(hid, _)| {
                                rows[ix].as_message().is_some_and(|m| m.id == Some(*hid))
                            }),
                            |d, (_, strength)| {
                                d.rounded(u(BUBBLE_RADIUS))
                                    .bg(cx.theme().primary.opacity(0.14 * strength))
                            },
                        )
                        .when_some(row_scope.as_ref(), |d, scope| d.child(scope.enter()))
                        .child(row)
                        .when_some(row_scope.as_ref(), |d, scope| d.child(scope.leave()));
                    if ix + 1 == rows.len() {
                        row.pb(u(column.foot_room())).into_any_element()
                    } else {
                        row.into_any_element()
                    }
                }
                None => div()
                    .pt(u(6.))
                    .child(div().h(px(spacer.get()))) // px: window pixels
                    .into_any_element(),
            }
        })
        .with_row_style(StyleRefinement::default().px_0().pb_0())
        .with_list_style(StyleRefinement::default().py_0())
        .jump_button(false);
        let scroller = div()
            .id("feed-scroll")
            .absolute()
            .top_0()
            .bottom_0()
            .left_0()
            // The thumb's own inset and rounded ends clear the page's top corner.
            .right(u(PAGE_SCROLLBAR_INSET))
            .child(scroller)
            .test_support();
        div()
            .id("feed-list")
            .relative()
            .size_full()
            .child(scroller)
            .child(self.emote_layer.end_collect())
            .test_support()
            .into_any_element()
    }
}

pub fn feed_row(
    rows: &[FeedRow],
    ix: usize,
    older: Older,
    on_load_older: &FeedAction,
    on_link: fn(&str, &mut App),
    cards: &Cards,
    cx: &mut App,
) -> AnyElement {
    render_row(
        rows,
        ix,
        older,
        on_load_older,
        on_link,
        cards,
        ContentColumn::default(),
        cx,
    )
}

#[allow(clippy::too_many_arguments)]
fn render_row_shared(
    rows: &[Rc<FeedRow>],
    ix: usize,
    older: Older,
    on_load_older: &FeedAction,
    on_link: fn(&str, &mut App),
    cards: &Cards,
    column: ContentColumn,
    cx: &mut App,
) -> AnyElement {
    render_row_inner(
        &rows[ix],
        ix.checked_sub(1).map(|i| rows[i].as_ref()),
        rows.get(ix + 1).map(Rc::as_ref),
        older,
        on_load_older,
        on_link,
        cards,
        column,
        cx,
    )
}

#[allow(clippy::too_many_arguments)]
fn render_row(
    rows: &[FeedRow],
    ix: usize,
    older: Older,
    on_load_older: &FeedAction,
    on_link: fn(&str, &mut App),
    cards: &Cards,
    column: ContentColumn,
    cx: &mut App,
) -> AnyElement {
    render_row_inner(
        &rows[ix],
        ix.checked_sub(1).map(|i| &rows[i]),
        rows.get(ix + 1),
        older,
        on_load_older,
        on_link,
        cards,
        column,
        cx,
    )
}

#[allow(clippy::too_many_arguments)]
fn render_row_inner(
    row: &FeedRow,
    prev: Option<&FeedRow>,
    next: Option<&FeedRow>,
    older: Older,
    on_load_older: &FeedAction,
    on_link: fn(&str, &mut App),
    cards: &Cards,
    column: ContentColumn,
    cx: &mut App,
) -> AnyElement {
    match row {
        FeedRow::History => history_row(older, on_load_older.clone(), cx),
        FeedRow::Day { key, label } => day_divider(key, label, cx),
        FeedRow::New => new_divider(cx),
        FeedRow::Message(m) => {
            let after_divider = matches!(
                prev,
                Some(FeedRow::Day { .. } | FeedRow::History | FeedRow::New)
            );
            let last = next.and_then(FeedRow::as_message).is_none_or(|m| m.first);
            message_row(m, last, after_divider, column, on_link, cards, cx)
        }
    }
}

/// Passed to every view rather than installed as the default, which the kit's theme rewrites on
/// each change.
fn chat_text_style(cx: &App, bubble_pad_x: f32) -> TextViewStyle {
    const INLINE_CODE_PAD: f32 = 4.;
    let theme = cx.theme();
    let radius = u(ui::filled_radius(BUBBLE_RADIUS, BORDER + bubble_pad_x));
    let mut code = StyleRefinement::default()
        .rounded(radius)
        .px(u(10.))
        .py(u(6.))
        .max_h(u(300.));
    code.overflow.y = Some(gpui_kit::Overflow::Scroll);
    let body = device_in(BODY_TEXT_SIZE, cx);
    TextViewStyle::default()
        .with_foreground(theme.foreground)
        .with_muted_foreground(theme.muted_foreground)
        .with_link(theme.link)
        .with_selection(theme.selection)
        .with_code_background(theme.muted)
        .with_border(theme.border)
        .with_paragraph_gap(rems(0.25))
        .with_heading(move |level| {
            let scale = match level {
                1 => 1.4,
                2 => 1.25,
                3 => 1.12,
                _ => 1.,
            };
            StyleRefinement::default().text_size(body * scale)
        })
        .with_code_block(code)
        .with_inline_code(HighlightStyle {
            background_color: Some(theme.accent),
            ..Default::default()
        })
        .with_inline_code_style(StyleRefinement::default().px(u(INLINE_CODE_PAD)).rounded(u(
            ui::nested_radius(crate::scale::CONTROL_RADIUS, INLINE_CODE_PAD),
        )))
        .with_table(StyleRefinement::default().rounded(radius))
        .with_table_head(
            StyleRefinement::default()
                .bg(theme.table_head)
                .text_color(theme.table_head_foreground),
        )
        .with_table_row_hover(theme.table_hover)
        .with_dark(cx.theme().is_dark())
}

fn history_row(older: Older, on_load: FeedAction, cx: &App) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let inner = match older {
        Older::Available | Older::Unknown => ui::Button::new("load-older")
            .size(ui::Size::Bar)
            .icon(IconName::ArrowUp)
            .label(copy::LOAD_OLDER)
            .on_click(move |_, window, cx| on_load(window, cx))
            .into_any_element(),
        Older::Loading => div()
            .id("loading-older")
            .flex()
            .items_center()
            .gap_2()
            .text_xs()
            .text_color(muted)
            .child(Spinner::new().size(u(ICON_SM)).color(muted))
            .child("Loading…")
            .into_any_element(),
        Older::Beginning => div()
            .id("history-beginning")
            .flex()
            .items_center()
            .gap_1p5()
            .text_xs()
            .text_color(muted)
            .child(Icon::new(IconName::Flag).size(u(ICON_XS)).text_color(muted))
            .child(copy::BEGINNING_OF_HISTORY)
            .into_any_element(),
    };
    div()
        .id("feed-history")
        .h(u(HISTORY_ROW))
        .w_full()
        .flex()
        .items_center()
        .justify_center()
        .child(feed_chip().child(inner))
        .test_support()
        .into_any_element()
}

pub(crate) fn feed_chip() -> gpui_kit::Div {
    div().px(u(8.)).py(u(4.))
}

fn divider(
    id: SharedString,
    label: SharedString,
    line: Hsla,
    text: Hsla,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    div()
        .id(id)
        .w_full()
        .px(u(ROW_INSET))
        .pt_3()
        .pb_1()
        .flex()
        .items_center()
        .gap_3()
        .text_color(text)
        .child(div().flex_1().h(px(1.)).bg(line)) // px: hairline
        .child(
            feed_chip()
                .flex_shrink_0()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .child(label),
        )
        .child(div().flex_1().h(px(1.)).bg(line)) // px: hairline
}

fn day_divider(key: &SharedString, label: &SharedString, cx: &App) -> AnyElement {
    divider(
        key.clone(),
        label.clone(),
        cx.theme().border,
        cx.theme().muted_foreground,
    )
    .test_support()
    .into_any_element()
}

/// "New" is red, apart from the lavender of Voice. It quietens once the reader has seen it (colour
/// only: the row keeps its place).
fn new_divider(cx: &App) -> AnyElement {
    let labels = ui::contrast::colours(cx).new_labels;
    let line = cx.theme().border;
    div()
        .id("feed-new")
        .w_full()
        .child(
            divider(
                "feed-new-line".into(),
                copy::NEW_DIVIDER.into(),
                line,
                labels[0],
            )
            .with_animation(
                "feed-new-quiets",
                Animation::new(NEW_DIVIDER_QUIETS),
                move |d, delta| {
                    let amount = ((delta - 0.75) / 0.25).clamp(0., 1.);
                    let ink = labels[ui::contrast::sample(amount)];
                    d.text_color(ink)
                },
            ),
        )
        .test_support()
        .into_any_element()
}

const NEW_DIVIDER_QUIETS: Duration = Duration::from_secs(4);

fn message_row(
    m: &MessageRow,
    last: bool,
    after_divider: bool,
    column: ContentColumn,
    on_link: fn(&str, &mut App),
    cards: &Cards,
    cx: &mut App,
) -> AnyElement {
    let (pad_x, pad_y) = (BUBBLE_PAD_X, BUBBLE_PAD_Y);
    let (muted, fg, accent_color, secondary_color, border_color, popover_color) = {
        let theme = cx.theme();
        (
            theme.muted_foreground,
            theme.foreground,
            theme.accent,
            theme.secondary,
            theme.border,
            theme.popover,
        )
    };
    let surface = if m.mine {
        Surface::OwnMessage
    } else {
        Surface::Message
    };
    let author_banner = (m.first && !m.mine)
        .then(|| (cards.avatars)(m.avatar.as_ref(), cx))
        .flatten();
    let author_row = (m.first && !m.mine).then(|| {
        let pill_radius = crate::scale::CONTROL_RADIUS;
        let has_banner = author_banner.is_some();
        div()
            .id(SharedString::from(format!("message-author-{}", m.key)))
            .debug_selector({
                let key = m.key.clone();
                move || format!("message-author-{key}")
            })
            .relative()
            .h(u(AUTHOR_PILL_H))
            .max_w(u(column.bubble_max_w()))
            .px(u(AUTHOR_PILL_PAD_X))
            .flex()
            .items_center()
            .when(has_banner, |d| {
                d.min_w(u(AUTHOR_PILL_MIN_W))
                    .rounded(u(pill_radius))
                    .overflow_hidden()
                    .bg(Surface::Message.ink(cx))
            })
            .when_some(author_banner, |d, banner| {
                d.child(banner_backdrop(
                    banner,
                    Surface::Page.ink(cx),
                    pill_radius,
                    m.deactivated,
                ))
            })
            .child({
                let fg_label = div()
                    .relative()
                    .min_w_0()
                    .truncate()
                    .text_color(if m.deactivated { muted } else { fg })
                    .child(m.author.clone());
                let label = if has_banner && !m.deactivated {
                    banner_shadowed(m.author.clone(), fg_label, 1.)
                } else {
                    fg_label
                };
                div()
                    .relative()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(label)
            })
            .when(has_banner, |d| {
                d.child(banner_rim(
                    pill_radius,
                    gpui_kit::white().opacity(BANNER_RIM_ALPHA),
                ))
            })
    });
    let has_text = !m.markdown.trim().is_empty();
    let inline_files = !m.attachments.is_empty();
    let meta_ends_text = m.inline_meta && !inline_files;
    let text = has_text.then(|| {
        let markdown = if inline_files && m.inline_meta {
            m.markdown
                .trim_end_matches(super::meta_room::MARKER)
                .to_owned()
                .into()
        } else {
            m.markdown.clone()
        };
        TextView::markdown(SharedString::from(format!("{}-text", m.key)), markdown)
            .selectable(true)
            .selection_format(SelectionFormat::Plain)
            .plugin(MentionChip::new(m.mine, cards.on_mention.clone()))
            .plugin(EmoteChip::new(
                m.key.clone(),
                m.emote_only,
                cards.emotes.clone(),
            ))
            .plugin(highlight::SearchHighlight::new(m.mine))
            .when(meta_ends_text, |text| text.plugin(MetaRoom::of(m)))
            .style(chat_text_style(cx, pad_x))
            .text_size(u(BODY_TEXT_SIZE))
            .line_height(u(BODY_LINE_HEIGHT))
            .font_weight(FontWeight::NORMAL)
            // The content never holds an image; should one get through, it is not fetched.
            .image_source(|_| ImageSource::Custom(Arc::new(|_, _| None)))
            // The kit reports a link on the right button's release too, after the row's menu has
            // opened; only the left and middle buttons follow it.
            .on_link_click(move |url, click, _, cx| {
                if !click.is_right_click() {
                    on_link(url, cx)
                }
            })
    });
    let has_bubble = has_text || inline_files || m.reply_to.is_some();
    let reply_quote = m.reply_to.as_ref().map(|reply| {
        let target_id = reply.id;
        let on_change = cards.on_change.clone();
        let accent = if m.mine {
            ui::chrome_secondary()
        } else {
            accent_color
        };
        let quote_bg = if m.mine {
            gpui_kit::white().opacity(0.10)
        } else {
            fg.opacity(0.05)
        };
        let quote_fg = if m.mine {
            ui::chrome_secondary()
        } else {
            muted
        };
        let body = if reply.deleted {
            div()
                .text_xs()
                .italic()
                .text_color(quote_fg)
                .truncate()
                .child("Original message was deleted")
                .into_any_element()
        } else {
            let snippet = render_emote_snippet(
                &reply.snippet,
                cards.emotes.as_ref(),
                REPLY_EMOTE_HEIGHT,
                quote_fg,
                cx,
            );
            div()
                .flex()
                .items_center()
                .gap(u(6.))
                .min_w_0()
                .child(
                    div()
                        .flex_shrink_0()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(fg)
                        .child(reply.author.clone()),
                )
                .child(snippet)
                .into_any_element()
        };
        div()
            .id(SharedString::from(format!("reply-quote-{}", m.key)))
            .mb(u(4.))
            .px(u(8.))
            .py(u(3.))
            .rounded(u(ui::nested_radius(BUBBLE_RADIUS, pad_x)))
            .border_l_2()
            .border_color(accent)
            .bg(quote_bg)
            .min_w_0()
            .max_w_full()
            .when(!reply.deleted, |d| {
                d.cursor_pointer().on_click(move |_, window, cx| {
                    on_change(target_id, MessageChange::JumpTo(target_id), window, cx);
                })
            })
            .child(body)
    });
    let time_color = if m.mine {
        ui::chrome_secondary()
    } else {
        muted
    };
    let body = div()
        .relative()
        .flex()
        .flex_wrap()
        .items_end()
        .min_w_0()
        .when(!meta_ends_text, |d| d.flex_col())
        .children(text.map(|text| {
            div()
                .min_w_0()
                .max_w_full()
                .flex_shrink_0()
                .when(inline_files, |d| d.w_full())
                .child(text)
        }))
        .when(!inline_files, |d| {
            d.child(message_meta(m, time_color).map(|meta| {
                if meta_ends_text {
                    meta.absolute().bottom_0().right_0()
                } else {
                    meta.ml(u(8.)).flex_grow(1.).justify_end()
                }
            }))
        });
    let mut corners = Corners::all(BUBBLE_RADIUS);
    let (top, bottom) = if m.mine {
        (&mut corners.top_right, &mut corners.bottom_right)
    } else {
        (&mut corners.top_left, &mut corners.bottom_left)
    };
    if !m.first {
        *top = JOINED_RADIUS;
    }
    if !last {
        *bottom = JOINED_RADIUS;
    }
    let content = surface
        .div(corners, cx)
        .id(SharedString::from(format!("message-text-{}", m.key)))
        .debug_selector({
            let key = m.key.clone();
            move || format!("message-text-{key}")
        })
        .flex()
        .flex_col()
        .flex_none()
        .min_w_0()
        .max_w(u(column.bubble_max_w()))
        .border_color(gpui_kit::white().opacity(if m.mine { 0.12 } else { 0.08 }))
        .px(u(pad_x))
        .py(u(pad_y))
        .text_size(u(BODY_TEXT_SIZE))
        .line_height(u(BODY_LINE_HEIGHT))
        .text_color(fg)
        .when(m.pending.is_some(), |d| d.text_color(muted))
        .when(!has_text && !inline_files, |d| {
            d.flex_row().items_end().gap(u(8.))
        })
        .children(reply_quote)
        .child(body)
        .when(inline_files, |d| {
            let radius = ui::nested_radius(BUBBLE_RADIUS, BORDER + BUBBLE_MEDIA_PAD_X);
            d.w(u(column.bubble_max_w()))
                .child(
                    attachment_cards_with_radius(
                        &m.key,
                        &m.attachments,
                        cards,
                        m.pending.is_some(),
                        radius,
                        cx,
                    )
                    .w_auto()
                    .mx(u(BUBBLE_MEDIA_PAD_X - pad_x)),
                )
                .child(message_meta(m, time_color))
        })
        .test_support();
    let reactions_row = (!m.reactions.is_empty()).then(|| {
        let msg_id = m.id;
        div()
            .id(SharedString::from(format!("reactions-{}", m.key)))
            .flex()
            .flex_wrap()
            .gap(u(4.))
            .when(m.mine, |d| d.justify_end())
            .children(m.reactions.iter().enumerate().map(|(ix, r)| {
                let emoji = r.emoji.clone();
                let reacted = r.reacted;
                let names = r.names.clone();
                let on_change = cards.on_change.clone();
                let pill_bg = if reacted {
                    accent_color.opacity(0.18)
                } else {
                    secondary_color.opacity(0.55)
                };
                let pill_border = if reacted {
                    accent_color.opacity(0.65)
                } else {
                    border_color
                };
                let mark: AnyElement = match &r.emote {
                    Some((id, w, h)) => {
                        let (ew, eh) = emote_box(*w, *h, 18.);
                        let ew = ew.min(36.);
                        let slot = cards.emotes.as_ref().map(|load| load(id, cx));
                        match slot {
                            Some(EmoteSlot::Ready(texture)) => div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .w(u(ew))
                                .h(u(eh))
                                .child(synced_emote_img(texture))
                                .into_any_element(),
                            Some(EmoteSlot::Loading) => div()
                                .w(u(ew))
                                .h(u(eh))
                                .rounded(u(crate::scale::CONTROL_RADIUS))
                                .bg(secondary_color.opacity(0.6))
                                .into_any_element(),
                            Some(EmoteSlot::Failed) | None => div().child("7TV").into_any_element(),
                        }
                    }
                    None => div().child(r.emoji.clone()).into_any_element(),
                };
                div()
                    .id(SharedString::from(format!("reaction-{}-{ix}", m.key)))
                    .h(u(24.))
                    .px(u(8.))
                    .rounded_full()
                    .border_1()
                    .border_color(pill_border)
                    .bg(pill_bg)
                    .flex()
                    .items_center()
                    .gap(u(4.))
                    .text_xs()
                    .text_color(fg)
                    .cursor_pointer()
                    .hover(move |s| s.bg(accent_color.opacity(0.24)))
                    .tooltip(move |_, cx| ui::tooltip(names.clone(), cx))
                    .when_some(msg_id, |d, id| {
                        let emoji_str = emoji.to_string();
                        d.on_click(move |_, window, cx| {
                            on_change(
                                id,
                                MessageChange::React {
                                    emoji: emoji_str.clone(),
                                    active: !reacted,
                                },
                                window,
                                cx,
                            );
                        })
                    })
                    .child(mark)
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if reacted { fg } else { muted })
                            .child(r.count.to_string()),
                    )
            }))
    });
    let hover_actions = m.id.map(|id| {
        let key_str = m.key.clone();
        let reacted_set: FxHashSet<&str> = m
            .reactions
            .iter()
            .filter(|r| r.reacted)
            .map(|r| r.emoji.as_ref())
            .collect();
        let mut bar = div()
            .id(SharedString::from(format!("msg-actions-{key_str}")))
            .flex()
            .items_center()
            .gap(u(2.))
            .px(u(4.))
            .py(u(2.))
            .rounded(u(crate::scale::CONTROL_RADIUS))
            .shadow(ui::popover_shadow(cx))
            .bg(popover_color)
            .opacity(0.)
            .group_hover(SharedString::from(format!("msg-row-{key_str}")), |s| {
                s.opacity(1.)
            });
        for (ix, &emoji) in HOVER_REACTIONS.iter().enumerate() {
            let active = !reacted_set.contains(emoji);
            let on_change = cards.on_change.clone();
            bar = bar.child(
                div()
                    .id(SharedString::from(format!("quick-react-{key_str}-{ix}")))
                    .size(u(22.))
                    .rounded(u(ui::nested_radius(crate::scale::CONTROL_RADIUS, 3.)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .cursor_pointer()
                    .hover(move |s| s.bg(secondary_color))
                    .on_click(move |_, window, cx| {
                        on_change(
                            id,
                            MessageChange::React {
                                emoji: emoji.to_owned(),
                                active,
                            },
                            window,
                            cx,
                        );
                    })
                    .child(emoji),
            );
        }
        let on_pick_react = cards.on_change.clone();
        bar = bar.child(
            div()
                .id(SharedString::from(format!("quick-react-more-{key_str}")))
                .size(u(22.))
                .rounded(u(ui::nested_radius(crate::scale::CONTROL_RADIUS, 3.)))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_color(muted)
                .hover(move |s| s.bg(secondary_color).text_color(fg))
                .tooltip(|_, cx| ui::tooltip("More reactions & 7TV emotes", cx))
                .on_mouse_down(gpui_kit::MouseButton::Left, move |ev, window, cx| {
                    cx.stop_propagation();
                    on_pick_react(
                        id,
                        MessageChange::OpenReactionPicker(ev.position),
                        window,
                        cx,
                    );
                })
                .child(Icon::new(IconName::FaceGrinning).size(u(ICON_XS))),
        );
        let on_reply = cards.on_change.clone();
        bar.child(
            div()
                .id(SharedString::from(format!("quick-reply-{key_str}")))
                .size(u(22.))
                .rounded(u(ui::nested_radius(crate::scale::CONTROL_RADIUS, 3.)))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_color(muted)
                .hover(move |s| s.bg(secondary_color).text_color(fg))
                .tooltip(|_, cx| ui::tooltip("Reply", cx))
                .on_click(move |_, window, cx| {
                    on_reply(id, MessageChange::Reply, window, cx);
                })
                .child(Icon::new(IconName::Reply).size(u(ICON_XS))),
        )
    });
    let bubble_and_actions = div()
        .flex()
        .items_center()
        .gap(u(6.))
        .min_w_0()
        .max_w_full()
        .when(m.mine, |d| d.flex_row_reverse())
        .when(has_bubble, |d| d.child(content))
        .when(!has_bubble, |d| {
            d.child(feed_chip().child(message_meta(m, muted)))
        })
        .children(hover_actions);
    let message = div()
        .id(SharedString::from(format!("message-{}", m.key)))
        .role(Role::ListItem)
        .relative()
        .flex()
        .items_end()
        .w_full()
        .min_w_0()
        .child(
            v_flex()
                .map(|d| {
                    if m.mine {
                        d.items_end()
                    } else {
                        d.items_start()
                    }
                })
                .flex_1()
                .min_w_0()
                .gap(u(4.))
                .children(author_row)
                .child(bubble_and_actions)
                .children(reactions_row),
        )
        .test_support();
    let top = match (m.first, after_divider) {
        (true, false) => GROUP_GAP,
        (true, true) => GROUP_GAP_AFTER_DIVIDER,
        (false, _) => LATER_ROW_GAP,
    };
    let reacted_emojis: Vec<String> = m
        .reactions
        .iter()
        .filter(|r| r.reacted)
        .map(|r| r.emoji.to_string())
        .collect();
    div()
        .id(SharedString::from(format!("row-{}", m.key)))
        .group(SharedString::from(format!("msg-row-{}", m.key)))
        .w_full()
        .pt(u(top))
        .child(div().relative().w_full().px(u(ROW_INSET)).child(message))
        .test_support()
        .context_menu(message_menu(
            m.text.clone(),
            m.id,
            m.mine,
            reacted_emojis,
            cards.on_change.clone(),
        ))
        .into_any_element()
}

fn message_meta(m: &MessageRow, muted: Hsla) -> gpui_kit::Div {
    MetaRoom::of(m).shape(
        muted,
        m.pending.map(|p| pending_mark(&m.key, p, muted)),
        true,
    )
}

/// Copy takes what is selected, which the menu reads as it opens: a click on the menu clears it.
/// The kit tells a link only when the right button is released, after the menu is built, so
/// there is no link item. Edit and Delete are for `mine`, one of this Member's sent Messages.
fn message_menu(
    text: SharedString,
    msg_id: Option<MessageId>,
    mine: bool,
    reacted: Vec<String>,
    on_change: ChangeMessage,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    move |menu, window, cx| {
        let selected = TextSelection::selected_text(window, cx);
        let mut menu = menu_frame(menu, window);
        if !selected.is_empty() {
            menu = menu.item(
                menu_item("menu-copy", copy::COPY)
                    .on_click(move |_, _, cx| clipboard::copy_text(selected.clone(), cx)),
            );
        }
        if !text.is_empty() {
            let text = text.clone();
            menu = menu.item(
                menu_item("menu-copy-message", copy::COPY_MESSAGE)
                    .on_click(move |_, _, cx| clipboard::copy_text(text.to_string(), cx)),
            );
        }
        if let Some(id) = msg_id {
            let on_reply = on_change.clone();
            menu = menu.item(
                menu_item("menu-reply", "Reply")
                    .on_click(move |_, window, cx| on_reply(id, MessageChange::Reply, window, cx)),
            );
            let reacted = reacted.clone();
            let on_react = on_change.clone();
            menu = menu.submenu("React", window, cx, move |mut sub, window, _| {
                sub = menu_frame(sub, window);
                for &(item_id, emoji, checked_label) in QUICK_REACTIONS {
                    let active = !reacted.iter().any(|e| e == emoji);
                    let on_react = on_react.clone();
                    let label = if active { emoji } else { checked_label };
                    sub = sub.item(menu_item(item_id, label).on_click(move |_, window, cx| {
                        on_react(
                            id,
                            MessageChange::React {
                                emoji: emoji.to_owned(),
                                active,
                            },
                            window,
                            cx,
                        );
                    }));
                }
                let on_more = on_react.clone();
                sub.item(menu_item("menu-react-more", "7TV & more…").on_click(
                    move |ev, window, cx| {
                        on_more(
                            id,
                            MessageChange::OpenReactionPicker(ev.position()),
                            window,
                            cx,
                        );
                    },
                ))
            });
            if mine {
                for (item, label, change) in [
                    ("menu-edit", copy::EDIT_MESSAGE, MessageChange::Edit),
                    ("menu-delete", copy::DELETE_MESSAGE, MessageChange::Delete),
                ] {
                    let on_change = on_change.clone();
                    menu =
                        menu.item(menu_item(item, label).on_click(move |_, window, cx| {
                            on_change(id, change.clone(), window, cx)
                        }));
                }
            }
        }
        menu
    }
}

fn pending_mark(key: &SharedString, p: Pending, muted: Hsla) -> AnyElement {
    match p {
        Pending::Waiting => div()
            .id(SharedString::from(format!("{key}-waiting")))
            .flex()
            .child(
                Icon::new(IconName::Clock)
                    .size(u(ICON_XS))
                    .text_color(muted),
            )
            .tooltip(|_, cx| ui::tooltip(copy::WAITING_TO_SEND, cx))
            .test_support()
            .into_any_element(),
        Pending::Sending => {
            let fade = Duration::from_millis(250);
            let total = SENDING_MARK_AFTER + fade;
            let from = SENDING_MARK_AFTER.as_secs_f32() / total.as_secs_f32();
            div()
                .id(SharedString::from(format!("{key}-sending")))
                .flex()
                .child(
                    div()
                        .flex()
                        .child(
                            Spinner::new()
                                .icon(IconName::LoaderCircle)
                                .size(u(ICON_XS))
                                .color(muted),
                        )
                        .with_animation(
                            SharedString::from(format!("{key}-sending-in")),
                            Animation::new(total),
                            move |d, delta| d.opacity(((delta - from) / (1. - from)).clamp(0., 1.)),
                        ),
                )
                .tooltip(|_, cx| ui::tooltip(copy::SENDING, cx))
                .test_support()
                .into_any_element()
        }
    }
}

/// Who is typing, floating over the feed's foot. It fades in and out on [`motion::QUICK`] and keeps
/// its words while it fades out. Draw it on every frame of its view, typing or not.
#[derive(IntoElement)]
pub struct TypingLine {
    line: Option<SharedString>,
    column: ContentColumn,
}

impl TypingLine {
    pub fn new(line: Option<SharedString>, column: ContentColumn) -> Self {
        Self { line, column }
    }
}

impl RenderOnce for TypingLine {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let last = window.use_keyed_state("typing-line-last", cx, |_, _| None::<SharedString>);
        if self.line.is_some() && *last.read(cx) != self.line {
            last.update(cx, |last, _| last.clone_from(&self.line));
        }
        let target = if self.line.is_some() { 1. } else { 0. };
        let shown = spring(("typing-line", "shown"), target, motion::QUICK, window, cx);
        let Some(line) = last.read(cx).clone().filter(|_| shown > 0.) else {
            return gpui_kit::Empty.into_any_element();
        };
        let muted = cx.theme().muted_foreground;
        let dot = |i: usize| {
            let pulse = pulsating_between(0.25, 1.);
            // The offset goes on the time, before the pulse: added after, it wrapped from full to
            // dim in one frame.
            let offset = (2 - i) as f32 / 3.;
            div().size(u(4.)).rounded_full().bg(muted).with_animation(
                ("typing-dot", i),
                Animation::new(Duration::from_millis(1200))
                    .repeat()
                    .with_max_fps(PULSE_FPS),
                move |d, t| d.opacity(pulse((t + offset) % 1.)),
            )
        };
        div()
            .id("typing-line")
            .absolute()
            .bottom_0()
            .left_0()
            .right_0()
            .h(u(self.column.foot_room()))
            .px(u(self.column.visible_inset()))
            .flex()
            .items_center()
            .text_xs()
            .text_color(muted)
            .when(shown < 1., |d| d.opacity(shown))
            .child(
                feed_chip()
                    .flex()
                    .items_center()
                    .min_w_0()
                    .gap(u(AVATAR_GAP))
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(u(3.))
                            .children((0..3).map(dot)),
                    )
                    .child(div().min_w_0().truncate().child(line)),
            )
            .test_support()
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use chrono::{Local, TimeZone as _};
    use gpui_kit::{
        Render, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point, size,
    };
    use lobby_client::PendingMessage;
    use lobby_protocol::{AuthorRef, Message, UnixMs, UserId};

    use super::*;
    use crate::components::{Cards, Slot};

    struct Chat {
        feed: Feed,
        state: Arc<LobbyState>,
    }

    impl Render for Chat {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.feed.sync(&self.state, day(), cx);
            let on: FeedAction = Rc::new(|_, _| {});
            let cards = Cards {
                images: Rc::new(|_, _| Slot::Loading),
                avatars: Rc::new(|_, _| None),
                emotes: None,
                max_w: 400.,
                on_open: Rc::new(|_, _, _, _| {}),
                on_change: Rc::new(|_, _, _, _| {}),
                on_mention: None,
            };
            let older = self.state.older;
            let column = ContentColumn::in_page(480.);
            let on_load = on.clone();
            let feed = self
                .feed
                .render(older, on_load, |_, _| {}, cards, column, window, cx);
            div().size_full().child(feed)
        }
    }

    fn day() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 11, 10).expect("a date")
    }

    /// Minutes after local noon, so no day divider falls among the Messages wherever this runs.
    fn at(minute: i64) -> UnixMs {
        let noon = day().and_hms_opt(12, 0, 0).expect("noon");
        let noon = Local
            .from_local_datetime(&noon)
            .earliest()
            .expect("noon here");
        UnixMs(noon.timestamp_millis() + minute * 60_000)
    }

    fn user(name: &str) -> UserId {
        let n = if name == "alice" { 1 } else { 2 };
        format!("usr_{n:024}").parse().expect("a user id")
    }

    /// Message `id` from `who`, `id - 101` minutes after noon.
    fn say(state: &mut LobbyState, id: i64, who: &str) {
        let created_at = at(id - 101);
        let id = MessageId::new(id).expect("an id");
        let author = AuthorRef {
            id: user(who),
            username: who.to_owned(),
            avatar: None,
            deactivated: false,
        };
        let message = Message {
            id,
            author,
            content: format!("line {}", id.get()),
            attachments: Vec::new(),
            nonce: format!("n{}", id.get()),
            created_at,
            edited_at: None,
            reply_to: None,
            reactions: Vec::new(),
        };
        state.chat.insert(id, Arc::new(message));
    }

    fn frame(cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
    }

    /// Alice, in the small window, with bob's Messages 101 to 131 a minute apart and what `tail`
    /// adds. A group lasts ten minutes, so 101, 111, 121 and 131 start one. She has scrolled
    /// Message 115 to the top of the view, and 12 pixels on into its row.
    fn reading(
        cx: &mut TestAppContext,
        tail: impl FnOnce(&mut LobbyState),
    ) -> (Entity<Chat>, &mut VisualTestContext) {
        cx.update(gpui_kit::init);
        cx.update(ui::init);
        let mut state = LobbyState {
            phase: Phase::Connected,
            me: Some(user("alice")),
            history: History::Loaded,
            older: Older::Available,
            ..LobbyState::default()
        };
        for id in 101..=131 {
            say(&mut state, id, "bob");
        }
        tail(&mut state);
        let state = Arc::new(state);
        let (chat, cx) = cx.add_window_view(|_, cx| Chat {
            feed: Feed::new(None, cx),
            state,
        });
        cx.simulate_resize(size(px(480.), px(400.)));
        frame(cx);
        chat.update(cx, |c, cx| {
            let ix = c
                .feed
                .rows
                .iter()
                .position(|r| r.as_message().is_some_and(|m| m.key.as_ref() == "m115"));
            let ix = ix.expect("Message 115 has a row") + 1;
            c.feed.scroller.update(cx, |s, cx| s.scroll_to_item(ix, cx));
        });
        frame(cx);
        cx.simulate_event(ScrollEvent {
            position: point(px(240.), px(200.)),
            delta: ScrollDelta::Pixels(point(px(0.), px(-12.))),
            ..Default::default()
        });
        frame(cx);
        let top = chat.update(cx, |c, cx| c.feed.scroller.read(cx).logical_scroll_top());
        assert!(
            top.offset_in_item > px(0.),
            "scrolled into the row: {top:?}"
        );
        (chat, cx)
    }

    /// Bob's Messages 96 to 100 arrive in one snapshot with what `also` adds. Groups now start
    /// at 96, 106, 116 and 126: every row under the page changes, the newest too.
    fn older_page(
        chat: &Entity<Chat>,
        cx: &mut VisualTestContext,
        also: impl FnOnce(&mut LobbyState),
    ) {
        chat.update(cx, |c, cx| {
            let state = Arc::make_mut(&mut c.state);
            for id in 96..=100 {
                say(state, id, "bob");
            }
            also(state);
            cx.notify();
        });
        frame(cx);
        frame(cx);
    }

    fn reading_y(cx: &mut VisualTestContext) -> gpui_kit::Pixels {
        let text = cx.debug_bounds("message-text-m115");
        text.expect("Message 115 is drawn").origin.y
    }

    #[gpui_kit::test]
    fn an_older_page_leaves_the_message_being_read_where_it_was(cx: &mut TestAppContext) {
        let (chat, cx) = reading(cx, |_| {});
        let before = reading_y(cx);
        older_page(&chat, cx, |_| {});
        assert_eq!(reading_y(cx), before, "Message 115 stays put");
    }

    /// Alice's own Messages and her send still on its way end the feed. Bob's new Message comes
    /// in under her last one, in the same snapshot as an older page: news, though the last row
    /// is still her send.
    #[gpui_kit::test]
    fn news_beside_an_older_page_is_news_under_a_pending_send(cx: &mut TestAppContext) {
        let (chat, cx) = reading(cx, |state| {
            for id in 132..=134 {
                say(state, id, "alice");
            }
            state.pending.push(PendingMessage {
                nonce: "n-pending".to_owned(),
                draft: "on its way".to_owned(),
                content: "on its way".to_owned(),
                queued: false,
                throttled: false,
                at: at(33),
                attachments: Vec::new(),
                reply_to: None,
            });
        });
        let before = reading_y(cx);
        older_page(&chat, cx, |state| say(state, 135, "bob"));
        let unseen = chat.update(cx, |c, _| c.feed.unseen());
        assert_eq!(
            unseen, 1,
            "bob's new Message is counted, the older page is not"
        );
        assert_eq!(reading_y(cx), before, "Message 115 stays put");
    }
}
