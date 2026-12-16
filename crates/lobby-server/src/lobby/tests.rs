use futures_util::FutureExt as _;
use lobby_protocol::{
    AuthorRef, ChatEvent, Message, MessageId, Quality, ShareStart, UnixMs, Username,
    VoiceSessionId,
    generated::{ClosedReason, SseEvent},
};
use tokio_util::sync::CancellationToken;

use super::*;
use crate::sfu::{SfuEventKind, SfuInbox};

fn profile(name: &str) -> Profile {
    Profile {
        id: UserId::random(),
        username: Username::parse(name).unwrap(),
        email: format!("{name}@lobby.test").parse().unwrap(),
        avatar: None,
        created_at: UnixMs(1),
    }
}

struct TestConn {
    id: ConnId,
    session: SessionId,
    initial: Vec<SseFrame>,
    rx: mpsc::Receiver<SseFrame>,
    kick: Kick,
}

impl TestConn {
    fn events(&mut self) -> Vec<SseEvent> {
        let mut out = Vec::new();
        for f in std::mem::take(&mut self.initial) {
            out.push(SseEvent::decode(f.event, &f.data).unwrap().unwrap());
        }
        while let Ok(f) = self.rx.try_recv() {
            out.push(SseEvent::decode(f.event, &f.data).unwrap().unwrap());
        }
        out
    }
}

fn no_history(lobby: &Lobby) -> SyncRead {
    let cursor = lobby.lock().cursor;
    SyncRead {
        cursor,
        sync: SyncMode::Reset,
    }
}

fn connect(lobby: &Lobby, user: &UserId, id: u64, queue: usize) -> TestConn {
    connect_session(lobby, user, id, id, queue, Presence::Online)
}

fn connect_session(
    lobby: &Lobby,
    user: &UserId,
    id: u64,
    session: u64,
    queue: usize,
    presence: Presence,
) -> TestConn {
    let (tx, rx) = mpsc::channel(queue);
    let kick = Kick::child_of(&CancellationToken::new());
    let ephemeral = SseEphemeralQueue::new(EPHEMERAL_QUEUE_FRAMES, EPHEMERAL_MAX_AGE);
    let heartbeat = Arc::new(SseHeartbeat::new(Instant::now(), UnixMs(i64::MAX)));
    let reg = lobby
        .register_sse(
            user,
            SseConn {
                id: ConnId(id),
                session: SessionId(session),
                tx,
                ephemeral,
                heartbeat,
                kick: kick.clone(),
                auth_epoch: lobby.auth_epoch(),
            },
            presence,
            no_history(lobby),
            10_000,
        )
        .unwrap();
    let mut initial = Vec::with_capacity(1 + reg.replay.len());
    initial.push(reg.ready);
    initial.extend(reg.replay);
    TestConn {
        id: ConnId(id),
        session: SessionId(session),
        initial,
        rx,
        kick,
    }
}

fn join_voice(lobby: &Lobby, user: &UserId, conn: &TestConn, sfu: &mut SfuInbox) -> VoiceSessionId {
    let join = VoiceCommand::Join {
        muted: false,
        deafened: false,
    };
    lobby
        .voice_rest(user, conn.session, conn.id, join, Instant::now())
        .unwrap();
    let Some(SfuCmd {
        vsid,
        op: SfuOp::Join { .. },
        ..
    }) = sfu.try_recv()
    else {
        panic!("the SFU was asked to join");
    };
    let connected = SfuEvent {
        user: user.clone(),
        vsid,
        kind: SfuEventKind::Connected,
    };
    lobby.on_sfu_event(connected, Instant::now());
    vsid
}

fn voice_of(events: &[SseEvent], name: &str) -> Vec<Option<lobby_protocol::generated::VoiceState>> {
    events
        .iter()
        .filter_map(|e| match e {
            SseEvent::MemberUpsert(u) if u.member.username.as_str() == name => Some(u.member.voice),
            _ => None,
        })
        .collect()
}

