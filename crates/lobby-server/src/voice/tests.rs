//! The voice machine's table (one test per transition) and proptest invariants over random input
//! sequences.

use lobby_protocol::{RtcTrack, TrackPurpose};
use proptest::prelude::*;

use super::*;

fn user(n: u8) -> UserId {
    format!("usr_{:024x}", u128::from(n) + 1).parse().unwrap()
}

fn caps(n: u32) -> VoiceConfig {
    VoiceConfig {
        max_participants: n,
        max_sharers: 4,
    }
}

fn exec(
    m: &mut VoiceMachine,
    u: &UserId,
    conn: u64,
    cmd: VoiceCommand,
    now: Instant,
) -> (Result<VoiceOutcome, VoiceRefusal>, Vec<VoiceEffect>) {
    let mut fx = Vec::new();
    let res = m.exec_command(u.clone(), ConnId(conn), cmd, now, &mut fx);
    (res, fx)
}

fn join() -> VoiceCommand {
    VoiceCommand::Join {
        muted: false,
        deafened: false,
    }
}

fn vsid(n: u64) -> VoiceSessionId {
    VoiceSessionId::new(n).unwrap()
}

fn notices(fx: &[VoiceEffect]) -> Vec<&VoiceNotice> {
    fx.iter()
        .filter_map(|e| match e {
            VoiceEffect::ToConn { notice, .. } => Some(notice),
            _ => None,
        })
        .collect()
}

fn sfu_cmds(fx: &[VoiceEffect]) -> Vec<&SfuCmd> {
    fx.iter()
        .filter_map(|e| match e {
            VoiceEffect::Sfu(c) => Some(c),
            _ => None,
        })
        .collect()
}

fn sfu_event(u: &UserId, vsid: VoiceSessionId, kind: SfuEventKind) -> VoiceInput {
    VoiceInput::Sfu(SfuEvent {
        user: u.clone(),
        vsid,
        kind,
    })
}

fn sfu_cmd(u: &UserId, vsid: VoiceSessionId, op: SfuOp) -> SfuCmd {
    SfuCmd {
        user: u.clone(),
        vsid,
        op,
    }
}

fn active(m: &mut VoiceMachine, u: &UserId, now: Instant) -> VoiceSessionId {
    let (res, fx) = exec(m, u, 1, join(), now);
    res.unwrap();
    let SfuCmd {
        vsid,
        op: SfuOp::Join { .. },
        ..
    } = *sfu_cmds(&fx)[0]
    else {
        panic!("{fx:?}")
    };
    m.step(sfu_event(u, vsid, SfuEventKind::Connected), now);
    vsid
}

fn offer(u: &UserId, vsid: VoiceSessionId, rev: u32) -> VoiceInput {
    let kind = SfuEventKind::Offer {
        rev,
        sdp: Sdp::new("v=0"),
        tracks: vec![RtcTrack {
            mid: "0".into(),
            user_id: u.clone(),
            purpose: TrackPurpose::VoiceAudio,
        }],
    };
    sfu_event(u, vsid, kind)
}

#[test]
fn join_returns_a_new_session_and_asks_the_sfu() {
    let mut m = VoiceMachine::new(caps(25));
    let a = user(1);
    let now = Instant::now();
    let (res, fx) = exec(
        &mut m,
        &a,
        1,
        VoiceCommand::Join {
            muted: false,
            deafened: true,
        },
        now,
    );
    assert_eq!(
        res,
        Ok(VoiceOutcome::Joined {
            voice_session_id: vsid(1),
            muted: true,
            deafened: true,
        })
    );
    assert!(matches!(&fx[0], VoiceEffect::MemberChanged(u) if *u == a));
    assert_eq!(
        sfu_cmds(&fx),
        [&sfu_cmd(&a, vsid(1), SfuOp::Join { muted: true })]
    );
    // Deafened ⇒ Muted, and joining until the SFU reports Connected.
    assert_eq!(
        m.view(&a),
        Some(VoiceState {
            joining: true,
            muted: true,
            deafened: true,
            speaking: false,
            screen_share: None,
        })
    );
    assert_eq!(m.next_deadline(), Some(now + JOIN_WATCHDOG));
}

