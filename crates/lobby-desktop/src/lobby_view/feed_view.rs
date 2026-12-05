//! The feed as a view of its own. The Lobby view embeds it cached, so a keystroke in the composer,
//! a pulse in the member list or a frame of a watched share redraws no feed rows. It renders again
//! only when the Session, the pictures or the feed itself (a scroll, a hover) changed, when its
//! bounds did, or at local midnight, when "Today" and "Yesterday" move on.

use std::{rc::Rc, sync::Arc};

use gpui_kit::{Context, Entity, IntoElement, Render, Subscription, Task, WeakEntity, Window};
use lobby_protocol::{Attachment, MessageId};

use super::LobbyView;
use crate::{
    components::{
        Cards, ContentColumn, EmoteImages, Feed, FeedAction, MediaImages, emote_pictures, pictures,
        previews,
    },
    session_entity::SessionEntity,
};

pub struct FeedView {
    pub feed: Feed,
    session: Entity<SessionEntity>,
    images: Entity<MediaImages>,
    emotes: Entity<EmoteImages>,
    lobby: WeakEntity<LobbyView>,
    /// The content column, set by the Lobby view as it lays the main column out. A new width is
    /// a new size for this view too, so it renders again with it.
    pub column: ContentColumn,
    last_older: Option<lobby_client::Older>,
    _subscriptions: [Subscription; 3],
    _midnight: Task<()>,
}

impl FeedView {
    /// `seen_before`: see [`Feed::new`].
    pub fn new(
        session: Entity<SessionEntity>,
        images: Entity<MediaImages>,
        emotes: Entity<EmoteImages>,
        lobby: WeakEntity<LobbyView>,
        seen_before: Option<MessageId>,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = [
            // Synced here as well as in the render, so the Lobby view, which decides between the
            // rows and the empty feed, sees this state's rows. Only notifies when the feed itself
            // changed, so voice pulses and typing leave its cached surface intact.
            cx.observe(&session, |this, _, cx| {
                if this.sync(cx) {
                    cx.notify();
                }
            }),
            cx.observe(&images, |_, _, cx| cx.notify()),
            cx.observe(&emotes, |_, _, cx| cx.notify()),
        ];
        let midnight = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(lobby_client::until_tomorrow())
                    .await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });
        let mut this = Self {
            feed: Feed::new(seen_before, cx),
            session,
            images,
            emotes,
            lobby,
            column: ContentColumn::default(),
            last_older: None,
            _subscriptions: subscriptions,
            _midnight: midnight,
        };
        // A Lobby switched back to starts from the feed it kept. Without rows the Lobby view
        // draws the empty feed in place of this view, so nothing would sync them until the
        // Session's first update, which waits on the network.
        this.sync(cx);
        this
    }

    fn sync(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(state) = self.session.read(cx).shared_state().cloned() else {
            return false;
        };
        let older = effective_older(&state);
        let older_changed = self.last_older != Some(older);
        self.last_older = Some(older);
        let rows_changed = self.feed.sync(&state, lobby_client::today(), cx);
        rows_changed || older_changed
    }

    pub fn jump(&mut self, cx: &mut Context<Self>) {
        self.feed.jump(cx);
        cx.notify();
    }

    pub fn sent(&mut self, cx: &mut Context<Self>) {
        self.feed.sent(cx);
        cx.notify();
    }

    pub fn scroll_to_message(&mut self, id: MessageId, cx: &mut Context<Self>) -> bool {
        let jumped = self.feed.scroll_to_message(id, cx);
        if jumped {
            cx.notify();
        }
        jumped
    }
}

impl Render for FeedView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync(cx);
        let Some(older) = self.session.read(cx).state().map(effective_older) else {
            return gpui_kit::Empty.into_any_element();
        };
        let lobby = self.lobby.clone();
        let on_load: FeedAction = Rc::new(move |window, cx| {
            let _ = lobby.update(cx, |v, cx| {
                v.command(crate::commands::Id::FeedOlder, window, cx)
            });
        });
        let lobby = self.lobby.clone();
        let on_jump: FeedAction = Rc::new(move |window, cx| {
            let _ = lobby.update(cx, |v, cx| {
                v.command(crate::commands::Id::FeedLatest, window, cx)
            });
        });
        let on_link: fn(&str, &mut gpui_kit::App) = crate::links::open_external;
        let lobby = self.lobby.clone();
        let changing = self.lobby.clone();
        let mentioning = self.lobby.clone();
        let cards = Cards {
            images: previews(self.images.clone()),
            avatars: pictures(self.images.clone()),
            emotes: Some(emote_pictures(self.emotes.clone())),
            max_w: self.column.card_max_w(),
            on_open: Rc::new(move |a: &Attachment, action, window, cx| {
                let a = a.clone();
                let _ = lobby.update(cx, |v, cx| v.attachment_action(a, action, window, cx));
            }),
            on_change: Rc::new(move |id, change, window, cx| {
                let _ = changing.update(cx, |v, cx| v.change_message(id, change, window, cx));
            }),
            on_mention: Some(Arc::new(move |name, at, window, cx| {
                let _ = mentioning.update(cx, |v, cx| v.open_mention_card(name, at, window, cx));
            })),
        };
        self.feed.render(
            older,
            on_load,
            on_jump,
            on_link,
            cards,
            self.column,
            window,
            cx,
        )
    }
}

fn effective_older(state: &lobby_client::LobbyState) -> lobby_client::Older {
    if state.search.query.is_empty() {
        state.older
    } else if state.search.loading_more {
        lobby_client::Older::Loading
    } else if state.search.has_more {
        lobby_client::Older::Available
    } else {
        lobby_client::Older::Beginning
    }
}