#[test]
fn a_replaced_connection_gets_voice_ended_before_replaced_and_the_new_one_stays() {
    let (alice, bob) = (profile("alice"), profile("bob"));
    let (lobby, mut sfu) = test_lobby(&[alice.clone(), bob.clone()]);
    let mut b = connect_session(&lobby, &bob.id, 1, 1, 64, Presence::Online);
    b.events();
    let vsid = join_voice(&lobby, &bob.id, &b, &mut sfu);
    b.events();
    // Reconnecting with the same session replaces the older connection.
    let mut b2 = connect_session(&lobby, &bob.id, 2, 1, 64, Presence::Online);
    let old = b.events();
    assert!(
        matches!(
            old.last(),
            Some(SseEvent::VoiceEnded(e))
                if e.reason == lobby_protocol::generated::VoiceEndReason::Replaced
                    && e.voice_session_id == vsid
        ),
        "{old:?}"
    );
    assert_eq!(b.kick.reason(), CloseReason::Replaced);
    assert_eq!(
        sfu.try_recv(),
        Some(SfuCmd {
            user: bob.id.clone(),
            vsid,
            op: SfuOp::Leave
        })
    );
    let SseEvent::Ready(ready) = &b2.events()[0] else {
        panic!()
    };
    assert_eq!(
        ready.members.iter().find(|m| m.id == bob.id).unwrap().voice,
        None
    );
    lobby.unregister(&bob.id, b.id);
    assert_eq!(lobby.counts().connections, 1);
    let _ = join_voice(&lobby, &bob.id, &b2, &mut sfu);
    lobby.unregister(&bob.id, b.id);
    assert_eq!(lobby.counts().in_voice, 1);
}

#[test]
fn distinct_sessions_stay_connected_aggregate_presence_and_transfer_voice() {
    let (alice, bob) = (profile("alice"), profile("bob"));
    let (lobby, mut sfu) = test_lobby(&[alice.clone(), bob.clone()]);
    let mut watcher = connect(&lobby, &alice.id, 10, 64);
    let mut phone = connect_session(&lobby, &bob.id, 1, 1, 64, Presence::Idle);
    let mut desktop = connect_session(&lobby, &bob.id, 2, 2, 64, Presence::Online);
    assert!(phone.kick.kicked().now_or_never().is_none());
    assert!(desktop.kick.kicked().now_or_never().is_none());
    assert_eq!(
        lobby.counts(),
        Counts {
            members: 2,
            connections: 3,
            online: 2,
            in_voice: 0,
        }
    );
    let last_presence = |events: &[SseEvent]| {
        events.iter().rev().find_map(|e| match e {
            SseEvent::MemberUpsert(u) if u.member.id == bob.id => Some(u.member.presence),
            _ => None,
        })
    };
    assert_eq!(last_presence(&watcher.events()), Some(Presence::Online));

    // DND on either device wins; clearing it falls back to the highest remaining presence.
    assert!(
        lobby
            .set_presence_for_session(&bob.id, phone.session, phone.id, Presence::Dnd)
            .unwrap()
    );
    assert_eq!(last_presence(&watcher.events()), Some(Presence::Dnd));
    assert!(
        lobby
            .set_presence_for_session(&bob.id, phone.session, phone.id, Presence::Idle)
            .unwrap()
    );
    assert_eq!(last_presence(&watcher.events()), Some(Presence::Online));
    // Going Idle on Desktop while Phone is already Idle moves the aggregate to Idle.
    assert!(
        lobby
            .set_presence_for_session(&bob.id, desktop.session, desktop.id, Presence::Idle)
            .unwrap()
    );
    assert_eq!(last_presence(&watcher.events()), Some(Presence::Idle));
    assert!(
        lobby
            .set_presence_for_session(&bob.id, desktop.session, desktop.id, Presence::Online)
            .unwrap()
    );
    watcher.events();

    // Joining Voice on Desktop while Phone is in Voice moves Voice cleanly without kicking Phone.
    let vsid1 = join_voice(&lobby, &bob.id, &phone, &mut sfu);
    phone.events();
    desktop.events();
    lobby
        .voice_rest(
            &bob.id,
            desktop.session,
            desktop.id,
            VoiceCommand::Join {
                muted: false,
                deafened: false,
            },
            Instant::now(),
        )
        .unwrap();
    assert_eq!(
        sfu.try_recv(),
        Some(SfuCmd {
            user: bob.id.clone(),
            vsid: vsid1,
            op: SfuOp::Leave,
        })
    );
    let Some(SfuCmd {
        vsid: vsid2,
        op: SfuOp::Join { .. },
        ..
    }) = sfu.try_recv()
    else {
        panic!("expected SFU Join for desktop after Phone's Leave");
    };
    lobby.on_sfu_event(
        SfuEvent {
            user: bob.id.clone(),
            vsid: vsid2,
            kind: SfuEventKind::Connected,
        },
        Instant::now(),
    );
    assert_ne!(vsid1, vsid2);
    assert!(phone.kick.kicked().now_or_never().is_none());
    let phone_events = phone.events();
    assert!(
        phone_events.iter().any(|e| matches!(
            e,
            SseEvent::VoiceEnded(ve)
                if ve.voice_session_id == vsid1
                    && ve.reason == lobby_protocol::generated::VoiceEndReason::Replaced
        )),
        "{phone_events:?}"
    );
    assert_eq!(lobby.counts().in_voice, 1);

    // Kicking only Phone's session leaves Desktop connected and in Voice.
    watcher.events();
    lobby.kick_session(SessionId(1));
    assert!(phone.kick.kicked().now_or_never().is_some());
    assert!(desktop.kick.kicked().now_or_never().is_none());
    lobby.unregister(&bob.id, phone.id);
    assert_eq!(lobby.counts().connections, 2);
    assert_eq!(lobby.counts().in_voice, 1);
    assert!(watcher.events().is_empty(), "bob stayed online on desktop");

    // Unregistering Desktop ends Voice and finally takes Bob offline.
    lobby.unregister(&bob.id, desktop.id);
    assert_eq!(last_presence(&watcher.events()), Some(Presence::Offline));
    assert_eq!(lobby.counts().in_voice, 0);
}