#[test]
fn joining_from_another_connection_moves_voice_even_at_capacity() {
    let mut m = VoiceMachine::new(caps(1));
    let a = user(1);
    let now = Instant::now();
    let v1 = active(&mut m, &a, now);

    // Same connection joining again is still refused.
    let (dup, _) = exec(&mut m, &a, 1, join(), now);
    assert_eq!(dup, Err(VoiceRefusal::AlreadyInVoice));

    // A second connection of the same Member moves Voice cleanly even when max_participants == 1.
    let (res, fx) = exec(&mut m, &a, 2, join(), now);
    assert_eq!(
        res,
        Ok(VoiceOutcome::Joined {
            voice_session_id: vsid(2),
            muted: false,
            deafened: false,
        })
    );
    assert!(
        fx.iter().any(|e| matches!(
            e,
            VoiceEffect::ToConn {
                conn: ConnId(1),
                notice: VoiceNotice::VoiceEnded(ended),
                ..
            } if ended.voice_session_id == v1 && ended.reason == VoiceEndReason::Replaced
        )),
        "previous device got voice_ended(replaced): {fx:?}"
    );
    assert_eq!(
        sfu_cmds(&fx),
        [
            &sfu_cmd(&a, v1, SfuOp::Leave),
            &sfu_cmd(&a, vsid(2), SfuOp::Join { muted: false }),
        ]
    );
    assert_eq!(m.participants(), 1);
}

#[test]
fn answers_must_match_the_session_and_the_outstanding_rev() {
    let mut m = VoiceMachine::new(caps(25));
    let a = user(1);
    let now = Instant::now();
    let _ = exec(&mut m, &a, 1, join(), now);
    let answer = |v, rev| VoiceCommand::Answer {
        vsid: vsid(v),
        rev,
        sdp: Sdp::new("v=0"),
    };
    let (res, _) = exec(&mut m, &a, 1, answer(1, 1), now);
    assert_eq!(res, Err(VoiceRefusal::StaleAnswer));
    m.step(offer(&a, vsid(1), 1), now);
    for (v, rev) in [(2, 1), (1, 2)] {
        let (res, _) = exec(&mut m, &a, 1, answer(v, rev), now);
        assert_eq!(res, Err(VoiceRefusal::StaleAnswer), "vsid {v} rev {rev}");
    }
    let (res, fx) = exec(&mut m, &a, 1, answer(1, 1), now);
    assert_eq!(res, Ok(VoiceOutcome::Empty));
    assert!(matches!(
        sfu_cmds(&fx)[..],
        [SfuCmd {
            op: SfuOp::Answer { rev: 1, .. },
            ..
        }]
    ));
    let fx = m.step(sfu_event(&a, vsid(1), SfuEventKind::AnswerApplied), now);
    assert!(fx.is_empty());
}

#[test]
fn a_restart_is_for_the_owners_current_active_session_only() {
    let mut m = VoiceMachine::new(caps(25));
    let a = user(1);
    let now = Instant::now();
    let restart = |v| VoiceCommand::Restart { vsid: vsid(v) };
    let (res, _) = exec(&mut m, &a, 1, restart(1), now);
    assert_eq!(res, Err(VoiceRefusal::RestartInvalid), "not in Voice");
    let _ = exec(&mut m, &a, 1, join(), now);
    let (res, _) = exec(&mut m, &a, 1, restart(1), now);
    assert_eq!(res, Err(VoiceRefusal::RestartInvalid), "still Joining");
    m.step(sfu_event(&a, vsid(1), SfuEventKind::Connected), now);
    for (conn, v, why) in [(1, 2, "another session"), (2, 1, "another connection")] {
        let (res, fx) = exec(&mut m, &a, conn, restart(v), now);
        assert_eq!(res, Err(VoiceRefusal::RestartInvalid), "{why}");
        assert!(sfu_cmds(&fx).is_empty(), "{why}");
    }
    let (res, fx) = exec(&mut m, &a, 1, restart(1), now);
    assert_eq!(res, Ok(VoiceOutcome::Empty));
    assert_eq!(sfu_cmds(&fx), [&sfu_cmd(&a, vsid(1), SfuOp::Restart)]);
}

