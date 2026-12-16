//! The Session's driver at its handle: Intents in, the newest snapshot and the news out, while
//! the connection never stops bringing events and the window may not keep up. The SSE stream is a
//! fake one, REST a `FakeLobby`, and media the real engine on fake devices.

use std::{sync::Arc, time::Duration};

use lobby_client::{
    ApiError, ApiKind, AudioSource, COMMAND_DEADLINE, CommandOk, ConnCommand, ConnEvent, History,
    Intent, LiveEvent, MediaConfig, MediaError, Phase, SessionEvent, SessionHandle, Snapshot,
    UiEffect, Updates, VoicePhase,
    ink::PenPoint,
    testing::{FakeBehavior, FakeConn, FakeLobby, frames, inspect, scripted_handle},
};
use lobby_protocol::{
    ChatEvent, ErrorCode, Message, MessageId, MessagePage, Presence, SequencedEvent, ShareId,
    UnixMs, VoiceSessionId, generated::VoiceJoined,
};
use tokio::task::JoinHandle;

use crate::common::WAIT;

/// mallory's Session run by its driver, Connected, with what it published so far.
struct Driven {
    handle: SessionHandle,
    updates: Updates,
    snapshot: Arc<Snapshot>,
    news: Vec<UiEffect>,
    fake: FakeConn,
    _lobby: FakeLobby,
}

impl Driven {
    /// Her own share 5 is on the roster with drawing on, so her pen draws on it.
    async fn connected() -> Driven {
        let lobby = FakeLobby::start(FakeBehavior::default()).await;
        let (handle, updates, fake) = scripted_handle(&lobby);
        let ready = frames::ready("mallory", &[("bob", Presence::Online)]);
        fake.emit(ConnEvent::Event(ready));
        fake.emit(ConnEvent::Phase(Phase::Connected));
        fake.emit(ConnEvent::Event(frames::sharing_ink("mallory", 5, Some(1))));
        let mut d = Driven {
            handle,
            updates,
            snapshot: Arc::default(),
            news: Vec::new(),
            fake,
            _lobby: lobby,
        };
        d.until("Connected with history and the share", |s| {
            s.state.history == History::Loaded && s.state.pen_share().is_some()
        })
        .await;
        d
    }

    fn take(&mut self) {
        let update = self.updates.take();
        self.snapshot = update.snapshot;
        self.news.extend(update.news.0);
    }

    async fn until(&mut self, what: &str, cond: impl Fn(&Snapshot) -> bool) {
        let waited = tokio::time::timeout(WAIT, async {
            while !cond(&self.snapshot) {
                assert!(self.updates.changed().await, "the Session ended");
                self.take();
            }
        })
        .await;
        assert!(waited.is_ok(), "timed out waiting for {what}");
    }

    async fn act(&mut self, intent: Intent) {
        let n = self.handle.dispatch(intent);
        self.until("the Intent taken", |s| s.intents >= n).await;
    }

    /// The connection drops, and the next one brings `ready` plus optional replayed events.
    async fn back_with(&mut self, ready: LiveEvent, replay: Vec<SequencedEvent>) {
        self.fake.emit(ConnEvent::Disconnected);
        self.fake
            .emit(ConnEvent::Phase(Phase::Connecting { attempt: 0 }));
        self.until("away", |s| s.state.phase != Phase::Connected)
            .await;
        self.fake.emit(ConnEvent::Event(ready));
        self.fake.emit(ConnEvent::Phase(Phase::Connected));
        for ev in replay {
            self.fake.emit(ConnEvent::Event(LiveEvent::Chat(ev)));
        }
    }

    /// In Voice as session 7: the Lobby took the Join.
    async fn in_voice(&mut self) {
        self.act(Intent::JoinVoice {
            media: Box::new(MediaConfig::fake()),
            volumes: Default::default(),
        })
        .await;
        let join_id = tokio::time::timeout(WAIT, async {
            loop {
                let sent = self.fake.sent();
                if let Some((id, _)) = sent
                    .into_iter()
                    .find(|(_, c)| matches!(c, ConnCommand::VoiceJoin(_)))
                {
                    return id;
                }
                assert!(self.updates.changed().await, "the Session ended");
                self.take();
            }
        })
        .await
        .expect("POST /voice went out");
        self.fake.emit_ok(
            join_id,
            CommandOk::VoiceJoined(VoiceJoined {
                voice_session_id: VoiceSessionId::new(7).unwrap(),
                muted: false,
                deafened: false,
            }),
        );
        self.fake.emit(ConnEvent::Event(frames::in_voice(
            "mallory", false, false, false,
        )));
        self.until("In Voice", |s| {
            matches!(s.state.voice.phase, VoicePhase::InVoice { .. })
        })
        .await;
    }
}