fn register_with(lobby: &Lobby, user: &UserId, id: u64, epoch: u64) -> Result<(), RegisterError> {
    let (tx, _rx) = mpsc::channel(16);
    lobby
        .register_sse(
            user,
            SseConn {
                id: ConnId(id),
                session: SessionId(id),
                tx,
                ephemeral: SseEphemeralQueue::new(EPHEMERAL_QUEUE_FRAMES, EPHEMERAL_MAX_AGE),
                heartbeat: Arc::new(SseHeartbeat::new(Instant::now(), UnixMs(i64::MAX))),
                kick: Kick::child_of(&CancellationToken::new()),
                auth_epoch: epoch,
            },
            Presence::Online,
            no_history(lobby),
            10_000,
        )
        .map(|_| ())
}

/// A session revoked between auth lookup and SSE registration never registers; a lookup that
/// starts after the revocation does (even with a reused session rowid), and a revocation of the
/// whole User covers all its sessions.
#[test]
fn a_revocation_after_the_auth_lookup_refuses_the_registration() {
    let (alice, bob) = (profile("alice"), profile("bob"));
    let (lobby, _sfu) = test_lobby(&[alice.clone(), bob.clone()]);
    let looked_up = lobby.auth_epoch();
    lobby.kick_session(SessionId(5));
    assert_eq!(
        register_with(&lobby, &alice.id, 5, looked_up),
        Err(RegisterError::Revoked)
    );
    assert_eq!(
        register_with(&lobby, &alice.id, 5, lobby.auth_epoch()),
        Ok(())
    );
    assert_eq!(
        register_with(&lobby, &bob.id, 6, looked_up),
        Ok(()),
        "another session"
    );

    let looked_up = lobby.auth_epoch();
    lobby.kick_user(&bob.id);
    assert_eq!(
        register_with(&lobby, &bob.id, 7, looked_up),
        Err(RegisterError::Revoked)
    );
    assert_eq!(
        register_with(&lobby, &bob.id, 7, lobby.auth_epoch()),
        Ok(())
    );
}