#[test]
fn conn_gone_ends_only_the_owning_connections_session() {
    let mut m = VoiceMachine::new(caps(25));
    let a = user(1);
    let now = Instant::now();
    active(&mut m, &a, now);
    // The cleanup of another connection never ends this session.
    let fx = m.step(
        VoiceInput::ConnGone {
            user: a.clone(),
            conn: ConnId(2),
            reason: VoiceEndReason::ConnectionLost,
        },
        now,
    );
    assert!(fx.is_empty());
    let fx = m.step(
        VoiceInput::ConnGone {
            user: a.clone(),
            conn: ConnId(1),
            reason: VoiceEndReason::Replaced,
        },
        now,
    );
    assert!(matches!(
        fx.last(),
        Some(VoiceEffect::ToConn { conn: ConnId(1), notice: VoiceNotice::VoiceEnded(v), .. })
            if v.reason == VoiceEndReason::Replaced
    ));
    assert_eq!(m.view(&a), None);
}

#[test]
fn the_fifth_unmute_within_5_s_starts_a_10_s_cooldown_that_outlives_the_session() {
    let a = user(1);
    let t0 = Instant::now();
    let mut m = VoiceMachine::new(caps(25));
    active(&mut m, &a, t0);
    let set = |muted| VoiceCommand::SetState {
        muted,
        deafened: false,
    };
    let ms = Duration::from_millis;
    for i in 0..10 {
        assert!(exec(&mut m, &a, 1, set(false), t0 + ms(i)).0.is_ok());
    }
    for i in 0..4 {
        let at = t0 + ms(100 + i * 200);
        assert!(exec(&mut m, &a, 1, set(true), at).0.is_ok());
        assert!(exec(&mut m, &a, 1, set(false), at).0.is_ok(), "unmute {i}");
    }
    let fifth = t0 + ms(1000);
    assert!(exec(&mut m, &a, 1, set(true), fifth).0.is_ok());
    let (res, fx) = exec(&mut m, &a, 1, set(false), fifth);
    assert_eq!(
        res,
        Err(VoiceRefusal::UnmuteCooldown(fifth + UNMUTE_COOLDOWN))
    );
    assert!(
        m.view(&a).unwrap().muted,
        "the refused unmute changed nothing"
    );
    assert!(sfu_cmds(&fx).is_empty(), "nothing reached the SFU queue");
    let _ = exec(&mut m, &a, 1, VoiceCommand::Leave, fifth);
    active(&mut m, &a, fifth);
    let _ = exec(&mut m, &a, 1, set(true), fifth + ms(1));
    let (res, _) = exec(&mut m, &a, 1, set(false), fifth + ms(9_999));
    assert_eq!(
        res,
        Err(VoiceRefusal::UnmuteCooldown(fifth + UNMUTE_COOLDOWN))
    );
    let (res, _) = exec(&mut m, &a, 1, set(false), fifth + ms(10_000));
    assert!(res.is_ok());
    assert!(!m.view(&a).unwrap().muted);
}

#[test]
fn the_sixth_join_within_15_s_starts_a_15_s_cooldown() {
    let (a, b) = (user(1), user(2));
    let t0 = Instant::now();
    let mut m = VoiceMachine::new(caps(25));
    let ms = Duration::from_millis;
    for i in 0..5 {
        let at = t0 + ms(i * 100);
        assert!(exec(&mut m, &a, 1, join(), at).0.is_ok(), "join {i}");
        let _ = exec(&mut m, &a, 1, VoiceCommand::Leave, at);
    }
    let (res, fx) = exec(&mut m, &a, 1, join(), t0 + ms(1_000));
    let ends = t0 + ms(1_000) + JOIN_COOLDOWN;
    assert_eq!(res, Err(VoiceRefusal::JoinCooldown(ends)));
    assert!(fx.is_empty(), "no session, no SFU command");
    assert_eq!(m.view(&a), None);
    assert!(
        exec(&mut m, &b, 1, join(), t0 + ms(1_000)).0.is_ok(),
        "another Member joins freely"
    );
    let (res, _) = exec(&mut m, &a, 1, join(), t0 + ms(15_999));
    assert_eq!(res, Err(VoiceRefusal::JoinCooldown(ends)));
    let (res, _) = exec(&mut m, &a, 1, join(), t0 + ms(16_000));
    assert!(res.is_ok());
    assert!(m.view(&a).is_some());
}

