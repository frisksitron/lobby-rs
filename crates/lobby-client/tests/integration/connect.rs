//! The connection lifecycle against `FakeLobby`: SSE close reasons, protocol mismatch,
//! forward-compatibility, event-before-response ordering, and stalled-stream AV detection.

use std::time::Duration;

use lobby_client::{
    ConnCommand, Intent, IssueKind, LiveEvent, LobbyInfoError, MediaConfig, MemoryTokenStore,
    Phase, VoicePhase,
    testing::{
        FakeBehavior, FakeLobby, Observed, fast_reconnects, frames, test_client, tokens_for_tests,
    },
};
use lobby_protocol::{
    PROTOCOL_VERSION, Presence, RtcOffer, Sdp, VoiceSessionId, generated::ClosedReason,
};

use crate::common::{Member, WAIT};

fn signed_in(fake: &FakeLobby) -> (MemoryTokenStore, lobby_client::Client) {
    let store = MemoryTokenStore::new();
    use lobby_client::TokenStore as _;
    store.save(&fake.origin(), &tokens_for_tests("t")).unwrap();
    let client = test_client(&store);
    (store, client)
}

#[tokio::test]
async fn shutting_down_closes_the_sse_stream() {
    let mut fake = FakeLobby::start(FakeBehavior::default()).await;
    let (_store, client) = signed_in(&fake);
    let mut s = Member::start(&client, &fake.origin());
    s.wait_connected().await;
    s.shutdown().await;
    let observed = tokio::time::timeout(WAIT, async {
        loop {
            if matches!(fake.next_observed().await, Observed::StreamClosed) {
                return;
            }
        }
    })
    .await;
    assert!(observed.is_ok(), "SSE stream closed on shutdown");
}

#[tokio::test]
async fn another_protocol_version_is_refused_at_lobby_info_and_at_ready() {
    let mut fake = FakeLobby::start(FakeBehavior {
        protocol_version: PROTOCOL_VERSION + 1,
        ..FakeBehavior::default()
    })
    .await;
    let (_store, client) = signed_in(&fake);
    let err = client
        .lobby_info(&fake.origin())
        .await
        .unwrap()
        .unwrap_err();
    assert_eq!(
        err,
        LobbyInfoError::ProtocolMismatch {
            server: PROTOCOL_VERSION + 1
        }
    );
    assert_eq!(fake.next_observed().await, Observed::LobbyInfoRequested);

    let mut s = Member::start(&client, &fake.origin());
    s.wait_phase(Phase::ProtocolMismatch).await;
    s.shutdown().await;
}

/// The SSE close-reason table as the client applies it.
#[tokio::test]
async fn each_close_reason_gets_its_reconnect() {
    // `slow_consumer`: immediate redial once, then backoff on the second quick close.
    let mut fake = FakeLobby::start(FakeBehavior {
        close_with: Some(ClosedReason::SlowConsumer),
        ..FakeBehavior::default()
    })
    .await;
    let (_store, client) = signed_in(&fake);
    let mut s = Member::start(&client, &fake.origin());
    // Wait for two rapid `Connected` observations (initial + 1 immediate redial), then backoff.
    let mut connects = 0;
    let saw_two = tokio::time::timeout(WAIT, async {
        while connects < 2 {
            if fake.next_observed().await == Observed::Connected {
                connects += 1;
            }
        }
    })
    .await;
    assert!(
        saw_two.is_ok(),
        "expected immediate redial after slow_consumer"
    );
    s.wait_until("the backoff after the second quick close", |st| {
        matches!(st.phase, Phase::Reconnecting { attempt: 1, .. })
    })
    .await;
    s.shutdown().await;

    // `going_away` and `heartbeat_timeout` on a short session: normal backoff from attempt 1.
    for reason in [ClosedReason::GoingAway, ClosedReason::HeartbeatTimeout] {
        let fake = FakeLobby::start(FakeBehavior {
            close_with: Some(reason),
            ..FakeBehavior::default()
        })
        .await;
        let (_store, client) = signed_in(&fake);
        let mut s = Member::start(&client, &fake.origin());
        s.wait_until(&format!("the backoff after {reason:?}"), |st| {
            matches!(st.phase, Phase::Reconnecting { attempt: 1, .. })
        })
        .await;
        let retry_in = s.state().phase.retry_in().unwrap();
        assert!(
            retry_in >= Duration::from_millis(1600) && retry_in <= Duration::from_millis(2400),
            "{reason:?}: 2 s ± 20 %, got {retry_in:?}"
        );
        s.shutdown().await;
    }

    // Pre-stream 400 once is retried; twice is this client's bug: Unavailable.
    let fake = FakeLobby::start(FakeBehavior {
        events_status: Some(400),
        ..FakeBehavior::default()
    })
    .await;
    let (_store, client) = signed_in(&fake);
    let mut s = Member::start(
        &client.with_reconnect_policy(fast_reconnects()),
        &fake.origin(),
    );
    s.wait_phase_within(Duration::from_secs(3), "Unavailable after 400 twice", |p| {
        matches!(p, Phase::Unavailable { .. })
    })
    .await;
    s.shutdown().await;
}