fn share_screen(
    lobby: &Lobby,
    user: &UserId,
    conn: &TestConn,
    vsid: VoiceSessionId,
    sfu: &mut SfuInbox,
) {
    let quality = Quality::UpTo1440;
    let start = VoiceCommand::ShareStart(ShareStart {
        audio: false,
        quality,
    });
    lobby
        .voice_rest(user, conn.session, conn.id, start, Instant::now())
        .unwrap();
    let cmd = sfu.try_recv();
    assert!(
        cmd.as_ref().is_some_and(|c| c.op
            == SfuOp::StartShare {
                quality,
                audio: false,
            }),
        "the share's quality reaches the SFU: {cmd:?}"
    );
    let started = SfuEvent {
        user: user.clone(),
        vsid,
        kind: SfuEventKind::ShareVideoStarted,
    };
    lobby.on_sfu_event(started, Instant::now());
}

/// Alice is In Voice and shares her screen, Bob watches, Carol is only connected. Removing her
/// ends her Voice first (the watcher gets the share-ended upsert), then removes her for
/// everyone else and closes her SSE stream with `removed`.
#[test]
fn member_removed_ends_voice_then_removes_then_closes_removed() {
    let (alice, bob, carol) = (profile("alice"), profile("bob"), profile("carol"));
    let (lobby, mut sfu) = test_lobby(&[bob.clone(), alice.clone(), carol.clone()]);
    let mut a = connect(&lobby, &alice.id, 1, 64);
    let mut b = connect(&lobby, &bob.id, 2, 64);
    let mut c = connect(&lobby, &carol.id, 3, 64);
    let vsid = join_voice(&lobby, &alice.id, &a, &mut sfu);
    join_voice(&lobby, &bob.id, &b, &mut sfu);
    share_screen(&lobby, &alice.id, &a, vsid, &mut sfu);
    let watch = VoiceCommand::Watch {
        sharer: alice.id.clone(),
    };
    lobby
        .voice_rest(&bob.id, b.session, b.id, watch, Instant::now())
        .unwrap();
    assert!(matches!(
        sfu.try_recv(),
        Some(SfuCmd {
            op: SfuOp::Watch { .. },
            ..
        })
    ));
    let sharing = |events: &[SseEvent]| {
        voice_of(events, "alice")
            .last()
            .cloned()
            .flatten()
            .and_then(|v| v.screen_share)
    };
    assert!(sharing(&b.events()).is_some(), "bob saw alice's share");
    a.events();
    c.events();
    let looked_up = lobby.auth_epoch();

    assert!(lobby.member_removed(&alice.id));

    let mine = a.events();
    assert!(
        matches!(
            mine.last(),
            Some(SseEvent::VoiceEnded(e))
                if e.reason == lobby_protocol::generated::VoiceEndReason::Kicked
                    && e.voice_session_id == vsid
        ),
        "alice's last event is her Voice ending: {mine:?}"
    );
    assert!(
        !mine.iter().any(|e| matches!(e, SseEvent::MemberRemoved(_))),
        "alice never hears her own removal: {mine:?}"
    );
    assert_eq!(a.kick.reason(), CloseReason::Removed);
    assert_eq!(CloseReason::Removed.sse_reason(), ClosedReason::Removed);
    for (who, events) in [("bob", b.events()), ("carol", c.events())] {
        let upsert = events
            .iter()
            .position(|e| matches!(e, SseEvent::MemberUpsert(u) if u.member.id == alice.id))
            .unwrap_or_else(|| panic!("{who} sees alice leave Voice: {events:?}"));
        let SseEvent::MemberUpsert(u) = &events[upsert] else {
            unreachable!()
        };
        assert_eq!(u.member.voice, None, "{who}: the share and Voice ended");
        let removed = events
            .iter()
            .position(|e| matches!(e, SseEvent::MemberRemoved(r) if r.user_id == alice.id))
            .unwrap_or_else(|| panic!("{who} hears member_removed: {events:?}"));
        assert!(upsert < removed, "{who}: Voice ends first: {events:?}");
        assert_eq!(
            removed,
            events.len() - 1,
            "{who}: nothing after: {events:?}"
        );
    }
    assert_eq!(
        sfu.try_recv(),
        Some(SfuCmd {
            user: alice.id.clone(),
            vsid,
            op: SfuOp::Leave
        })
    );

    lobby.unregister(&alice.id, a.id);
    assert!(b.events().is_empty() && c.events().is_empty());
    assert_eq!(
        lobby.counts(),
        Counts {
            members: 2,
            connections: 2,
            online: 2,
            in_voice: 1,
        }
    );
    assert_eq!(
        register_with(&lobby, &alice.id, 9, lobby.auth_epoch()),
        Err(RegisterError::NotAMember)
    );
    lobby.vouched_in(
        &AccessRequestId::random(),
        &bob.id,
        UnixMs(2),
        alice.clone(),
    );
    assert_eq!(
        register_with(&lobby, &alice.id, 9, looked_up),
        Err(RegisterError::Revoked)
    );
}