/// A Join that arrives while In Voice is an attempt too.
#[test]
fn a_refused_join_in_a_session_counts_toward_the_cooldown() {
    let a = user(1);
    let t0 = Instant::now();
    let mut m = VoiceMachine::new(caps(25));
    let _ = exec(&mut m, &a, 1, join(), t0);
    assert_eq!(
        exec(&mut m, &a, 1, join(), t0).0,
        Err(VoiceRefusal::AlreadyInVoice)
    );
    for _ in 3..JOIN_LIMIT {
        assert_eq!(
            exec(&mut m, &a, 1, join(), t0).0,
            Err(VoiceRefusal::AlreadyInVoice)
        );
    }
    assert_eq!(
        exec(&mut m, &a, 1, join(), t0).0,
        Err(VoiceRefusal::JoinCooldown(t0 + JOIN_COOLDOWN))
    );
}

fn video_started(u: &UserId, v: VoiceSessionId) -> VoiceInput {
    sfu_event(u, v, SfuEventKind::ShareVideoStarted)
}

fn share_start() -> VoiceCommand {
    VoiceCommand::ShareStart(ShareStart {
        audio: false,
        quality: Quality::UpTo2160,
    })
}

fn watch(sharer: &UserId) -> VoiceCommand {
    VoiceCommand::Watch {
        sharer: sharer.clone(),
    }
}

fn changed(fx: &[VoiceEffect], u: &UserId) -> bool {
    fx.iter()
        .any(|e| matches!(e, VoiceEffect::MemberChanged(m) if m == u))
}

#[test]
fn watch_needs_a_streaming_share_of_someone_else() {
    let mut m = VoiceMachine::new(caps(25));
    let (a, b, c) = (user(1), user(2), user(3));
    let now = Instant::now();
    assert_eq!(
        exec(&mut m, &b, 1, watch(&a), now).0,
        Err(VoiceRefusal::NotInVoice)
    );
    let va = active(&mut m, &a, now);
    let vb = active(&mut m, &b, now);
    assert_eq!(
        exec(&mut m, &b, 1, watch(&a), now).0,
        Err(VoiceRefusal::ShareNotAvailable),
        "not sharing"
    );
    let _ = exec(&mut m, &a, 1, share_start(), now);
    assert_eq!(
        exec(&mut m, &b, 1, watch(&a), now).0,
        Err(VoiceRefusal::ShareNotAvailable),
        "Pending"
    );
    m.step(video_started(&a, va), now);
    assert_eq!(
        exec(&mut m, &a, 1, watch(&a), now).0,
        Err(VoiceRefusal::WatchSelf),
        "self"
    );
    let (res, fx) = exec(&mut m, &b, 1, watch(&a), now);
    assert_eq!(res, Ok(VoiceOutcome::Empty));
    assert_eq!(
        sfu_cmds(&fx),
        [&sfu_cmd(&b, vb, SfuOp::Watch { sharer: a.clone() })]
    );
    assert_eq!(m.watching(&b), Some(&a));
    assert_eq!(
        exec(&mut m, &b, 1, watch(&c), now).0,
        Err(VoiceRefusal::ShareNotAvailable)
    );
    assert_eq!(
        m.watching(&b),
        Some(&a),
        "a refused Watch keeps the old one"
    );
    let (res, fx) = exec(&mut m, &b, 1, VoiceCommand::Unwatch, now);
    assert_eq!(res, Ok(VoiceOutcome::Empty));
    assert_eq!(sfu_cmds(&fx).len(), 1);
    let (res, fx) = exec(&mut m, &b, 1, VoiceCommand::Unwatch, now);
    assert_eq!(res, Ok(VoiceOutcome::Empty));
    assert!(sfu_cmds(&fx).is_empty());
    assert_eq!(m.watching(&b), None);
}

#[test]
fn stopping_a_share_or_leaving_voice_ends_it_for_every_viewer() {
    let mut m = VoiceMachine::new(caps(25));
    let (a, b) = (user(1), user(2));
    let now = Instant::now();
    let va = active(&mut m, &a, now);
    active(&mut m, &b, now);
    let _ = exec(&mut m, &a, 1, share_start(), now);
    m.step(video_started(&a, va), now);
    let _ = exec(&mut m, &b, 1, watch(&a), now);
    let (res, fx) = exec(&mut m, &a, 1, VoiceCommand::ShareStop, now);
    assert_eq!(res, Ok(VoiceOutcome::Empty));
    assert!(changed(&fx, &a), "everyone sees the share end");
    assert_eq!(sfu_cmds(&fx), [&sfu_cmd(&a, va, SfuOp::StopShare)]);
    assert_eq!(m.view(&a).unwrap().screen_share, None);
    assert_eq!(m.watching(&b), None);
    let (res, fx) = exec(&mut m, &a, 1, VoiceCommand::ShareStop, now);
    assert_eq!(res, Ok(VoiceOutcome::Empty));
    assert!(sfu_cmds(&fx).is_empty());
    let _ = exec(&mut m, &a, 1, share_start(), now);
    m.step(video_started(&a, va), now);
    let _ = exec(&mut m, &b, 1, watch(&a), now);
    let (_, fx) = exec(&mut m, &a, 1, VoiceCommand::Leave, now);
    assert_eq!(sfu_cmds(&fx), [&sfu_cmd(&a, va, SfuOp::Leave)]);
    assert_eq!(m.watching(&b), None);
    assert_eq!(m.view(&a), None);
}