/// The Lobby never comes back: ten attempts on the tiers' delays, then Unavailable until
/// "Try now", which starts over.
#[tokio::test]
async fn ten_failed_attempts_give_up_until_retry_now() {
    let mut fake = FakeLobby::start(FakeBehavior {
        refuse_sse: true,
        ..FakeBehavior::default()
    })
    .await;
    let (_store, client) = signed_in(&fake);
    let mut s = Member::start(
        &client.with_reconnect_policy(fast_reconnects()),
        &fake.origin(),
    );
    s.wait_phase_within(Duration::from_secs(5), "Unavailable", |p| {
        matches!(p, Phase::Unavailable { .. })
    })
    .await;
    assert_eq!(s.state().phase, Phase::Unavailable { attempts: 10 });
    let refused = fake
        .observed_now()
        .into_iter()
        .filter(|o| *o == Observed::SseRefused)
        .count();
    assert_eq!(refused, 11, "the first connect and ten reconnect attempts");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(fake.observed_now().is_empty());
    s.retry_now().await;
    s.wait_until("a fresh start", |st| {
        matches!(st.phase, Phase::Connecting { attempt: 0 })
    })
    .await;
    s.wait_until("the backoff again", |st| {
        matches!(st.phase, Phase::Reconnecting { attempt: 1, .. })
    })
    .await;
    s.shutdown().await;
}