fn message(seq: i64, author: &Profile) -> Message {
    Message {
        id: MessageId::new(seq).unwrap(),
        author: AuthorRef {
            id: author.id.clone(),
            username: author.username.to_string(),
            avatar: None,
            deactivated: false,
        },
        content: format!("{seq}"),
        attachments: Vec::new(),
        nonce: format!("nonce-{seq}"),
        created_at: UnixMs(seq),
        edited_at: None,
        reply_to: None,
        reactions: Vec::new(),
    }
}

fn chat_ev(seq: i64, author: &Profile) -> SequencedEvent {
    SequencedEvent {
        cursor: seq as u64,
        event: ChatEvent::Created {
            message: Box::new(message(seq, author)),
        },
    }
}

#[test]
fn concurrent_broadcasts_reach_every_connection_in_one_order() {
    let people: Vec<Profile> = (0..4).map(|i| profile(&format!("user{i}"))).collect();
    let (lobby, _sfu) = test_lobby(&people);
    let mut conns: Vec<TestConn> = people
        .iter()
        .enumerate()
        .map(|(i, p)| connect(&lobby, &p.id, i as u64 + 1, 4096))
        .collect();
    for c in &mut conns {
        c.events();
    }
    std::thread::scope(|s| {
        for (t, author) in people.iter().enumerate() {
            let lobby = lobby.clone();
            s.spawn(move || {
                for i in 0..200 {
                    lobby.broadcast_chat_event(chat_ev((t * 1000 + i + 1) as i64, author));
                }
            });
        }
    });
    let orders: Vec<Vec<i64>> = conns
        .iter_mut()
        .map(|c| {
            c.events()
                .into_iter()
                .filter_map(|e| match e {
                    SseEvent::Chat(ev) => match ev.event {
                        lobby_protocol::generated::ChatEvent::Created { message } => {
                            Some(message.id.get())
                        }
                        _ => None,
                    },
                    _ => None,
                })
                .collect()
        })
        .collect();
    assert_eq!(orders[0].len(), 800);
    assert!(
        orders.iter().all(|o| *o == orders[0]),
        "O1: one order for all"
    );
}

mod ready_fold {
    //! The ready-fold law: a connection that folded every event since its `ready` sees exactly
    //! what a fresh connection's `ready` says.

    use std::collections::{BTreeMap, HashMap};

    use lobby_protocol::generated::Member as GenMember;
    use proptest::prelude::*;

    use super::*;

    const PEOPLE: usize = 4;