#[test]
fn a_share_still_pending_at_its_watchdog_ends_the_session_and_frees_the_slot() {
    let mut m = VoiceMachine::new(caps(25));
    let (a, b) = (user(1), user(2));
    let now = Instant::now();
    let va = active(&mut m, &a, now);
    let vb = active(&mut m, &b, now);
    assert_eq!(m.next_deadline(), None);
    let _ = exec(&mut m, &a, 1, share_start(), now);
    let _ = exec(&mut m, &b, 1, share_start(), now);
    m.step(video_started(&b, vb), now);
    assert_eq!(m.sharers(), 2);
    assert_eq!(m.next_deadline(), Some(now + SHARE_WATCHDOG));

    let fx = m.step(
        VoiceInput::Tick,
        now + SHARE_WATCHDOG - Duration::from_secs(1),
    );
    assert!(fx.is_empty());
    let fx = m.step(VoiceInput::Tick, now + SHARE_WATCHDOG);
    assert_eq!(sfu_cmds(&fx), [&sfu_cmd(&a, va, SfuOp::Leave)]);
    assert!(
        notices(&fx).iter().any(|n| matches!(
            n,
            VoiceNotice::VoiceEnded(e) if e.reason == VoiceEndReason::Timeout
        )),
        "{fx:?}"
    );
    assert_eq!(m.view(&a), None);
    assert_eq!(m.sharers(), 1, "only the share that streams is left");
    assert_eq!(m.next_deadline(), None);
}

fn source(width: u32, height: u32) -> SourceSize {
    SourceSize {
        width: width.try_into().unwrap(),
        height: height.try_into().unwrap(),
    }
}

fn share_source(size: SourceSize) -> VoiceCommand {
    VoiceCommand::ShareUpdate {
        audio: None,
        source: Some(size),
        drawing: None,
    }
}

fn drawing(on: bool) -> VoiceCommand {
    VoiceCommand::ShareUpdate {
        audio: None,
        source: None,
        drawing: Some(on),
    }
}

#[test]
fn every_share_start_gets_a_new_id_and_a_source_report_shows_in_the_entity() {
    let mut m = VoiceMachine::new(caps(25));
    let a = user(1);
    let now = Instant::now();
    let va = active(&mut m, &a, now);
    let entity = |m: &VoiceMachine| m.view(&a).unwrap().screen_share;

    let _ = exec(&mut m, &a, 1, share_start(), now);
    let _ = exec(&mut m, &a, 1, share_start(), now);
    let (res, fx) = exec(&mut m, &a, 1, share_source(source(1920, 1080)), now);
    assert_eq!(res, Ok(VoiceOutcome::Empty));
    assert!(!changed(&fx, &a), "Pending shares stay private: {fx:?}");
    assert!(
        sfu_cmds(&fx).iter().any(|c| c.op
            == SfuOp::ShareSource {
                size: source(1920, 1080)
            }),
        "the SFU hears the size it sends at: {fx:?}"
    );
    m.step(video_started(&a, va), now);
    let first = entity(&m).unwrap();
    assert_eq!(first.source, Some(source(1920, 1080)));
    assert_eq!(first.drawing, None);

    let (res, fx) = exec(&mut m, &a, 1, share_source(source(1280, 720)), now);
    assert_eq!(res, Ok(VoiceOutcome::Empty));
    assert!(changed(&fx, &a), "a new size is announced");
    assert_eq!(entity(&m).unwrap().source, Some(source(1280, 720)));
    assert_eq!(entity(&m).unwrap().share_id, first.share_id);
    let (res, fx) = exec(&mut m, &a, 1, share_source(source(1280, 720)), now);
    assert_eq!(res, Ok(VoiceOutcome::Empty));
    assert!(fx.is_empty(), "the same size is not");

    let _ = exec(&mut m, &a, 1, VoiceCommand::ShareStop, now);
    assert_eq!(
        exec(&mut m, &a, 1, share_source(source(800, 600)), now).0,
        Err(VoiceRefusal::ShareNotAvailable),
        "no share to apply it to"
    );
    let _ = exec(&mut m, &a, 1, share_start(), now);
    m.step(video_started(&a, va), now);
    let second = entity(&m).unwrap();
    assert_ne!(second.share_id, first.share_id);
    assert_eq!(second.source, None, "the new share has reported nothing");
}