/// Bob going online and offline as fast as the Session's channel takes it, until aborted: the
/// queue is never empty when the driver looks, and the state does not grow.
fn flood(fake: &FakeConn) -> JoinHandle<()> {
    let events = fake.sender();
    tokio::spawn(async move {
        for i in 0u64.. {
            let presence = if i % 2 == 0 {
                Presence::Offline
            } else {
                Presence::Online
            };
            let member = frames::member("bob", presence);
            let ev = SessionEvent::Conn(ConnEvent::Event(LiveEvent::MemberUpsert(member)));
            if events.send(ev).await.is_err() {
                return;
            }
        }
    })
}

fn share() -> ShareId {
    ShareId::new(5).unwrap()
}

fn ready_reset(cursor: u64, messages: Vec<Message>) -> LiveEvent {
    let mut snap = frames::ready_snapshot("mallory", &[("bob", Presence::Online)]);
    snap.cursor = cursor;
    LiveEvent::ReadyReset {
        ready: Box::new(snap),
        page: MessagePage {
            messages,
            has_more: false,
            cursor: lobby_protocol::ChatCursor::new(cursor),
        },
    }
}

fn ready_delta(through: u64) -> LiveEvent {
    let mut snap = frames::ready_snapshot("mallory", &[("bob", Presence::Online)]);
    snap.cursor = through;
    LiveEvent::ReadyDelta {
        ready: Box::new(snap),
        through,
    }
}

fn bobs(id: i64, content: &str) -> Message {
    let nonce = format!("bob-nonce-{id:08}");
    let LiveEvent::Chat(SequencedEvent {
        event: ChatEvent::Created { message },
        ..
    }) = frames::message(id, "bob", content, &nonce)
    else {
        unreachable!("frames::message is a chat Created")
    };
    *message
}

fn feed(s: &Snapshot) -> Vec<(i64, String)> {
    let chat = s.state.chat.values();
    chat.map(|m| (m.id.get(), m.content.clone())).collect()
}

/// mallory is away while bob edits one of his Messages and deletes another. Back, her `ready`
/// delta brings the feed up to date, stale live events are ignored, and a later reset replaces
/// cleanly.
#[tokio::test]
async fn back_from_away_the_feed_shows_what_was_edited_and_deleted_meanwhile() {
    let hi = bobs(1, "hi");
    let cat = bobs(2, "teh cat");
    let oops = bobs(3, "oops, wrong Lobby");
    let lobby = FakeLobby::start(FakeBehavior::default()).await;
    let (handle, updates, fake) = scripted_handle(&lobby);
    let mut d = Driven {
        handle,
        updates,
        snapshot: Arc::default(),
        news: Vec::new(),
        fake,
        _lobby: lobby,
    };
    d.fake.emit(ConnEvent::Event(ready_reset(
        3,
        vec![hi.clone(), cat.clone(), oops],
    )));
    d.fake.emit(ConnEvent::Phase(Phase::Connected));
    d.until("the newest page", |s| {
        s.state.history == History::Loaded && s.state.chat.len() == 3
    })
    .await;

    d.back_with(
        ready_delta(5),
        vec![
            SequencedEvent {
                cursor: lobby_protocol::ChatCursor::new(4),
                event: ChatEvent::Edited {
                    message_id: MessageId::new(2).unwrap(),
                    content: "the cat".into(),
                    edited_at: UnixMs(cat.created_at.0 + 5_000),
                },
            },
            SequencedEvent {
                cursor: lobby_protocol::ChatCursor::new(5),
                event: ChatEvent::Deleted {
                    message_id: MessageId::new(3).unwrap(),
                },
            },
        ],
    )
    .await;
    d.until("the edit and the delete caught up", |s| {
        s.state.phase == Phase::Connected && s.state.cursor == 5
    })
    .await;
    let right = [(1, "hi".to_owned()), (2, "the cat".to_owned())];
    assert_eq!(feed(&d.snapshot), right);

    // Duplicate cursor 4 is ignored; newer cursor 6 applies.
    d.fake
        .emit(ConnEvent::Event(LiveEvent::Chat(SequencedEvent {
            cursor: lobby_protocol::ChatCursor::new(4),
            event: ChatEvent::Edited {
                message_id: MessageId::new(2).unwrap(),
                content: "stale".into(),
                edited_at: UnixMs(cat.created_at.0 + 1_000),
            },
        })));
    d.fake
        .emit(ConnEvent::Event(LiveEvent::Chat(SequencedEvent {
            cursor: lobby_protocol::ChatCursor::new(6),
            event: ChatEvent::Edited {
                message_id: MessageId::new(1).unwrap(),
                content: "hi!".into(),
                edited_at: UnixMs(hi.created_at.0 + 9_000),
            },
        })));
    d.until("the live edit", |s| s.state.cursor == 6).await;
    let updated = [(1, "hi!".to_owned()), (2, "the cat".to_owned())];
    assert_eq!(feed(&d.snapshot), updated);

    // Away long enough that the Lobby starts the feed over with a fresh snapshot.
    d.back_with(
        ready_reset(
            6,
            vec![
                Message {
                    content: "hi!".into(),
                    edited_at: Some(UnixMs(hi.created_at.0 + 9_000)),
                    ..hi
                },
                Message {
                    content: "the cat".into(),
                    edited_at: Some(UnixMs(cat.created_at.0 + 5_000)),
                    ..cat
                },
            ],
        ),
        vec![],
    )
    .await;
    d.until("the newest snapshot", |s| {
        s.state.phase == Phase::Connected && s.state.history == History::Loaded
    })
    .await;
    assert_eq!(feed(&d.snapshot), updated);
}