    #[derive(Debug, Clone)]
    enum Op {
        Connect(usize),
        Disconnect(usize),
        Presence(usize, Presence),
        Join(usize),
        MediaConnected(usize),
        Mute(usize, bool),
        Speaking(usize, bool),
        Leave(usize),
        Message(usize),
    }

    fn presence() -> impl Strategy<Value = Presence> {
        prop_oneof![
            Just(Presence::Online),
            Just(Presence::Idle),
            Just(Presence::Dnd),
            Just(Presence::Offline)
        ]
    }

    fn op() -> impl Strategy<Value = Op> {
        let who = 0..PEOPLE;
        prop_oneof![
            who.clone().prop_map(Op::Connect),
            who.clone().prop_map(Op::Disconnect),
            (who.clone(), presence()).prop_map(|(i, p)| Op::Presence(i, p)),
            who.clone().prop_map(Op::Join),
            who.clone().prop_map(Op::MediaConnected),
            (who.clone(), any::<bool>()).prop_map(|(i, m)| Op::Mute(i, m)),
            (who.clone(), any::<bool>()).prop_map(|(i, m)| Op::Speaking(i, m)),
            who.clone().prop_map(Op::Leave),
            who.prop_map(Op::Message),
        ]
    }

    fn fold(state: &mut BTreeMap<UserId, GenMember>, events: Vec<SseEvent>) {
        for e in events {
            match e {
                SseEvent::Ready(r) => {
                    *state = r
                        .members
                        .iter()
                        .map(|m| (m.id.clone(), m.clone()))
                        .collect();
                }
                SseEvent::MemberUpsert(u) => {
                    state.insert(u.member.id.clone(), u.member);
                }
                SseEvent::VoiceSpeaking(s) => {
                    if let Some(v) = state.get_mut(&s.user_id).and_then(|m| m.voice.as_mut()) {
                        v.speaking = s.speaking;
                    }
                }
                _ => {}
            }
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn a_folded_view_equals_a_fresh_ready(ops in prop::collection::vec(op(), 1..60)) {
            let mut people: Vec<Profile> =
                (0..PEOPLE).map(|i| profile(&format!("person{i}"))).collect();
            let observer = profile("observer");
            let fresh = profile("fresh");
            people.push(observer.clone());
            people.push(fresh.clone());
            let (lobby, mut sfu) = test_lobby(&people);
            let mut watch = connect(&lobby, &observer.id, 1000, 4096);
            let mut view = BTreeMap::new();
            fold(&mut view, watch.events());
            let mut conns: HashMap<(usize, u64), TestConn> = HashMap::new();
            let mut vsids: HashMap<usize, VoiceSessionId> = HashMap::new();
            let mut next_conn = 1;
            let now = Instant::now();
            for op in ops {
                // Alternate between two device sessions per Member so multi-device presence
                // aggregation and Voice transfer obey the ready-fold law too.
                let dev = (next_conn % 2) + 1;
                match op {
                    Op::Connect(i) => {
                        next_conn += 1;
                        let session = (i as u64) * 2 + dev;
                        let c = connect_session(
                            &lobby,
                            &people[i].id,
                            next_conn,
                            session,
                            4096,
                            Presence::Online,
                        );
                        conns.insert((i, dev), c);
                    }
                    Op::Disconnect(i) => {
                        if let Some(c) = conns.remove(&(i, dev)) {
                            lobby.unregister(&people[i].id, c.id);
                        }
                    }
                    Op::Presence(i, p) => {
                        if let Some(c) = conns.get(&(i, dev)) {
                            let _ = lobby.set_presence_for_session(&people[i].id, c.session, c.id, p);
                        }
                    }
                    Op::Join(i) | Op::Mute(i, _) | Op::Leave(i) => {
                        let Some(c) = conns.get(&(i, dev)) else { continue };
                        let cmd = match op {
                            Op::Join(_) => VoiceCommand::Join { muted: false, deafened: false },
                            Op::Mute(_, m) => VoiceCommand::SetState { muted: m, deafened: false },
                            _ => VoiceCommand::Leave,
                        };
                        let _ = lobby.voice_rest(&people[i].id, c.session, c.id, cmd, now);
                    }
                    Op::MediaConnected(i) | Op::Speaking(i, _) => {
                        if let Some(vsid) = vsids.get(&i) {
                            let kind = match op {
                                Op::Speaking(_, s) => SfuEventKind::Speaking(s),
                                _ => SfuEventKind::Connected,
                            };
                            let ev = SfuEvent { user: people[i].id.clone(), vsid: *vsid, kind };
                            lobby.on_sfu_event(ev, now);
                        }
                    }
                    Op::Message(i) => {
                        let seq = i64::try_from(next_conn).unwrap() + 10;
                        lobby.broadcast_chat_event(chat_ev(seq, &people[i]));
                    }
                }
                while let Some(cmd) = sfu.try_recv() {
                    if let SfuCmd { user, vsid, op: SfuOp::Join { .. } } = cmd {
                        let i = people.iter().position(|p| p.id == user).unwrap();
                        vsids.insert(i, vsid);
                    }
                }
                fold(&mut view, watch.events());
            }
            let mut late = connect(&lobby, &fresh.id, 9999, 4096);
            fold(&mut view, watch.events());
            let mut truth = BTreeMap::new();
            fold(&mut truth, late.events());
            prop_assert_eq!(view, truth);
        }
    }
}

#[test]
fn register_tops_up_overlapping_events_for_delta_and_signals_reset() {
    let alice = profile("alice");
    let bob = profile("bob");
    let (lobby, _sfu) = test_lobby(&[alice.clone(), bob.clone()]);

    // `test_lobby` seeds cursor = 7. Event 8 happens before DB read; event 9 happens between DB
    // read (cursor 8) and register_sse().
    let ev1 = SequencedEvent {
        cursor: 8,
        event: ChatEvent::Deleted {
            message_id: MessageId::new(1).unwrap(),
        },
    };
    let ev2 = SequencedEvent {
        cursor: 9,
        event: ChatEvent::Deleted {
            message_id: MessageId::new(2).unwrap(),
        },
    };
    lobby.broadcast_chat_event(ev1.clone());
    lobby.broadcast_chat_event(ev2.clone());

    let register_with = |user: &UserId, id: u64, sync: SyncRead| -> SseRegistered {
        let (tx, _rx) = mpsc::channel(16);
        let kick = Kick::child_of(&CancellationToken::new());
        let ephemeral = SseEphemeralQueue::new(EPHEMERAL_QUEUE_FRAMES, EPHEMERAL_MAX_AGE);
        let heartbeat = Arc::new(SseHeartbeat::new(Instant::now(), UnixMs(i64::MAX)));
        lobby
            .register_sse(
                user,
                SseConn {
                    id: ConnId(id),
                    session: SessionId(id),
                    tx,
                    ephemeral,
                    heartbeat,
                    kick,
                    auth_epoch: lobby.auth_epoch(),
                },
                Presence::Online,
                sync,
                10_000,
            )
            .unwrap()
    };

    // Delta read at cursor 8: event 9 is appended into direct replay and ready reports through 9.
    let reg = register_with(
        &alice.id,
        1,
        SyncRead {
            cursor: 8,
            sync: SyncMode::Delta { events: vec![ev1] },
        },
    );
    let Some(SseEvent::Ready(r)) = SseEvent::decode(reg.ready.event, &reg.ready.data).unwrap()
    else {
        panic!("expected ready");
    };
    assert_eq!(r.cursor.get(), 9);
    assert_eq!(
        r.sync,
        WireReadySync::Delta {
            through: ChatCursor::new(9),
        }
    );
    let cursors: Vec<u64> = reg.replay.iter().map(|f| f.chat_cursor.unwrap()).collect();
    assert_eq!(cursors, [8, 9]);

    // Reset read at cursor 8: ready reports `reset` with cursor 9 and no direct replay.
    let reg = register_with(
        &bob.id,
        2,
        SyncRead {
            cursor: 8,
            sync: SyncMode::Reset,
        },
    );
    let Some(SseEvent::Ready(r)) = SseEvent::decode(reg.ready.event, &reg.ready.data).unwrap()
    else {
        panic!("expected ready");
    };
    assert_eq!(r.cursor.get(), 9);
    assert_eq!(r.sync, WireReadySync::Reset);
    assert!(reg.replay.is_empty());
}

#[test]
fn register_rejects_stale_sync_after_recent_events_overflow_and_scrubs_deleted_text() {
    let alice = profile("alice");
    let bob = profile("bob");
    let (lobby, _inbox) = test_lobby(&[alice.clone(), bob.clone()]);

    let mk_created = |cursor: u64, id: i64, content: &str| SequencedEvent {
        cursor,
        event: ChatEvent::Created {
            message: Box::new(Message {
                id: MessageId::new(id).unwrap(),
                author: AuthorRef {
                    id: alice.id.clone(),
                    username: "alice".into(),
                    avatar: None,
                    deactivated: false,
                },
                content: content.into(),
                attachments: Vec::new(),
                reply_to: None,
                reactions: Vec::new(),
                nonce: format!("nonce-00000000000000{cursor}"),
                created_at: UnixMs(cursor as i64 * 1000),
                edited_at: None,
            }),
        },
    };

    // Broadcast a message at cursor 8, then delete it at cursor 9: recent_events must scrub the
    // deleted Created text so a registering client topping up from cursor 7 never receives it.
    lobby.broadcast_chat_event(mk_created(8, 1, "secret deleted text"));
    lobby.broadcast_chat_event(SequencedEvent {
        cursor: 9,
        event: ChatEvent::Deleted {
            message_id: MessageId::new(1).unwrap(),
        },
    });
    let (tx, _rx) = mpsc::channel(64);
    let root = CancellationToken::new();
    let reg = lobby
        .register_sse(
            &alice.id,
            SseConn {
                id: ConnId(1),
                session: SessionId(1),
                tx,
                ephemeral: SseEphemeralQueue::new(EPHEMERAL_QUEUE_FRAMES, EPHEMERAL_MAX_AGE),
                heartbeat: Arc::new(SseHeartbeat::new(Instant::now(), UnixMs(i64::MAX))),
                kick: Kick::child_of(&root),
                auth_epoch: lobby.auth_epoch(),
            },
            Presence::Online,
            SyncRead {
                cursor: 7,
                sync: SyncMode::Delta { events: Vec::new() },
            },
            10_000,
        )
        .unwrap();
    for frame in std::iter::once(&reg.ready).chain(reg.replay.iter()) {
        assert!(
            !frame.data.contains("secret deleted text"),
            "deleted text leaked through recent_events top-up: {}",
            frame.data
        );
    }

    // Overflow recent_events (> RECENT_EVENTS_MAX = 512) so cursor 9 is evicted; registering with
    // a stale sync at cursor 9 must return RegisterError::SyncStale instead of silently gapping.
    for i in 10u64..=550 {
        lobby.broadcast_chat_event(mk_created(i, i as i64, "flood"));
    }
    let (tx, _rx) = mpsc::channel(64);
    let res = lobby.register_sse(
        &bob.id,
        SseConn {
            id: ConnId(2),
            session: SessionId(2),
            tx,
            ephemeral: SseEphemeralQueue::new(EPHEMERAL_QUEUE_FRAMES, EPHEMERAL_MAX_AGE),
            heartbeat: Arc::new(SseHeartbeat::new(Instant::now(), UnixMs(i64::MAX))),
            kick: Kick::child_of(&root),
            auth_epoch: lobby.auth_epoch(),
        },
        Presence::Online,
        SyncRead {
            cursor: 9,
            sync: SyncMode::Delta { events: Vec::new() },
        },
        10_000,
    );
    assert!(matches!(res, Err(RegisterError::SyncStale)));
}