fn sfu_drawing_ops(fx: &[VoiceEffect]) -> Vec<Option<(ShareId, DrawingEpoch)>> {
    fx.iter()
        .filter_map(|e| match e {
            VoiceEffect::Sfu(SfuCmd {
                op: SfuOp::SetDrawing { active },
                ..
            }) => Some(*active),
            _ => None,
        })
        .collect()
}

/// A (Sharer) shares and B watches; C is In Voice but watches nothing; D never joined.
struct Board {
    m: VoiceMachine,
    now: Instant,
    a: UserId,
    b: UserId,
    d: UserId,
}

impl Board {
    fn new() -> Self {
        let mut m = VoiceMachine::new(caps(25));
        let (a, b, c, d) = (user(1), user(2), user(3), user(4));
        let now = Instant::now();
        let va = active(&mut m, &a, now);
        active(&mut m, &b, now);
        active(&mut m, &c, now);
        let _ = exec(&mut m, &a, 1, share_start(), now);
        m.step(video_started(&a, va), now);
        let _ = exec(&mut m, &b, 1, watch(&a), now);
        Board { m, now, a, b, d }
    }

    fn share(&self) -> ScreenShare {
        self.m.view(&self.a).unwrap().screen_share.unwrap()
    }

    fn set_drawing(&mut self, on: bool) -> (Result<VoiceOutcome, VoiceRefusal>, Vec<VoiceEffect>) {
        exec(&mut self.m, &self.a, 1, drawing(on), self.now)
    }

    fn epoch(&mut self) -> DrawingEpoch {
        self.set_drawing(true).0.unwrap();
        self.share().drawing.expect("drawing is on")
    }
}

#[test]
fn drawing_toggles_and_source_changes_advance_epoch_and_sync_sfu() {
    let mut t = Board::new();
    let a = t.a.clone();

    let (res, fx) = t.set_drawing(true);
    res.unwrap();
    let first = t.share().drawing.expect("drawing is on");
    assert!(changed(&fx, &a));
    assert_eq!(sfu_drawing_ops(&fx), [Some((t.share().share_id, first))]);

    let (res, fx) = t.set_drawing(false);
    res.unwrap();
    assert!(changed(&fx, &a), "viewers learn drawing went off");
    assert_eq!(t.share().drawing, None);
    assert_eq!(sfu_drawing_ops(&fx), [None]);

    let second = t.epoch();
    assert_ne!(second, first, "off and on advances the epoch");
    let (res, fx) = t.set_drawing(true);
    res.unwrap();
    assert!(!changed(&fx, &a), "drawing was already on");
    assert!(sfu_drawing_ops(&fx).is_empty());
    assert_eq!(t.share().drawing, Some(second), "and the epoch stays");

    let (res, fx) = exec(&mut t.m, &a, 1, share_source(source(1920, 1080)), t.now);
    res.unwrap();
    assert!(changed(&fx, &a));
    let third = t.share().drawing.expect("still on");
    assert_ne!(third, second, "a new source size advances the epoch");
    assert_eq!(sfu_drawing_ops(&fx), [Some((t.share().share_id, third))]);

    let old_id = t.share().share_id;
    let _ = exec(&mut t.m, &a, 1, VoiceCommand::ShareStop, t.now);
    let _ = exec(&mut t.m, &a, 1, share_start(), t.now);
    // Turning drawing on before video arrives syncs once video starts.
    let (res, fx) = t.set_drawing(true);
    res.unwrap();
    assert!(
        sfu_drawing_ops(&fx).is_empty(),
        "pending share does not sync yet"
    );
    let fx = t.m.step(video_started(&a, vsid(1)), t.now);
    let fresh = t.share();
    assert_ne!(fresh.share_id, old_id);
    assert_eq!(
        sfu_drawing_ops(&fx),
        [Some((fresh.share_id, fresh.drawing.unwrap()))]
    );
}