#[tokio::test]
async fn a_send_times_out_on_time_while_events_and_the_pen_never_stop() {
    let mut d = Driven::connected().await;
    tokio::time::pause();
    let t0 = tokio::time::Instant::now();
    d.act(Intent::Send("hello".into())).await;
    assert_eq!(d.snapshot.state.pending.len(), 1, "on its way");
    let at = PenPoint::new(0.1, 0.1);
    d.act(Intent::PenDown { share: share(), at }).await;
    assert!(d.snapshot.pen_down);
    let flood = flood(&d.fake);
    let failed_after = loop {
        tokio::time::advance(Duration::from_millis(1)).await;
        let moved = (t0.elapsed().as_millis() % 1000) as f32 / 1000.;
        d.handle.dispatch(Intent::PenTo(PenPoint::new(moved, 0.5)));
        d.take();
        if d.news
            .iter()
            .any(|e| matches!(e, UiEffect::SendFailed { .. }))
        {
            break t0.elapsed();
        }
        d.news.clear();
        assert!(
            t0.elapsed() < COMMAND_DEADLINE * 2,
            "the send never timed out"
        );
    };
    flood.abort();
    assert!(
        failed_after >= COMMAND_DEADLINE
            && failed_after <= COMMAND_DEADLINE + Duration::from_millis(5),
        "failed {failed_after:?} after the send, its deadline is {COMMAND_DEADLINE:?}"
    );
    assert!(d.snapshot.state.pending.is_empty());
    assert!(d.snapshot.pen_down, "the stroke went on all along");
}

/// `POST /voice` goes out while the devices open, so a microphone that does not open leaves Voice
/// again, and the Issue says why.
#[tokio::test]
async fn a_microphone_that_does_not_open_leaves_voice_again() {
    let mut d = Driven::connected().await;
    let media = MediaConfig {
        source: AudioSource::Broken(MediaError::DeviceNotFound),
        ..MediaConfig::fake()
    };
    d.act(Intent::JoinVoice {
        media: Box::new(media),
        volumes: Default::default(),
    })
    .await;
    d.until("Voice ended", |s| s.state.voice.phase == VoicePhase::Idle)
        .await;
    let sent: Vec<ConnCommand> = d.fake.sent().into_iter().map(|(_, c)| c).collect();
    let join = sent
        .iter()
        .position(|m| matches!(m, ConnCommand::VoiceJoin(_)));
    let leave = sent
        .iter()
        .position(|m| matches!(m, ConnCommand::VoiceLeave));
    assert!(
        matches!((join, leave), (Some(j), Some(l)) if j < l),
        "VoiceJoin, then VoiceLeave: {sent:?}"
    );
    assert!(
        d.news.iter().any(|e| matches!(e, UiEffect::Issue(_))),
        "an Issue says why"
    );
}

