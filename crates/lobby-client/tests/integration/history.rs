//! READY's sync at the Session's boundary: what the feed holds after a READY snapshot or delta,
//! whatever the Lobby committed or renamed. The WebSocket is a fake one and REST a `FakeLobby`
//! whose history page is all its Messages.

use std::{sync::Arc, time::Duration};

use lobby_client::{
    ConnEvent, History, Intent, Older, Phase, SessionHandle, Snapshot, Updates,
    testing::{
        FakeBehavior, FakeConn, FakeLobby, Observed, Session, frames, inspect, scripted_handle,
    },
};
use lobby_protocol::{
    ChatEvent, Message, MessageId, MessagePage, Presence, ReadySync, SequencedEvent, ServerMsg,
    UnixMs,
};
use tokio::sync::Notify;

/// Real waits that only a broken Session runs into.
const WAIT: Duration = Duration::from_secs(5);

struct Scripted {
    handle: SessionHandle,
    updates: Updates,
    snapshot: Arc<Snapshot>,
    fake: FakeConn,
    lobby: FakeLobby,
}

impl Scripted {
    async fn start(history: Vec<Message>) -> Scripted {
        Scripted::with(FakeBehavior {
            history,
            ..FakeBehavior::default()
        })
        .await
    }

    async fn with(behavior: FakeBehavior) -> Scripted {
        let lobby = FakeLobby::start(behavior).await;
        let (handle, updates, fake) = scripted_handle(&lobby);
        Scripted {
            handle,
            updates,
            snapshot: Arc::default(),
            fake,
            lobby,
        }
    }

    async fn history_asked(&mut self) {
        let asked = tokio::time::timeout(WAIT, async {
            while !matches!(
                self.lobby.next_observed().await,
                Observed::MessagesRequested { .. }
            ) {}
        })
        .await;
        assert!(asked.is_ok(), "timed out waiting for a history request");
    }

    /// Until the Session took `n` history pages, the ones it dropped included.
    async fn pages_taken(&self, n: u64) {
        let taken = tokio::time::timeout(WAIT, async {
            while inspect(&self.handle, Session::history_pages).await < n {
                tokio::task::yield_now().await;
            }
        })
        .await;
        assert!(taken.is_ok(), "timed out waiting for {n} history pages");
    }

    fn ready(&self, ready: ServerMsg) {
        self.fake.emit(ConnEvent::Msg(ready));
        self.fake.emit(ConnEvent::Phase(Phase::Connected));
    }

    async fn until(&mut self, what: &str, cond: impl Fn(&Snapshot) -> bool) {
        let waited = tokio::time::timeout(WAIT, async {
            while !cond(&self.snapshot) {
                assert!(self.updates.changed().await, "the Session ended");
                self.snapshot = self.updates.take().snapshot;
            }
        })
        .await;
        assert!(waited.is_ok(), "timed out waiting for {what}");
    }
}

fn message(id: i64, author: &str, content: &str) -> Message {
    match frames::message(id, author, content, &format!("n{id}")) {
        ServerMsg::ChatEvent(SequencedEvent {
            event: ChatEvent::Created { message },
            ..
        }) => *message,
        _ => unreachable!("a CHAT_EVENT Created"),
    }
}

/// READY from bob's view, with `sync` and the Lobby's current cursor.
fn ready(sync: ReadySync, cursor: u64) -> ServerMsg {
    let mut ready = frames::ready("bob", &[("alice", Presence::Online)]);
    if let ServerMsg::Ready(r) = &mut ready {
        r.sync = sync;
        r.cursor = cursor;
    }
    ready
}

fn snapshot(messages: Vec<Message>, has_more: bool, cursor: u64) -> ReadySync {
    ReadySync::Snapshot {
        page: MessagePage {
            messages,
            has_more,
            cursor,
        },
    }
}

/// READY delta applies creates, edits, deletes, and reactions in cursor order and skips
/// already-applied cursors.
#[tokio::test]
async fn ready_delta_applies_creates_edits_deletes_and_reactions() {
    let mut s = Scripted::start(Vec::new()).await;
    let first = message(1, "alice", "teh cat");
    let second = message(2, "alice", "oops");
    s.ready(ready(snapshot(vec![first.clone(), second], false, 2), 2));
    s.until("initial snapshot loaded", |s| {
        s.state.history == History::Loaded && s.state.chat.len() == 2 && s.state.cursor == 2
    })
    .await;

    let alice_id = first.author.id.clone();
    let third = message(3, "alice", "hello");
    let delta = ReadySync::Delta {
        events: vec![
            // Cursor 2 was already applied: must be ignored.
            SequencedEvent {
                cursor: 2,
                event: ChatEvent::Deleted {
                    message_id: MessageId::new(1).unwrap(),
                },
            },
            SequencedEvent {
                cursor: 3,
                event: ChatEvent::Edited {
                    message_id: MessageId::new(1).unwrap(),
                    content: "the cat".into(),
                    edited_at: UnixMs(first.created_at.0 + 5_000),
                },
            },
            SequencedEvent {
                cursor: 4,
                event: ChatEvent::Deleted {
                    message_id: MessageId::new(2).unwrap(),
                },
            },
            SequencedEvent {
                cursor: 5,
                event: ChatEvent::Created {
                    message: Box::new(third),
                },
            },
            SequencedEvent {
                cursor: 6,
                event: ChatEvent::ReactionSet {
                    message_id: MessageId::new(1).unwrap(),
                    user_id: alice_id,
                    emoji: "🔥".into(),
                    active: true,
                },
            },
        ],
    };
    s.ready(ready(delta, 6));
    s.until("delta applied", |s| s.state.cursor == 6).await;

    let items: Vec<(i64, &str, usize)> = s
        .snapshot
        .state
        .chat
        .values()
        .map(|m| (m.id.get(), m.content.as_str(), m.reactions.len()))
        .collect();
    assert_eq!(items, [(1, "the cat", 1), (3, "hello", 0)]);
}