#[test]
fn only_the_sharer_sets_drawing() {
    let mut t = Board::new();
    let (b, d) = (t.b.clone(), t.d.clone());
    assert_eq!(
        exec(&mut t.m, &b, 1, drawing(true), t.now).0,
        Err(VoiceRefusal::ShareNotAvailable),
        "no share of their own"
    );
    assert_eq!(
        exec(&mut t.m, &d, 1, drawing(true), t.now).0,
        Err(VoiceRefusal::NotInVoice)
    );
    assert_eq!(t.share().drawing, None);
    assert_eq!(t.set_drawing(true).0, Ok(VoiceOutcome::Empty));
}

#[derive(Debug, Clone)]
enum Op {
    Join(u8, u64, bool, bool),
    Leave(u8, u64),
    Set(u8, u64, bool, bool),
    Speak(u8, u64, bool),
    Answer(u8, u64, u64, u32),
    Offer(u8, u64, u32),
    Connected(u8, u64),
    Lost(u8, u64),
    Failed(u8, u64, bool),
    Gone(u8, u64),
    Tick(u64),
    ShareStart(u8, u64),
    ShareStop(u8, u64),
    VideoStarted(u8, u64),
    Watch(u8, u64, u8),
    Unwatch(u8, u64),
    Restart(u8, u64, u64),
}

fn op() -> impl Strategy<Value = Op> {
    let u = 0u8..3;
    let c = 1u64..3;
    let v = 1u64..6;
    prop_oneof![
        (u.clone(), c.clone(), any::<bool>(), any::<bool>())
            .prop_map(|(u, c, m, d)| Op::Join(u, c, m, d)),
        (u.clone(), c.clone()).prop_map(|(u, c)| Op::Leave(u, c)),
        (u.clone(), c.clone(), any::<bool>(), any::<bool>())
            .prop_map(|(u, c, m, d)| Op::Set(u, c, m, d)),
        (u.clone(), v.clone(), any::<bool>()).prop_map(|(u, v, s)| Op::Speak(u, v, s)),
        (u.clone(), c.clone(), v.clone(), 0u32..4).prop_map(|(u, c, v, r)| Op::Answer(u, c, v, r)),
        (u.clone(), v.clone(), 1u32..4).prop_map(|(u, v, r)| Op::Offer(u, v, r)),
        (u.clone(), v.clone()).prop_map(|(u, v)| Op::Connected(u, v)),
        (u.clone(), v.clone()).prop_map(|(u, v)| Op::Lost(u, v)),
        (u.clone(), v.clone(), any::<bool>()).prop_map(|(u, v, f)| Op::Failed(u, v, f)),
        (u.clone(), c.clone()).prop_map(|(u, c)| Op::Gone(u, c)),
        (0u64..20).prop_map(Op::Tick),
        (u.clone(), c.clone()).prop_map(|(u, c)| Op::ShareStart(u, c)),
        (u.clone(), c.clone()).prop_map(|(u, c)| Op::ShareStop(u, c)),
        (u.clone(), v.clone()).prop_map(|(u, v)| Op::VideoStarted(u, v)),
        (u.clone(), c.clone(), 0u8..3).prop_map(|(u, c, s)| Op::Watch(u, c, s)),
        (u.clone(), c.clone()).prop_map(|(u, c)| Op::Unwatch(u, c)),
        (u, c, v).prop_map(|(u, c, v)| Op::Restart(u, c, v)),
    ]
}