#[tokio::test]
async fn leave_and_quit_end_the_call_at_once_under_a_flood_with_the_window_behind() {
    let mut d = Driven::connected().await;
    d.in_voice().await;
    d.fake.sent();
    let flood = flood(&d.fake);
    d.handle.dispatch(Intent::LeaveVoice);
    let (running, phase) = inspect(&d.handle, |s| {
        (s.voice_media_running(), s.state.voice.phase)
    })
    .await;
    assert!(!running, "the media stopped with no answer from the Lobby");
    assert_eq!(phase, VoicePhase::Idle);
    assert!(
        d.fake
            .sent()
            .iter()
            .any(|(_, c)| matches!(c, ConnCommand::VoiceLeave)),
        "VoiceLeave went out"
    );
    let shutdown = tokio::time::timeout(WAIT, d.handle.shutdown()).await;
    assert!(
        matches!(shutdown, Ok(Ok(()))),
        "the shutdown finished: {shutdown:?}"
    );
    assert!(d.fake.is_cancelled(), "the connection closed");
    flood.abort();
}

/// Well under the 1.5 s a media thread that never stops is given.
const AT_ONCE: Duration = Duration::from_millis(1000);

/// A quit while the event queue is full: the teardown takes the events that still come, so the
/// device thread waiting for room to say the devices opened gets to its stop.
#[tokio::test]
async fn a_quit_behind_a_full_event_queue_ends_at_once() {
    let d = Driven::connected().await;
    let Driven {
        mut handle, fake, ..
    } = d;
    let events = fake.sender();
    let bob = || {
        let member = frames::member("bob", Presence::Online);
        SessionEvent::Conn(ConnEvent::Event(LiveEvent::MemberUpsert(member)))
    };
    while events.try_send(bob()).is_ok() {}
    handle.dispatch(Intent::JoinVoice {
        media: Box::new(MediaConfig::fake()),
        volumes: Default::default(),
    });
    let shutdown = tokio::time::timeout(AT_ONCE, handle.shutdown()).await;
    assert!(
        matches!(shutdown, Ok(Ok(()))),
        "the shutdown finished at once: {shutdown:?}"
    );
    assert!(fake.is_cancelled(), "the connection closed");
}

/// A send the Lobby's throttle refused waits for its retry, and the connection drops meanwhile:
/// nothing is due while disconnected, so the driver sleeps instead of turning on a deadline it
/// cannot act on once it passes.
#[tokio::test]
async fn a_throttled_send_waits_without_a_deadline_while_disconnected() {
    let mut d = Driven::connected().await;
    d.act(Intent::Send("hi".into())).await;
    let id = d
        .fake
        .sent()
        .into_iter()
        .find(|(_, c)| matches!(c, ConnCommand::MessageSend(_)))
        .map(|(id, _)| id)
        .expect("the send went out");
    d.fake.emit_err(
        id,
        ApiError {
            status: Some(429),
            kind: ApiKind::Server(ErrorCode::RateLimited),
            message: "slow down".into(),
            retry_after: Some(Duration::from_secs(1)),
            detail: None,
        },
    );
    d.fake.emit(ConnEvent::Phase(Phase::Reconnecting {
        attempt: 1,
        max: 5,
        retry_in: Duration::from_secs(1),
    }));
    d.until("disconnected with the send queued", |s| {
        matches!(s.state.phase, Phase::Reconnecting { .. })
            && s.state.pending.iter().any(|p| p.queued)
    })
    .await;
    let due = inspect(&d.handle, |s| s.next_deadline()).await;
    assert_eq!(due, None, "nothing is due while disconnected");
}

#[tokio::test]
async fn dropping_the_handle_ends_the_session_and_its_connection() {
    let mut d = Driven::connected().await;
    d.in_voice().await;
    let flood = flood(&d.fake);
    let Driven {
        handle,
        mut updates,
        fake,
        ..
    } = d;
    drop(handle);
    let ended = tokio::time::timeout(WAIT, async { while updates.changed().await {} }).await;
    assert!(ended.is_ok(), "the driver ended");
    assert!(fake.is_cancelled(), "the connection closed");
    flood.abort();
}
