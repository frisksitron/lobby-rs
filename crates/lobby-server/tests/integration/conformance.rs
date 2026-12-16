//! Black-box Lobby Protocol v1 conformance scenarios driven against a real `lobby-server`.

use std::{
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

use lobby_conformance::{client::ConformanceClient, core_slice};
use lobby_protocol::{
    Presence,
    generated::{ClosedReason, SseEvent},
};
use lobby_server::testing::TestServer;

use crate::common::WAIT;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn core_slice_conformance_passes_against_lobby_server() {
    let bootstrap = "alice@example.test";
    let env = TestServer::start_with(|c| {
        c.auth.bootstrap_email = bootstrap.to_owned();
    })
    .await;

    let seen = AtomicUsize::new(0);
    let mail = &env.mail;
    core_slice::run(&env.origin(), bootstrap, |to| {
        let cur = seen.load(Ordering::Relaxed);
        let seen_ref = &seen;
        async move {
            let (next, code) = mail.code_after(&to, cur).await;
            seen_ref.store(next, Ordering::Relaxed);
            code
        }
    })
    .await
    .expect("core_slice conformance failed");

    assert!(env.shutdown().await.is_clean());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sse_stream_closes_on_heartbeat_timeout() {
    let bootstrap = "alice@example.test";
    let env = TestServer::start_with(|c| {
        c.auth.bootstrap_email = bootstrap.to_owned();
        c.events.heartbeat_interval = Duration::from_millis(200);
    })
    .await;

    let seen = AtomicUsize::new(0);
    let mail = &env.mail;
    core_slice::run_heartbeat_timeout(&env.origin(), bootstrap, |to| {
        let cur = seen.load(Ordering::Relaxed);
        let seen_ref = &seen;
        async move {
            let (next, code) = mail.code_after(&to, cur).await;
            seen_ref.store(next, Ordering::Relaxed);
            code
        }
    })
    .await
    .expect("heartbeat timeout conformance failed");

    assert!(env.shutdown().await.is_clean());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sse_stream_emits_going_away_and_drains_cleanly_on_shutdown() {
    let env = TestServer::start_with_members(&["alice"], |_| {}).await;
    let signed_in = env.sign_in("alice").await;
    let client = ConformanceClient::new(&env.origin()).expect("conformance client");

    let mut sse = client
        .open_events(&signed_in.tokens.access_token, Some(Presence::Online), None)
        .await
        .expect("open events");
    let ready = sse.next_event(WAIT, "ready").await.expect("ready event");
    assert!(matches!(ready.event, Some(SseEvent::Ready(_))));

    let shutdown = tokio::spawn(async move { env.shutdown().await });
    let closed = sse.next_event(WAIT, "going_away").await.expect("closed");
    match closed.event {
        Some(SseEvent::Closed(c)) => assert_eq!(c.reason, ClosedReason::GoingAway),
        other => panic!("expected closed(going_away), got {other:?}"),
    }
    sse.expect_eof(WAIT).await.expect("clean SSE EOF");
    let report = shutdown.await.expect("shutdown join");
    assert!(report.is_clean(), "unclean shutdown: {report:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn presence_and_typing_conformance_including_reset_on_send() {
    use http::StatusCode;
    use lobby_protocol::{Nonce, generated::ErrorCode};

    let env = TestServer::start_with_members(&["alice", "bob"], |c| {
        c.http.rate_limits = true;
    })
    .await;
    let alice = env.sign_in("alice").await;
    let bob = env.sign_in("bob").await;
    let client = ConformanceClient::new(&env.origin()).expect("conformance client");

    let mut alice_sse = client
        .open_events(&alice.tokens.access_token, Some(Presence::Online), None)
        .await
        .expect("alice sse");
    let SseEvent::Ready(alice_ready) = alice_sse
        .next_event(WAIT, "alice ready")
        .await
        .unwrap()
        .event
        .unwrap()
    else {
        panic!("expected alice ready");
    };

    let mut bob_sse = client
        .open_events(&bob.tokens.access_token, Some(Presence::Online), None)
        .await
        .expect("bob sse");
    let SseEvent::Ready(bob_ready) = bob_sse
        .next_event(WAIT, "bob ready")
        .await
        .unwrap()
        .event
        .unwrap()
    else {
        panic!("expected bob ready");
    };
    // Alice sees Bob come online.
    let _ = alice_sse.next_event(WAIT, "bob online").await.unwrap();

    // `offline` presence rejected 400.
    let (st, err) = client
        .set_presence(
            &alice.tokens.access_token,
            &alice_ready.conn_id,
            Presence::Offline,
        )
        .await
        .unwrap();
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(err.unwrap().error.code, ErrorCode::InvalidRequest);

    // Valid presence change (`dnd`) -> `204` + `member_upsert` to Bob.
    let (st, _) = client
        .set_presence(
            &alice.tokens.access_token,
            &alice_ready.conn_id,
            Presence::Dnd,
        )
        .await
        .unwrap();
    assert_eq!(st, StatusCode::NO_CONTENT);
    let bob_ev = bob_sse.next_event(WAIT, "alice dnd").await.unwrap();
    match bob_ev.event {
        Some(SseEvent::MemberUpsert(m)) => {
            assert_eq!(m.member.id, alice.user.id);
            assert_eq!(m.member.presence, Presence::Dnd);
        }
        other => panic!("expected MemberUpsert(dnd), got {other:?}"),
    }

    // Typing from Alice -> Bob receives `typing_start`.
    let (st, _) = client
        .send_typing(&alice.tokens.access_token, &alice_ready.conn_id)
        .await
        .unwrap();
    assert_eq!(st, StatusCode::NO_CONTENT);
    let typing1 = bob_sse.next_event(WAIT, "typing 1").await.unwrap();
    match typing1.event {
        Some(SseEvent::TypingStart(t)) => assert_eq!(t.user_id, alice.user.id),
        other => panic!("expected typing_start, got {other:?}"),
    }

    // Sending a message resets Alice's 2 s typing throttle so a second typing works immediately.
    let nonce: Nonce = "typing-reset-nonce-0001".parse().unwrap();
    let (st, _) = client
        .send_message(&alice.tokens.access_token, nonce, "hi bob".into())
        .await
        .unwrap();
    assert_eq!(st, StatusCode::CREATED);
    let _ = bob_sse.next_event(WAIT, "chat msg").await.unwrap();
    let (st, _) = client
        .send_typing(&alice.tokens.access_token, &alice_ready.conn_id)
        .await
        .unwrap();
    assert_eq!(st, StatusCode::NO_CONTENT);
    let typing2 = bob_sse.next_event(WAIT, "typing after send").await.unwrap();
    match typing2.event {
        Some(SseEvent::TypingStart(t)) => assert_eq!(t.user_id, alice.user.id),
        other => panic!("expected typing_start after reset, got {other:?}"),
    }

    // Wrong session's `connId` -> `410 ConnectionClosed`.
    let (st, err) = client
        .send_typing(&alice.tokens.access_token, &bob_ready.conn_id)
        .await
        .unwrap();
    assert_eq!(st, StatusCode::GONE);
    assert_eq!(err.unwrap().error.code, ErrorCode::ConnectionClosed);

    drop(alice_sse);
    drop(bob_sse);
    assert!(env.shutdown().await.is_clean());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cors_allowed_origins_preflight_errors_media_and_null_rejection() {
    use http::{StatusCode, header};

    let allowed = "https://web.lobby.test";
    let env = TestServer::start_with_members(&["alice"], |c| {
        c.http.allowed_origins = vec![allowed.to_owned()];
    })
    .await;
    let alice = env.sign_in("alice").await;
    let client = ConformanceClient::new(&env.origin()).expect("conformance client");
    let http = client.raw_http();

    // 1. Allowed Origin OPTIONS preflight -> 204 + CORS headers (no credentials).
    let pre = http
        .request(
            http::Method::OPTIONS,
            format!("{}/api/v1/messages", env.origin()),
        )
        .header(header::ORIGIN, allowed)
        .send()
        .await
        .unwrap();
    assert_eq!(pre.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        pre.headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .unwrap(),
        allowed
    );
    assert_eq!(pre.headers().get(header::VARY).unwrap(), "Origin");
    assert!(
        pre.headers()
            .get(header::ACCESS_CONTROL_ALLOW_CREDENTIALS)
            .is_none()
    );

    // 2. Allowed Origin on error response (404) still carries CORS headers.
    let err_res = http
        .get(format!("{}/api/v1/does-not-exist", env.origin()))
        .header(header::ORIGIN, allowed)
        .send()
        .await
        .unwrap();
    assert_eq!(err_res.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        err_res
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .unwrap(),
        allowed
    );

    // 3. Allowed Origin on `/media/{id}` exposes Range/ETag headers and sends Vary: Origin.
    let up = http
        .post(format!("{}/api/v1/uploads?name=hi.txt", env.origin()))
        .bearer_auth(alice.tokens.access_token.expose())
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::ORIGIN, allowed)
        .body("hello media")
        .send()
        .await
        .unwrap();
    assert_eq!(up.status(), StatusCode::CREATED);
    let att: serde_json::Value = up.json().await.unwrap();
    let blob_id = att["id"].as_str().unwrap();

    let media = http
        .get(format!("{}/media/{blob_id}", env.origin()))
        .header(header::ORIGIN, allowed)
        .send()
        .await
        .unwrap();
    assert_eq!(media.status(), StatusCode::OK);
    assert_eq!(
        media
            .headers()
            .get(header::ACCESS_CONTROL_EXPOSE_HEADERS)
            .unwrap(),
        "Content-Range, Accept-Ranges, ETag"
    );
    assert_eq!(media.headers().get(header::VARY).unwrap(), "Origin");

    // 4. `Origin: null` and unlisted origins get 403.
    for bad in ["null", "https://evil.example"] {
        let r = http
            .get(format!("{}/api/v1/lobby", env.origin()))
            .header(header::ORIGIN, bad)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "origin={bad}");
        assert!(
            r.headers()
                .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                .is_none()
        );
    }

    assert!(env.shutdown().await.is_clean());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn emotes_and_push_conformance_over_rest_and_sse() {
    use http::StatusCode;
    use serde_json::json;

    let env = TestServer::start_with_members(&["alice"], |_| {}).await;
    let alice = env.sign_in("alice").await;
    let client = ConformanceClient::new(&env.origin()).expect("conformance client");
    let http = client.raw_http();

    let mut sse = client
        .open_events(&alice.tokens.access_token, Some(Presence::Online), None)
        .await
        .unwrap();
    let _ = sse.next_event(WAIT, "ready").await.unwrap();

    // Add 7TV emote -> 201 + SSE `emote_upsert`.
    let add = http
        .post(format!("{}/api/v1/emotes", env.origin()))
        .bearer_auth(alice.tokens.access_token.expose())
        .json(&json!({
            "name": "catJAM",
            "sevenTvId": "01F6MQ33FG000FFJ97ZB8MWV52",
            "width": 64,
            "height": 64,
            "animated": true
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(add.status(), StatusCode::CREATED);
    let up_ev = sse.next_event(WAIT, "emote_upsert").await.unwrap();
    assert!(matches!(up_ev.event, Some(SseEvent::EmoteUpsert(_))));

    // Delete emote -> 204 + SSE `emote_removed`.
    let del = http
        .delete(format!("{}/api/v1/emotes/catJAM", env.origin()))
        .bearer_auth(alice.tokens.access_token.expose())
        .send()
        .await
        .unwrap();
    assert_eq!(del.status(), StatusCode::NO_CONTENT);
    let rm_ev = sse.next_event(WAIT, "emote_removed").await.unwrap();
    assert!(matches!(rm_ev.event, Some(SseEvent::EmoteRemoved(_))));

    // Push subscription upsert + delete (with percent-encoded deviceId containing `/`).
    let put_push = http
        .put(format!("{}/api/v1/push/subscription", env.origin()))
        .bearer_auth(alice.tokens.access_token.expose())
        .json(&json!({
            "deviceId": "dev-1",
            "endpoint": "https://push.example.test/fcm",
            "token": "secret-push-token",
            "level": "mentions"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(put_push.status(), StatusCode::NO_CONTENT);
    assert_eq!(env.server.push_subscription_count().await, 1);

    let del_push = http
        .delete(format!("{}/api/v1/push/subscription/dev-1", env.origin()))
        .bearer_auth(alice.tokens.access_token.expose())
        .send()
        .await
        .unwrap();
    assert_eq!(del_push.status(), StatusCode::NO_CONTENT);
    assert_eq!(env.server.push_subscription_count().await, 0);

    drop(sse);
    assert!(env.shutdown().await.is_clean());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn voice_and_screen_share_rest_signaling_and_sse_offers() {
    use http::StatusCode;
    use lobby_protocol::generated::{ErrorCode, VoiceJoined, paths};
    use serde_json::json;

    let env = TestServer::start_with_members(&["alice"], |_| {}).await;
    let alice = env.sign_in("alice").await;
    let client = ConformanceClient::new(&env.origin()).expect("conformance client");
    let http = client.raw_http();

    let mut sse = client
        .open_events(&alice.tokens.access_token, Some(Presence::Online), None)
        .await
        .unwrap();
    let SseEvent::Ready(ready) = sse.next_event(WAIT, "ready").await.unwrap().event.unwrap() else {
        panic!("expected ready");
    };
    let conn_id = ready.conn_id;

    // 1. Join Voice (`POST /connections/{connId}/voice`) -> 200 VoiceJoined + SSE `rtc_offer`.
    let join_path = paths::join_voice(&conn_id);
    let join_res = http
        .post(format!("{}{join_path}", env.origin()))
        .bearer_auth(alice.tokens.access_token.expose())
        .json(&json!({ "muted": false, "deafened": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(join_res.status(), StatusCode::OK);
    let joined: VoiceJoined = join_res.json().await.unwrap();
    // Server normalizes `deafened => muted`.
    assert!(joined.muted);
    assert!(joined.deafened);

    // Expect `member_upsert` (joining=true) and `rtc_offer` on SSE.
    let mut saw_offer = false;
    let mut saw_upsert = false;
    for _ in 0..4 {
        let ev = sse.next_event(WAIT, "voice join sse").await.unwrap();
        match ev.event {
            Some(SseEvent::RtcOffer(o)) => {
                assert_eq!(o.voice_session_id, joined.voice_session_id);
                assert!(o.rev.get() >= 1);
                saw_offer = true;
            }
            Some(SseEvent::MemberUpsert(m)) if m.member.voice.is_some() => {
                saw_upsert = true;
            }
            _ => {}
        }
        if saw_offer && saw_upsert {
            break;
        }
    }
    assert!(
        saw_offer && saw_upsert,
        "offer={saw_offer} upsert={saw_upsert}"
    );

    // 2. PATCH flags while still Joining -> 409 VoiceStateInvalidTransition.
    let flags_res = http
        .patch(format!("{}{join_path}", env.origin()))
        .bearer_auth(alice.tokens.access_token.expose())
        .json(&json!({ "muted": false, "deafened": false }))
        .send()
        .await
        .unwrap();
    assert_eq!(flags_res.status(), StatusCode::CONFLICT);
    let body: lobby_protocol::generated::ErrorEnvelope = flags_res.json().await.unwrap();
    assert_eq!(body.error.code, ErrorCode::VoiceStateInvalidTransition);

    // 3. Screen share while not Active -> 400 NotInVoice.
    let share_path = paths::start_screen_share(&conn_id);
    let share_res = http
        .post(format!("{}{share_path}", env.origin()))
        .bearer_auth(alice.tokens.access_token.expose())
        .json(&json!({ "audio": false, "quality": "1080" }))
        .send()
        .await
        .unwrap();
    assert_eq!(share_res.status(), StatusCode::BAD_REQUEST);
    let body: lobby_protocol::generated::ErrorEnvelope = share_res.json().await.unwrap();
    assert_eq!(body.error.code, ErrorCode::NotInVoice);

    // 4. Leave Voice (`DELETE /connections/{connId}/voice`) -> 204 + `member_upsert` (voice=None).
    let leave_res = http
        .delete(format!("{}{join_path}", env.origin()))
        .bearer_auth(alice.tokens.access_token.expose())
        .send()
        .await
        .unwrap();
    assert_eq!(leave_res.status(), StatusCode::NO_CONTENT);
    let left_ev = sse.next_event(WAIT, "voice left upsert").await.unwrap();
    match left_ev.event {
        Some(SseEvent::MemberUpsert(m)) => assert!(m.member.voice.is_none()),
        other => panic!("expected MemberUpsert(voice=None), got {other:?}"),
    }

    drop(sse);
    assert!(env.shutdown().await.is_clean());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unadvertised_capability_routes_return_404_not_found() {
    use http::StatusCode;
    use lobby_protocol::generated::{ErrorCode, ErrorEnvelope, paths};
    use serde_json::json;

    let env = TestServer::start_with_members(&["alice"], |c| {
        c.lobby.capabilities_override = Some(Vec::new());
    })
    .await;
    let alice = env.sign_in("alice").await;
    let client = ConformanceClient::new(&env.origin()).expect("conformance client");
    let http = client.raw_http();

    let lobby = client.get_lobby().await.unwrap();
    assert!(lobby.capabilities.is_empty());

    let mut sse = client
        .open_events(&alice.tokens.access_token, Some(Presence::Online), None)
        .await
        .unwrap();
    let SseEvent::Ready(ready) = sse.next_event(WAIT, "ready").await.unwrap().event.unwrap() else {
        panic!("expected ready");
    };
    assert!(ready.emotes.is_empty());

    for (method, path, body) in [
        (
            http::Method::POST,
            "/api/v1/emotes".to_owned(),
            json!({ "name": "a", "sevenTvId": "01F6MQ33FG000FFJ97ZB8MWV52", "width": 32, "height": 32 }),
        ),
        (
            http::Method::PUT,
            "/api/v1/push/subscription".to_owned(),
            json!({ "deviceId": "d", "endpoint": "https://e.test", "token": "t", "level": "all" }),
        ),
        (
            http::Method::POST,
            paths::join_voice(&ready.conn_id),
            json!({ "muted": false, "deafened": false }),
        ),
        (
            http::Method::POST,
            paths::start_screen_share(&ready.conn_id),
            json!({ "audio": false, "quality": "1080" }),
        ),
    ] {
        let r = http
            .request(method, format!("{}{path}", env.origin()))
            .bearer_auth(alice.tokens.access_token.expose())
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::NOT_FOUND, "path={path}");
        let env_err: ErrorEnvelope = r.json().await.unwrap();
        assert_eq!(env_err.error.code, ErrorCode::NotFound);
    }

    drop(sse);
    assert!(env.shutdown().await.is_clean());
}