fn apply_op(m: &mut VoiceMachine, op: &Op, now: Instant) -> Vec<VoiceEffect> {
    match *op {
        Op::Join(u, c, muted, deafened) => {
            exec(m, &user(u), c, VoiceCommand::Join { muted, deafened }, now).1
        }
        Op::Leave(u, c) => exec(m, &user(u), c, VoiceCommand::Leave, now).1,
        Op::Set(u, c, muted, deafened) => {
            exec(
                m,
                &user(u),
                c,
                VoiceCommand::SetState { muted, deafened },
                now,
            )
            .1
        }
        Op::Speak(u, v, s) => m.step(sfu_event(&user(u), vsid(v), SfuEventKind::Speaking(s)), now),
        Op::Answer(u, c, v, rev) => {
            exec(
                m,
                &user(u),
                c,
                VoiceCommand::Answer {
                    vsid: vsid(v),
                    rev,
                    sdp: Sdp::new("v=0"),
                },
                now,
            )
            .1
        }
        Op::Offer(u, v, rev) => m.step(offer(&user(u), vsid(v), rev), now),
        Op::Connected(u, v) => m.step(sfu_event(&user(u), vsid(v), SfuEventKind::Connected), now),
        Op::Lost(u, v) => m.step(sfu_event(&user(u), vsid(v), SfuEventKind::Lost), now),
        Op::Failed(u, v, fatal) => m.step(
            sfu_event(&user(u), vsid(v), SfuEventKind::NegotiationFailed { fatal }),
            now,
        ),
        Op::Gone(u, c) => m.step(
            VoiceInput::ConnGone {
                user: user(u),
                conn: ConnId(c),
                reason: VoiceEndReason::ConnectionLost,
            },
            now,
        ),
        Op::Tick(_) => m.step(VoiceInput::Tick, now),
        Op::ShareStart(u, c) => exec(m, &user(u), c, share_start(), now).1,
        Op::ShareStop(u, c) => exec(m, &user(u), c, VoiceCommand::ShareStop, now).1,
        Op::VideoStarted(u, v) => m.step(video_started(&user(u), vsid(v)), now),
        Op::Watch(u, c, s) => exec(m, &user(u), c, watch(&user(s)), now).1,
        Op::Unwatch(u, c) => exec(m, &user(u), c, VoiceCommand::Unwatch, now).1,
        Op::Restart(u, c, v) => {
            exec(m, &user(u), c, VoiceCommand::Restart { vsid: vsid(v) }, now).1
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// Invariants: `voice` present iff a session; deafened ⇒ muted; speaking ⇒ Active ∧ ¬muted; SFU
    /// commands only for the current or a just-ended generation; participant and sharer caps hold.
    #[test]
    fn invariants_hold_over_any_input_sequence(ops in proptest::collection::vec(op(), 1..60)) {
        // Three users and caps below that, so both caps bind and the asserts below can fail.
        let mut m = VoiceMachine::new(VoiceConfig { max_participants: 2, max_sharers: 1 });
        let t0 = Instant::now();
        // Two Members start Active: random input rarely finds the Answer that activates a session.
        active(&mut m, &user(0), t0);
        active(&mut m, &user(1), t0);
        let mut elapsed = 0u64;
        for op in &ops {
            if let Op::Tick(secs) = *op {
                elapsed += secs;
            }
            let now = t0 + Duration::from_secs(elapsed);
            let before: HashMap<UserId, VoiceSessionId> =
                m.sessions.iter().map(|(u, s)| (u.clone(), s.id)).collect();
            let fx = apply_op(&mut m, op, now);
            for u in 0..3 {
                let u = user(u);
                let view = m.view(&u);
                prop_assert_eq!(view.is_some(), m.sessions.contains_key(&u));
                if let Some(v) = view {
                    prop_assert!(!v.deafened || v.muted, "deafened ⇒ muted: {:?}", v);
                    prop_assert!(!v.speaking || (!v.joining && !v.muted), "speaking: {:?}", v);
                    prop_assert!(v.screen_share.is_none() || !v.joining, "a share needs Active: {:?}", v);
                }
                if let Some(sharer) = m.watching(&u) {
                    prop_assert!(*sharer != u);
                    prop_assert!(m.view(sharer).is_some_and(|v| v.screen_share.is_some()), "{:?} watches a share that is not Streaming", u);
                }
            }
            for c in sfu_cmds(&fx) {
                let (u, v) = (&c.user, c.vsid);
                let current = m.sessions.get(u).map(|s| s.id);
                let previous = before.get(u).copied();
                let stale_offer_cleanup = c.op == SfuOp::Leave;
                prop_assert!(
                    current == Some(v) || previous == Some(v) || stale_offer_cleanup,
                    "{:?} for a generation that never existed", c
                );
                if c.op == SfuOp::Restart {
                    prop_assert!(
                        current == Some(v) && m.view(u).is_some_and(|s| !s.joining),
                        "{:?} for a session that is not the current Active one", c
                    );
                }
            }
            prop_assert!(m.participants() <= 2);
            prop_assert!(m.sharers() <= 1);
        }
    }
}