/// alice renamed herself to "alicia" between the history read and the roster READY carries:
/// her Message shows the roster's name, not the page's.
#[tokio::test]
async fn ready_history_read_before_a_rename_shows_the_new_name() {
    let mut s = Scripted::start(Vec::new()).await;
    let mut ready = ready(snapshot(vec![message(1, "alice", "hi")], false, 1), 1);
    if let ServerMsg::Ready(r) = &mut ready {
        let alice = r
            .members
            .iter_mut()
            .find(|m| m.username.as_str() == "alice")
            .expect("alice on the roster");
        alice.username = "alicia".parse().expect("a valid username");
    }
    s.ready(ready);
    s.until("READY taken", |s| s.state.history == History::Loaded)
        .await;
    let author = s.snapshot.state.chat.values().map(|m| &m.author.username);
    assert_eq!(author.collect::<Vec<_>>(), ["alicia"]);
}

/// An older page requested under one READY answers after the next READY started the feed over
/// with a fresh snapshot: the old answer is dropped, so the feed has no hole.
#[tokio::test]
async fn an_older_page_that_answers_after_a_newer_ready_snapshot_is_dropped() {
    let gate = Arc::new(Notify::new());
    let mut s = Scripted::with(FakeBehavior {
        history: vec![message(1, "alice", "one"), message(2, "alice", "two")],
        history_gate: Some(gate.clone()),
        ..FakeBehavior::default()
    })
    .await;
    s.ready(ready(
        snapshot(vec![message(3, "alice", "three")], true, 3),
        3,
    ));
    s.until("initial snapshot with more", |s| {
        s.state.history == History::Loaded && s.state.older == Older::Available
    })
    .await;

    s.handle.dispatch(Intent::LoadOlder);
    s.history_asked().await;

    let newest = snapshot(
        vec![message(5, "alice", "five"), message(6, "alice", "six")],
        true,
        6,
    );
    s.fake.emit(ConnEvent::Msg(ready(newest, 6)));
    let ids = |s: &Snapshot| s.state.chat.keys().map(|id| id.get()).collect::<Vec<_>>();
    s.until("the feed started over", |s| ids(s) == [5, 6]).await;
    gate.notify_one();
    s.pages_taken(1).await;
    let held = inspect(&s.handle, |s| {
        s.state.chat.keys().map(|id| id.get()).collect::<Vec<_>>()
    })
    .await;
    assert_eq!(held, [5, 6], "the stale older page left no Messages behind");
}

/// An older page read before a live edit and delete answers after those live events arrived: the
/// edit survives and the deleted Message is not resurrected.
#[tokio::test]
async fn an_older_page_in_flight_does_not_undo_live_edit_or_resurrect_delete() {
    let gate = Arc::new(Notify::new());
    let old_one = message(1, "alice", "teh cat");
    let old_two = message(2, "alice", "delete me");
    let mut s = Scripted::with(FakeBehavior {
        history: vec![old_one.clone(), old_two],
        history_gate: Some(gate.clone()),
        ..FakeBehavior::default()
    })
    .await;
    s.ready(ready(
        snapshot(vec![message(3, "alice", "three")], true, 3),
        3,
    ));
    s.until("initial snapshot with more", |s| {
        s.state.history == History::Loaded && s.state.older == Older::Available
    })
    .await;

    // Request older page (FakeLobby will serve cursor = 2 with messages 1 and 2).
    s.handle.dispatch(Intent::LoadOlder);
    s.history_asked().await;

    // While LoadOlder is in flight, live edit for #1 (cursor 4) and live delete for #2 (cursor 5)
    // arrive before those messages are loaded in the feed.
    s.fake
        .emit(ConnEvent::Msg(ServerMsg::ChatEvent(SequencedEvent {
            cursor: 4,
            event: ChatEvent::Edited {
                message_id: MessageId::new(1).unwrap(),
                content: "the cat".into(),
                edited_at: UnixMs(old_one.created_at.0 + 5_000),
            },
        })));
    s.fake
        .emit(ConnEvent::Msg(ServerMsg::ChatEvent(SequencedEvent {
            cursor: 5,
            event: ChatEvent::Deleted {
                message_id: MessageId::new(2).unwrap(),
            },
        })));
    s.until("live events advanced cursor", |s| s.state.cursor == 5)
        .await;

    // Release the stale older page: #1 must show "the cat" and #2 must stay deleted.
    gate.notify_one();
    s.pages_taken(1).await;
    s.until("older page reconciled", |s| {
        s.state.older == Older::Beginning
    })
    .await;
    let feed: Vec<(i64, &str)> = s
        .snapshot
        .state
        .chat
        .values()
        .map(|m| (m.id.get(), m.content.as_str()))
        .collect();
    assert_eq!(feed, [(1, "the cat"), (3, "three")]);
}

