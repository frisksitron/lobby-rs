//! Voice signalling over REST + SSE: join ⇒ VoiceJoined and the server's offer, the In Voice
//! snapshot for everyone, terminal outcomes, and Voice ending with the connection. Media is
//! covered by the SFU loopback tests and the client e2e.

use std::time::Duration;

use crate::common::*;
use lobby_protocol::{UserId, VoiceSessionId};
use lobby_server::testing::TestServer;
use serde_json::{Value, json};

async fn upsert_of(sse: &mut SseClient, name: &str) -> Value {
    loop {
        let d = next_of(sse, "member_upsert").await;
        if d["member"]["username"] == name {
            return d["member"].clone();
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn join_returns_a_session_then_offered_and_everyone_sees_joining() {
    let env = TestServer::start_with_members(&["alice", "bob"], |_| {}).await;
    let bob_tok = access(&sign_in(&env, "bob").await);
    let alice_tok = access(&sign_in(&env, "alice").await);
    let (mut watcher, _) = connect_sse(env.addr, &bob_tok).await;
    let (mut a, _) = connect_sse(env.addr, &alice_tok).await;
    upsert_of(&mut watcher, "alice").await;

    let voice_path = format!("/api/v1/connections/{}/voice", a.conn_id);
    let answer_path = format!("/api/v1/connections/{}/voice/answer", a.conn_id);
    let res = req_auth_json(
        env.addr,
        "POST",
        &voice_path,
        &alice_tok,
        &json!({"muted": false, "deafened": false}),
    )
    .await;
    assert_eq!(res.status, 200, "{}", res.body);
    let vsid = res.json()["voiceSessionId"]
        .as_u64()
        .expect("a voice session id");

    let up = next_of(&mut a, "member_upsert").await;
    assert_eq!(
        up["member"]["voice"],
        json!({"joining": true, "muted": false, "deafened": false, "speaking": false})
    );
    let offer = next_of(&mut a, "rtc_offer").await;
    assert_eq!(offer["voiceSessionId"], vsid);
    assert_eq!(offer["rev"], 1);
    let sdp = offer["sdp"].as_str().unwrap();
    assert!(
        sdp.contains("m=audio") && sdp.contains("a=ice-lite"),
        "{sdp}"
    );
    assert!(sdp.contains("typ host"), "the SFU's host candidate: {sdp}");
    let tracks = offer["tracks"].as_array().unwrap();
    assert_eq!(tracks.len(), 1);
    assert_eq!(tracks[0]["purpose"], "voice-audio");
    assert_eq!(tracks[0]["userId"], up["member"]["id"]);
    assert_eq!(
        upsert_of(&mut watcher, "alice").await["voice"]["joining"],
        true
    );

    let dup = req_auth_json(
        env.addr,
        "POST",
        &voice_path,
        &alice_tok,
        &json!({"muted": false, "deafened": false}),
    )
    .await;
    assert_envelope(&dup, 409, "VOICE_STATE_INVALID_TRANSITION");

    let stale = req_auth_json(
        env.addr,
        "POST",
        &answer_path,
        &alice_tok,
        &json!({"voiceSessionId": vsid, "rev": 7, "sdp": "v=0"}),
    )
    .await;
    assert_envelope(&stale, 409, "VOICE_NEGOTIATION_INVALID_STATE");

    let mute = req_auth_json(
        env.addr,
        "PATCH",
        &voice_path,
        &alice_tok,
        &json!({"muted": true, "deafened": false}),
    )
    .await;
    assert_envelope(&mute, 409, "VOICE_STATE_INVALID_TRANSITION");

    let left = req_auth_empty(env.addr, "DELETE", &voice_path, &alice_tok).await;
    assert_eq!(left.status, 204, "{}", left.body);
    let left_ev = next_of(&mut a, "member_upsert").await;
    assert!(left_ev["member"].get("voice").is_none(), "{left_ev}");
    assert!(
        upsert_of(&mut watcher, "alice")
            .await
            .get("voice")
            .is_none()
    );
    expect_quiet(&mut a, Duration::from_millis(300)).await;
    assert_eq!(env.server.counts().in_voice, 0);
    assert!(env.shutdown().await.is_clean());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_sixth_join_within_15_s_gets_the_cooldown_and_no_session() {
    let env = TestServer::start_with_members(&["alice"], |_| {}).await;
    let alice_tok = access(&sign_in(&env, "alice").await);
    let (mut a, _) = connect_sse(env.addr, &alice_tok).await;
    let voice_path = format!("/api/v1/connections/{}/voice", a.conn_id);
    for _ in 0..5 {
        let res = req_auth_json(
            env.addr,
            "POST",
            &voice_path,
            &alice_tok,
            &json!({"muted": false, "deafened": false}),
        )
        .await;
        assert_eq!(res.status, 200, "{}", res.body);
        next_of(&mut a, "rtc_offer").await;
        let leave = req_auth_empty(env.addr, "DELETE", &voice_path, &alice_tok).await;
        assert_eq!(leave.status, 204, "{}", leave.body);
    }
    let sixth = req_auth_json(
        env.addr,
        "POST",
        &voice_path,
        &alice_tok,
        &json!({"muted": false, "deafened": false}),
    )
    .await;
    assert_envelope(&sixth, 429, "VOICE_JOIN_COOLDOWN");
    let wait = sixth.json()["error"]["retryAfterMs"]
        .as_u64()
        .expect("a retry delay");
    assert!((14_000..=15_000).contains(&wait), "{}", sixth.body);
    assert_eq!(env.server.counts().in_voice, 0);
    assert!(env.shutdown().await.is_clean());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn voice_ends_when_the_sse_stream_closes() {
    let env = TestServer::start_with_members(&["alice", "bob"], |_| {}).await;
    let bob_tok = access(&sign_in(&env, "bob").await);
    let alice_tok = access(&sign_in(&env, "alice").await);
    let (mut watcher, _) = connect_sse(env.addr, &bob_tok).await;
    let (mut a, _) = connect_sse(env.addr, &alice_tok).await;
    upsert_of(&mut watcher, "alice").await;
    let voice_path = format!("/api/v1/connections/{}/voice", a.conn_id);
    let res = req_auth_json(
        env.addr,
        "POST",
        &voice_path,
        &alice_tok,
        &json!({"muted": false, "deafened": false}),
    )
    .await;
    assert_eq!(res.status, 200, "{}", res.body);
    next_of(&mut a, "rtc_offer").await;
    assert_eq!(
        upsert_of(&mut watcher, "alice").await["voice"]["joining"],
        true
    );
    assert_eq!(env.server.counts().in_voice, 1);
    drop(a);
    let gone = upsert_of(&mut watcher, "alice").await;
    assert!(gone.get("voice").is_none(), "{gone}");
    assert_eq!(
        upsert_of(&mut watcher, "alice").await["presence"],
        "offline"
    );
    assert_eq!(env.server.counts().in_voice, 0);
    assert!(env.shutdown().await.is_clean());
}

/// A Member In Voice. Raw REST+SSE tests carry no media, so the server is told media connected.
struct Voiced {
    sse: SseClient,
    token: String,
    id: UserId,
    vsid: VoiceSessionId,
}

async fn voiced(env: &TestServer, name: &str) -> Voiced {
    let voiced = joining(env, name).await;
    env.server.fake_media_connected(&voiced.id, voiced.vsid);
    voiced
}

/// A Member who joined Voice, whose media has not connected.
async fn joining(env: &TestServer, name: &str) -> Voiced {
    let token = access(&sign_in(env, name).await);
    let (sse, ready) = connect_sse(env.addr, &token).await;
    let id: UserId = ready["me"].as_str().unwrap().parse().unwrap();
    let res = req_auth_json(
        env.addr,
        "POST",
        &format!("/api/v1/connections/{}/voice", sse.conn_id),
        &token,
        &json!({"muted": false, "deafened": false}),
    )
    .await;
    assert_eq!(res.status, 200, "{}", res.body);
    let vsid = VoiceSessionId::new(res.json()["voiceSessionId"].as_u64().unwrap()).unwrap();
    Voiced {
        sse,
        token,
        id,
        vsid,
    }
}

/// Watching needs Voice: a Watch from a Member out of Voice, or whose Voice still connects, is
/// refused; once their Voice is on, the same Watch is taken.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_watch_needs_voice() {
    let env = TestServer::start_with_members(&["alice", "bob", "carol"], |_| {}).await;
    let alice = voiced(&env, "alice").await;
    let start = req_auth_json(
        env.addr,
        "POST",
        &format!("/api/v1/connections/{}/screen-share", alice.sse.conn_id),
        &alice.token,
        &json!({"audio": false, "quality": "2160"}),
    )
    .await;
    assert_eq!(start.status, 204, "{}", start.body);
    env.server.fake_share_video_started(&alice.id, alice.vsid);

    let bob_tok = access(&sign_in(&env, "bob").await);
    let (bob_sse, _) = connect_sse(env.addr, &bob_tok).await;
    let res = req_auth_json(
        env.addr,
        "PUT",
        &format!("/api/v1/connections/{}/watch", bob_sse.conn_id),
        &bob_tok,
        &json!({"sharerId": alice.id}),
    )
    .await;
    assert_envelope(&res, 400, "NOT_IN_VOICE");

    let carol = joining(&env, "carol").await;
    let carol_watch = format!("/api/v1/connections/{}/watch", carol.sse.conn_id);
    let res = req_auth_json(
        env.addr,
        "PUT",
        &carol_watch,
        &carol.token,
        &json!({"sharerId": alice.id}),
    )
    .await;
    assert_envelope(&res, 400, "NOT_IN_VOICE");

    env.server.fake_media_connected(&carol.id, carol.vsid);
    let res = req_auth_json(
        env.addr,
        "PUT",
        &carol_watch,
        &carol.token,
        &json!({"sharerId": alice.id}),
    )
    .await;
    assert_eq!(res.status, 204, "{}", res.body);
    assert!(env.shutdown().await.is_clean());
}