/// Forward compatibility: unknown SSE events, unknown JSON fields, unknown `ChatEvent.kind`
/// (which still advances `ChatCursor`), and unknown `ErrorCode` values are tolerated cleanly.
#[tokio::test]
async fn forward_compat_ignores_unknown_sse_events_fields_chat_kinds_and_error_codes() {
    let mut fake = FakeLobby::start(FakeBehavior {
        me: "alice".into(),
        members: vec![("bob".into(), Presence::Online)],
        hold_message_send: true,
        ..FakeBehavior::default()
    })
    .await;
    let (_store, client) = signed_in(&fake);
    let mut s = Member::start(&client, &fake.origin());
    s.wait_connected().await;

    // 1. Unknown SSE event name is ignored without disconnecting.
    fake.emit_raw_sse("event: future_feature\ndata: {\"hello\":\"world\"}\n\n");

    // 2. Unknown JSON field on a known SSE event (`member_upsert`) is ignored.
    let bob = frames::member("bob", Presence::Dnd);
    let mut bob_json = serde_json::to_value(&bob).unwrap();
    bob_json["futureField"] = serde_json::json!(12345);
    fake.emit_raw_sse(&format!(
        "event: member_upsert\ndata: {}\n\n",
        serde_json::json!({ "member": bob_json, "extraEnvelope": true })
    ));
    s.wait_until("member_upsert with unknown field applied", |st| {
        st.members
            .values()
            .any(|m| m.username.as_str() == "bob" && m.presence == Presence::Dnd)
    })
    .await;

    // 3. Unknown `ChatEvent.kind` does not fail decode AND still advances `cursor`.
    fake.emit_raw_sse(
        "event: chat\nid: lby_0123456789abcdef01234567:42\ndata: {\"cursor\":42,\"event\":{\"kind\":\"pinned\",\"messageId\":1}}\n\n",
    );
    s.wait_until("unknown ChatEvent kind advanced cursor", |st| {
        st.cursor == 42
    })
    .await;

    // 4. Unknown `ErrorCode` on a REST refusal decodes as `ErrorCode::Unknown` cleanly.
    s.act(Intent::Send("will get future error".into()))
        .await
        .unwrap();
    let sent = tokio::time::timeout(WAIT, async {
        loop {
            if let Some(cmd) = fake
                .sent()
                .into_iter()
                .find(|c| matches!(c, ConnCommand::MessageSend(_)))
            {
                return cmd;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(sent.is_ok(), "POST /messages reached FakeLobby");
    fake.reply_message_send(
        422,
        br#"{"error":{"code":"FUTURE_ERROR_CODE","message":"Something new happened"}}"#.to_vec(),
    );
    s.wait_until("unknown ErrorCode surfaced SendFailed", |st| {
        st.pending.is_empty()
    })
    .await;
    assert_eq!(s.state().phase, Phase::Connected);
    s.shutdown().await;
}

/// Ordering: SSE `rtc_offer` and `chat` events arriving before their REST HTTP responses still
/// reconcile cleanly without losing the offer or duplicating the message.
#[tokio::test]
async fn sse_events_arriving_before_rest_response_are_buffered_and_reconciled() {
    let mut fake = FakeLobby::start(FakeBehavior {
        me: "alice".into(),
        hold_voice_join: true,
        hold_message_send: true,
        ..FakeBehavior::default()
    })
    .await;
    let (_store, client) = signed_in(&fake);
    let mut s = Member::start(&client, &fake.origin());
    s.wait_connected().await;

    // 1. Send a message; deliver SSE `chat` BEFORE HTTP `201 Message` completes.
    s.act(Intent::Send("early chat".into())).await.unwrap();
    let nonce = tokio::time::timeout(WAIT, async {
        loop {
            for cmd in fake.sent() {
                if let ConnCommand::MessageSend(body) = cmd {
                    return body.nonce;
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("POST /messages observed");
    let chat_ev = frames::message(7, "alice", "early chat", nonce.as_str());
    let msg_json = match &chat_ev {
        LiveEvent::Chat(se) => match &se.event {
            lobby_protocol::ChatEvent::Created { message } => {
                serde_json::to_vec(&**message).unwrap()
            }
            _ => unreachable!(),
        },
        _ => unreachable!(),
    };
    fake.emit(chat_ev);
    s.wait_until("early SSE chat settled pending send", |st| {
        st.pending.is_empty() && st.chat.len() == 1
    })
    .await;
    fake.reply_message_send(201, msg_json);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(
        s.state().chat.len(),
        1,
        "no duplicate message after late 201"
    );

    // 2. Join Voice; deliver SSE `rtc_offer` BEFORE HTTP `200 VoiceJoined` completes.
    s.act(Intent::JoinVoice {
        media: Box::new(MediaConfig::fake()),
        volumes: Default::default(),
    })
    .await
    .unwrap();
    let joined_sent = tokio::time::timeout(WAIT, async {
        loop {
            if fake
                .sent()
                .into_iter()
                .any(|c| matches!(c, ConnCommand::VoiceJoin(_)))
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(joined_sent.is_ok(), "POST /voice observed");

    let vsid = VoiceSessionId::new(9).unwrap();
    // Push `rtc_offer` on SSE BEFORE replying `200 VoiceJoined`!
    fake.emit(LiveEvent::RtcOffer(RtcOffer {
        voice_session_id: vsid,
        rev: lobby_protocol::OfferRev::new(1),
        sdp: Sdp::new("v=0\r\n"),
        tracks: vec![],
    }));
    tokio::time::sleep(Duration::from_millis(50)).await;
    // Now answer `POST /voice` with `200 VoiceJoined`.
    fake.admit_voice(9);
    s.wait_until(
        "VoiceJoined moved call to InVoice and applied buffered offer",
        |st| matches!(st.voice.phase, VoicePhase::InVoice { vsid: v, .. } if v == vsid),
    )
    .await;
    s.shutdown().await;
}

/// If `GET /events` returns `200 OK` (`text/event-stream`) but no `event: ready` arrives before
/// the ready timeout (e.g. an HTTPS-inspecting antivirus buffering SSE), the client surfaces an
/// explicit `EventStreamBuffered` Issue.
#[tokio::test]
async fn stalled_events_stream_before_ready_surfaces_buffered_issue() {
    let fake = FakeLobby::start(FakeBehavior {
        ready: false,
        ..FakeBehavior::default()
    })
    .await;
    let (_store, client) = signed_in(&fake);
    let client = client
        .with_reconnect_policy(fast_reconnects())
        .with_ready_timeout(Duration::from_millis(120));
    let mut s = Member::start(&client, &fake.origin());
    let said = s.wait_issue(IssueKind::EventStreamBuffered).await;
    assert!(!said.is_empty());
    s.shutdown().await;
}