/// A duplicate-nonce replay carrying an older cursor (`<= self.cursor`) still settles the
/// sender's pending send instead of letting it time out.
#[tokio::test]
async fn duplicate_nonce_replay_with_old_cursor_settles_pending_send() {
    let mut s = Scripted::start(Vec::new()).await;
    s.ready(ready(
        snapshot(vec![message(10, "alice", "latest")], false, 10),
        10,
    ));
    s.until("connected at cursor 10", |s| {
        s.state.history == History::Loaded && s.state.cursor == 10
    })
    .await;

    s.handle.dispatch(Intent::Send("my retried msg".into()));
    s.until("pending send queued", |s| s.state.pending.len() == 1)
        .await;
    let nonce = s.snapshot.state.pending[0].nonce.clone();

    // Server replays the already-stored Message with its original cursor (3 <= 10).
    let replay = frames::message(3, "bob", "my retried msg", &nonce);
    s.fake.emit(ConnEvent::Msg(replay));
    s.until("pending send settled by duplicate replay", |s| {
        s.state.pending.is_empty()
    })
    .await;
    assert_eq!(s.snapshot.state.cursor, 10);
}

/// An older page in flight across a reconnect whose READY Delta edits a Message in that page still
/// reflects that edit once the page arrives.
#[tokio::test]
async fn an_older_page_in_flight_across_a_ready_delta_keeps_the_delta_edit() {
    let gate = Arc::new(Notify::new());
    let old_one = message(1, "alice", "teh cat");
    let mut s = Scripted::with(FakeBehavior {
        history: vec![old_one.clone()],
        history_gate: Some(gate.clone()),
        ..FakeBehavior::default()
    })
    .await;
    s.ready(ready(
        snapshot(vec![message(2, "alice", "two")], true, 2),
        2,
    ));
    s.until("initial snapshot with more", |s| {
        s.state.history == History::Loaded && s.state.older == Older::Available
    })
    .await;

    s.handle.dispatch(Intent::LoadOlder);
    s.history_asked().await;

    // Reconnect delivers a READY Delta editing #1 (cursor 3 > page cursor 1) while LoadOlder is
    // still in flight.
    let delta = ReadySync::Delta {
        events: vec![SequencedEvent {
            cursor: 3,
            event: ChatEvent::Edited {
                message_id: MessageId::new(1).unwrap(),
                content: "the cat".into(),
                edited_at: UnixMs(old_one.created_at.0 + 5_000),
            },
        }],
    };
    s.ready(ready(delta, 3));
    s.until("delta applied", |s| s.state.cursor == 3).await;

    gate.notify_one();
    s.pages_taken(1).await;
    s.until("older page reconciled", |s| {
        s.state.older == Older::Beginning
    })
    .await;
    let feed: Vec<(i64, &str)> = s
        .snapshot
        .state
        .chat
        .values()
        .map(|m| (m.id.get(), m.content.as_str()))
        .collect();
    assert_eq!(feed, [(1, "the cat"), (2, "two")]);
}

/// Deleting the oldest loaded Message while `LoadOlder` is in flight must not leave
/// `Older::Loading` stuck forever: the returning page still completes cleanly.
#[tokio::test]
async fn deleting_oldest_message_while_load_older_is_in_flight_does_not_strand_loading() {
    let gate = Arc::new(Notify::new());
    let mut s = Scripted::with(FakeBehavior {
        history: vec![message(1, "alice", "one")],
        history_gate: Some(gate.clone()),
        ..FakeBehavior::default()
    })
    .await;
    s.ready(ready(
        snapshot(
            vec![message(2, "alice", "two"), message(3, "alice", "three")],
            true,
            3,
        ),
        3,
    ));
    s.until("initial snapshot with more", |s| {
        s.state.history == History::Loaded && s.state.older == Older::Available
    })
    .await;

    s.handle.dispatch(Intent::LoadOlder);
    s.history_asked().await;

    // Delete #2 (the `before` boundary) while LoadOlder is still in flight.
    s.fake
        .emit(ConnEvent::Msg(ServerMsg::ChatEvent(SequencedEvent {
            cursor: 4,
            event: ChatEvent::Deleted {
                message_id: MessageId::new(2).unwrap(),
            },
        })));
    s.until("oldest message deleted", |s| s.state.chat.len() == 1)
        .await;

    gate.notify_one();
    s.pages_taken(1).await;
    s.until("older page completes instead of staying Loading", |s| {
        s.state.older == Older::Beginning
    })
    .await;
    let ids: Vec<i64> = s.snapshot.state.chat.keys().map(|id| id.get()).collect();
    assert_eq!(ids, [1, 3]);
}
