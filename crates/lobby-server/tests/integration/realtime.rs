//! IDENTIFY ⇒ READY, presence, re-IDENTIFY, replacement, MESSAGE_SEND and history, over real
//! loopback sockets.

use std::time::Duration;

use crate::common::*;
use lobby_server::testing::TestServer;
use serde_json::{Value, json};

fn member_names(ready: &Value) -> Vec<(String, String)> {
    ready["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| {
            (
                m["username"].as_str().unwrap().to_owned(),
                m["presence"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ready_presence_and_offline_on_close() {
    let env = TestServer::start_with_members(&["bob", "alice", "Carol"], |_| {}).await;
    let alice = sign_in(&env, "alice").await;
    let (mut a, ready) = identify(&env.ws_url(), &access(&alice)).await;
    assert_eq!(ready["me"], alice["user"]["id"]);
    assert_eq!(ready["accessRequests"], json!([]));
    assert_eq!(ready["cursor"], 0);
    assert_eq!(ready["lobby"]["name"], "Test Lobby");
    assert_eq!(
        member_names(&ready),
        [
            ("alice".into(), "online".into()),
            ("bob".into(), "offline".into()),
            ("Carol".into(), "offline".into())
        ]
    );
    assert!(ready["connId"].is_string());

    let bob = sign_in(&env, "bob").await;
    let (mut b, ready_b) = identify(&env.ws_url(), &access(&bob)).await;
    assert_eq!(
        member_names(&ready_b)[..2],
        [
            ("alice".into(), "online".into()),
            ("bob".into(), "online".into())
        ]
    );
    let up = next_of(&mut a, "MEMBER_UPSERT").await;
    assert_eq!(up["member"]["username"], "bob");
    assert_eq!(up["member"]["presence"], "online");

    futures_util::SinkExt::close(&mut b).await.unwrap();
    let down = next_of(&mut a, "MEMBER_UPSERT").await;
    assert_eq!(down["member"]["username"], "bob");
    assert_eq!(down["member"]["presence"], "offline");
    assert!(env.shutdown().await.is_clean());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn same_session_replaces_with_4009_while_distinct_sessions_stay_connected() {
    let env = TestServer::start_with_members(&["alice", "bob"], |_| {}).await;
    let (mut watcher, _) = identify(&env.ws_url(), &access(&sign_in(&env, "bob").await)).await;
    let session_a = sign_in(&env, "alice").await;
    let (mut first, _) = identify(&env.ws_url(), &access(&session_a)).await;
    assert_eq!(
        next_of(&mut watcher, "MEMBER_UPSERT").await["member"]["presence"],
        "online"
    );

    // Reconnecting with the same session token replaces the older socket with 4009.
    let (mut device_a, ready) = identify(&env.ws_url(), &access(&session_a)).await;
    assert_eq!(member_names(&ready)[0], ("alice".into(), "online".into()));
    assert_eq!(expect_close(&mut first).await, 4009);
    expect_quiet(&mut watcher, Duration::from_millis(200)).await;
    assert_eq!(env.server.counts().online, 2);

    // Signing in on a second device (distinct session) keeps both devices connected and in sync.
    let session_b = sign_in(&env, "alice").await;
    let (mut device_b, ready_b) = identify(&env.ws_url(), &access(&session_b)).await;
    assert_eq!(member_names(&ready_b)[0], ("alice".into(), "online".into()));
    assert_eq!(env.server.counts().connections, 3);
    assert_eq!(env.server.counts().online, 2);

    // A chat message sent from device A reaches device B and other Members live.
    let sent = send_and_confirm(&mut device_a, "from desktop").await;
    let echoed = next_chat_event(&mut device_b, "created").await;
    assert_eq!(echoed["event"]["message"]["id"], sent["id"]);
    assert_eq!(echoed["event"]["message"]["content"], "from desktop");
    let seen_by_bob = next_chat_event(&mut watcher, "created").await;
    assert_eq!(seen_by_bob["event"]["message"]["id"], sent["id"]);

    // Closing device A keeps Alice online while device B is still connected.
    futures_util::SinkExt::close(&mut device_a).await.unwrap();
    expect_quiet(&mut watcher, Duration::from_millis(200)).await;
    assert_eq!(env.server.counts().online, 2);

    // Closing the last device takes Alice offline.
    futures_util::SinkExt::close(&mut device_b).await.unwrap();
    let down = next_of(&mut watcher, "MEMBER_UPSERT").await;
    assert_eq!(down["member"]["username"], "alice");
    assert_eq!(down["member"]["presence"], "offline");
    assert!(env.shutdown().await.is_clean());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn identify_failures_close_with_their_codes() {
    let short = TestServer::start_with_members(&["alice"], |c| {
        c.auth.access_ttl = Duration::from_millis(300);
    })
    .await;
    let stale = access(&sign_in(&short, "alice").await);
    tokio::time::sleep(Duration::from_millis(400)).await;
    let mut ws = ws_connect(&short.ws_url()).await;
    next_json(&mut ws).await;
    send_text(
        &mut ws,
        &json!({"t":"IDENTIFY","d":{"token": stale, "presence": "online"}}).to_string(),
    )
    .await;
    assert_eq!(next_json(&mut ws).await["d"]["code"], "AUTH_EXPIRED");
    assert_eq!(expect_close(&mut ws).await, 4003);
    assert!(short.shutdown().await.is_clean());

    let env = TestServer::start_with_members(&["alice", "bob"], |_| {}).await;
    let (mut ws, _) = identify(&env.ws_url(), &access(&sign_in(&env, "alice").await)).await;
    let bob = access(&sign_in(&env, "bob").await);
    send_text(
        &mut ws,
        &json!({"t":"IDENTIFY","d":{"token": &bob, "presence": "online"}}).to_string(),
    )
    .await;
    assert_eq!(next_of(&mut ws, "ERROR").await["code"], "INVALID_REQUEST");
    send_text(
        &mut ws,
        &json!({"t":"IDENTIFY","rid":"r9","d":{"token": &bob, "presence": "online"}}).to_string(),
    )
    .await;
    let error = next_of(&mut ws, "ERROR").await;
    assert_eq!(
        (error["code"].clone(), error["rid"].clone()),
        (json!("AUTH_FAILED"), json!("r9"))
    );
    assert_eq!(expect_close(&mut ws).await, 4003);
    assert!(env.shutdown().await.is_clean());
}

async fn member(env: &TestServer, name: &str) -> (Ws, String) {
    let token = access(&sign_in(env, name).await);
    let (ws, _) = identify(&env.ws_url(), &token).await;
    (ws, token)
}

/// No send slot comes back within a test, however slowly its sends reach the Lobby.
const SEND_EVERY_NEVER: Duration = Duration::from_secs(3600);

/// The send throttle is part of what `http.rate_limits` switches: back to back sends all go
/// through with it off; with it on, a burst of five does, and the sixth is refused with when
/// to try again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_send_throttle_follows_the_rate_limits_switch() {
    let env = TestServer::start_with_members(&["alice"], |_| {}).await;
    let (mut ws, _) = member(&env, "alice").await;
    for i in 0..7 {
        send_and_confirm(&mut ws, &format!("quick {i}")).await;
    }
    assert!(env.shutdown().await.is_clean());

    let env = TestServer::start_with_members(&["alice"], |c| {
        c.http.rate_limits = true;
        c.ws.send_every = SEND_EVERY_NEVER;
    })
    .await;
    let (mut ws, _) = member(&env, "alice").await;
    let rids: Vec<String> = (0..6).map(|_| nonce()).collect();
    for (i, rid) in rids.iter().enumerate() {
        send_text(&mut ws, &message_send(rid, &format!("quick {i}"))).await;
    }
    for rid in &rids[..5] {
        let created = next_chat_event(&mut ws, "created").await;
        assert_eq!(created["event"]["message"]["nonce"], rid.as_str());
    }
    let refused = next_of(&mut ws, "ERROR").await;
    assert_eq!(refused["code"], "RATE_LIMITED");
    assert_eq!(refused["rid"], rids[5].as_str());
    let after = refused["retryAfterMs"].as_u64().unwrap();
    assert!(
        after > 0 && u128::from(after) <= SEND_EVERY_NEVER.as_millis(),
        "{refused}"
    );
    assert!(env.shutdown().await.is_clean());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn message_send_validation_table() {
    let env = TestServer::start_with_members(&["alice"], |_| {}).await;
    let (mut ws, _) = member(&env, "alice").await;
    let too_many: Vec<String> = (0..11).map(|i| format!("blb_{i:024x}")).collect();
    let cases = [
        (
            json!({"t":"MESSAGE_SEND","d":{"content":"hi"}}),
            "INVALID_REQUEST",
            "MESSAGE_SEND needs a rid of 16-64 characters",
        ),
        (
            json!({"t":"MESSAGE_SEND","rid":"short","d":{"content":"hi"}}),
            "INVALID_REQUEST",
            "MESSAGE_SEND needs a rid of 16-64 characters",
        ),
        (
            json!({"t":"MESSAGE_SEND","rid":nonce(),"d":{"content":"hi","attachmentIds":too_many}}),
            "INVALID_REQUEST",
            "Too many attachments",
        ),
        (
            json!({"t":"MESSAGE_SEND","rid":nonce(),"d":{"content":"x".repeat(8001)}}),
            "MESSAGE_TOO_LONG",
            "Message is too long",
        ),
        (
            json!({"t":"MESSAGE_SEND","rid":nonce(),"d":{"content":" \n\t "}}),
            "INVALID_REQUEST",
            "Message is empty",
        ),
        (
            json!({"t":"MESSAGE_SEND","rid":nonce(),"d":{"content":">".repeat(100)}}),
            "MESSAGE_TOO_NESTED",
            "Message is nested too deeply",
        ),
        (
            json!({"t":"MESSAGE_SEND","rid":nonce(),"d":{"content":"x","attachmentIds":["blb_2582c529769d2a353bd49743"]}}),
            "ATTACHMENT_INVALID",
            "One or more attachments are no longer available",
        ),
        (
            json!({"t":"MESSAGE_PIN","rid":"t1","d":{}}),
            "INVALID_REQUEST",
            "Unknown command",
        ),
        (
            json!({"t":"MESSAGE_SEND","rid":nonce(),"d":{"content":7}}),
            "INVALID_REQUEST",
            "Invalid MESSAGE_SEND payload",
        ),
    ];
    for (frame, code, message) in cases {
        send_text(&mut ws, &frame.to_string()).await;
        let error = next_of(&mut ws, "ERROR").await;
        assert_eq!(error["code"], code, "{frame}");
        assert_eq!(error["message"], message, "{frame}");
        assert_eq!(
            error["rid"], frame["rid"],
            "the terminal outcome carries the rid"
        );
    }
    send_text(&mut ws, "{nope").await;
    assert_eq!(
        next_of(&mut ws, "ERROR").await["message"],
        "Malformed frame"
    );

    send_text(&mut ws, &message_send(&nonce(), &"y".repeat(8000))).await;
    assert_eq!(
        next_chat_event(&mut ws, "created").await["event"]["message"]["content"]
            .as_str()
            .unwrap()
            .len(),
        8000
    );
    assert!(env.shutdown().await.is_clean());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn messages_are_stored_as_typed_broadcast_to_all_and_replays_go_to_the_sender_only() {
    let env = TestServer::start_with_members(&["alice", "bob"], |_| {}).await;
    let (mut a, token) = member(&env, "alice").await;
    let (mut b, _) = member(&env, "bob").await;
    next_of(&mut a, "MEMBER_UPSERT").await;

    let rid = nonce();
    let raw = "**hi** <script>alert(1)</script>\n- a";
    send_text(&mut a, &message_send(&rid, raw)).await;
    let mine = next_chat_event(&mut a, "created").await["event"]["message"].clone();
    let theirs = next_chat_event(&mut b, "created").await["event"]["message"].clone();
    assert_eq!(mine, theirs, "one shape, one serialization, for everyone");
    assert_eq!(mine["nonce"], rid.as_str());
    assert_eq!(mine["content"], raw);
    assert_eq!(mine["author"]["username"], "alice");

    tokio::time::sleep(Duration::from_millis(210)).await;
    send_text(&mut a, &message_send(&rid, "different text, same nonce")).await;
    let replay = next_chat_event(&mut a, "created").await["event"]["message"].clone();
    assert_eq!(replay, mine);
    expect_quiet(&mut b, Duration::from_millis(300)).await;
    let page = get_auth(env.addr, "/api/v1/messages", &token).await.json();
    assert_eq!(page["messages"].as_array().unwrap().len(), 1);

    // A fresh connection's READY is consistent with what was committed.
    let (_c, ready) = identify(&env.ws_url(), &access(&sign_in(&env, "bob").await)).await;
    assert_eq!(ready["cursor"], 1);
    assert_eq!(ready["sync"]["kind"], "snapshot");
    assert_eq!(ready["sync"]["page"]["messages"][0]["id"], mine["id"]);
    assert!(env.shutdown().await.is_clean());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn history_pages_in_both_directions() {
    let env = TestServer::start_with_members(&["alice", "bob"], |_| {}).await;
    let (mut a, token) = member(&env, "alice").await;
    let (mut b, _) = member(&env, "bob").await;
    // Alternating senders, each at most every 220 ms: under the per-Member throttle.
    for i in 1..=7 {
        let ws = if i % 2 == 0 { &mut b } else { &mut a };
        send_and_confirm(ws, &format!("{i}")).await;
        tokio::time::sleep(Duration::from_millis(110)).await;
    }
    let ids = |page: &Value| -> Vec<i64> {
        page["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_i64().unwrap())
            .collect()
    };
    let fetch = |q: &'static str| {
        let token = token.clone();
        let addr = env.addr;
        async move { get_auth(addr, &format!("/api/v1/messages{q}"), &token).await }
    };
    let all = fetch("").await.json();
    assert_eq!(ids(&all), [1, 2, 3, 4, 5, 6, 7]);
    assert_eq!(all["hasMore"], false);
    let newest = fetch("?limit=3").await.json();
    assert_eq!(
        (ids(&newest), newest["hasMore"].clone()),
        (vec![5, 6, 7], json!(true))
    );
    let older = fetch("?limit=3&before=5").await.json();
    assert_eq!(
        (ids(&older), older["hasMore"].clone()),
        (vec![2, 3, 4], json!(true))
    );
    let oldest = fetch("?limit=3&before=2").await.json();
    assert_eq!(
        (ids(&oldest), oldest["hasMore"].clone()),
        (vec![1], json!(false))
    );
    assert_eq!(all["messages"][1]["author"]["username"], "bob");

    for (q, message) in [
        (
            "?limit=0",
            "Query parameter 'limit' must be between 1 and 100",
        ),
        (
            "?limit=101",
            "Query parameter 'limit' must be between 1 and 100",
        ),
        ("?limit=x", "limit"),
        ("?before=0", "before"),
    ] {
        let res = fetch(q).await;
        assert_envelope(&res, 400, "INVALID_REQUEST");
        let said = res.json()["error"]["message"].as_str().unwrap().to_owned();
        assert!(said.contains(message), "{q}: {said}");
    }
    assert!(env.shutdown().await.is_clean());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replies_and_reactions_persist_and_survive_deletes() {
    let env = TestServer::start_with_members(&["alice", "bob"], |_| {}).await;
    let alice_auth = sign_in(&env, "alice").await;
    let bob_auth = sign_in(&env, "bob").await;
    let alice_id = alice_auth["user"]["id"].as_str().unwrap().to_owned();
    let bob_id = bob_auth["user"]["id"].as_str().unwrap().to_owned();
    let (mut a, _) = identify(&env.ws_url(), &access(&alice_auth)).await;
    let (mut b, _) = identify(&env.ws_url(), &access(&bob_auth)).await;
    let _ = next_of(&mut a, "MEMBER_UPSERT").await;

    let first = send_and_confirm(&mut a, "hello world").await;
    let first_id = first["id"].as_i64().unwrap();
    let _ = next_chat_event(&mut b, "created").await;

    send_text(
        &mut b,
        &json!({
            "t": "MESSAGE_SEND",
            "rid": "reply-nonce-0001",
            "d": { "content": "hi back", "replyTo": first_id }
        })
        .to_string(),
    )
    .await;
    let reply = next_chat_event(&mut a, "created").await["event"]["message"].clone();
    let reply_id = reply["id"].as_i64().unwrap();
    let _ = next_chat_event(&mut b, "created").await;
    assert_eq!(reply["replyTo"]["id"], first_id);
    assert_eq!(reply["replyTo"]["author"]["username"], "alice");
    assert_eq!(reply["replyTo"]["content"], "hello world");
    assert!(reply["replyTo"]["deleted"].is_null());

    // Bob reacts with thumbs up; idempotent second add emits only one event.
    for rid in ["react-1", "react-2"] {
        send_text(
            &mut b,
            &json!({
                "t": "REACTION_SET",
                "rid": rid,
                "d": { "messageId": reply_id, "emoji": "👍", "active": true }
            })
            .to_string(),
        )
        .await;
    }
    let ev = next_chat_event(&mut a, "reactionSet").await;
    let _ = next_chat_event(&mut b, "reactionSet").await;
    assert_eq!(
        ev["event"],
        json!({
            "kind": "reactionSet",
            "messageId": reply_id,
            "userId": &bob_id,
            "emoji": "👍",
            "active": true
        })
    );

    // Alice also reacts, then Bob removes his reaction.
    send_text(
        &mut a,
        &json!({
            "t": "REACTION_SET",
            "rid": "react-3",
            "d": { "messageId": reply_id, "emoji": "👍", "active": true }
        })
        .to_string(),
    )
    .await;
    let ev = next_chat_event(&mut b, "reactionSet").await;
    let _ = next_chat_event(&mut a, "reactionSet").await;
    assert_eq!(ev["event"]["userId"], alice_id.as_str());
    assert_eq!(ev["event"]["active"], true);

    send_text(
        &mut b,
        &json!({
            "t": "REACTION_SET",
            "rid": "react-4",
            "d": { "messageId": reply_id, "emoji": "👍", "active": false }
        })
        .to_string(),
    )
    .await;
    let ev = next_chat_event(&mut a, "reactionSet").await;
    assert_eq!(ev["event"]["userId"], bob_id.as_str());
    assert_eq!(ev["event"]["active"], false);

    // Deleting the original marks the reply quote as deleted and strips its content.
    send_text(
        &mut a,
        &json!({
            "t": "MESSAGE_DELETE",
            "rid": "del-1",
            "d": { "messageId": first_id }
        })
        .to_string(),
    )
    .await;
    let _ = next_chat_event(&mut b, "deleted").await;

    let page = get_auth(env.addr, "/api/v1/messages", &access(&bob_auth))
        .await
        .json();
    assert_eq!(page["messages"].as_array().unwrap().len(), 1);
    let stored = &page["messages"][0];
    assert_eq!(stored["id"], reply_id);
    assert_eq!(stored["replyTo"]["id"], first_id);
    assert_eq!(stored["replyTo"]["deleted"], true);
    assert!(stored["replyTo"]["content"].is_null());
    assert_eq!(
        stored["reactions"],
        json!([{ "emoji": "👍", "users": [&alice_id] }])
    );
    assert!(env.shutdown().await.is_clean());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn search_finds_messages_tracks_edits_deletes_and_handles_punctuation() {
    let env = TestServer::start_with_members(&["alice", "bob"], |_| {}).await;
    let alice_auth = sign_in(&env, "alice").await;
    let bob_auth = sign_in(&env, "bob").await;
    let alice_token = access(&alice_auth);
    let (mut a, _) = identify(&env.ws_url(), &alice_token).await;
    let (mut b, _) = identify(&env.ws_url(), &access(&bob_auth)).await;
    let _ = next_of(&mut a, "MEMBER_UPSERT").await;

    let m1 = send_and_confirm(&mut a, "Deploying the rocket engine tonight").await;
    let m1_id = m1["id"].as_i64().unwrap();
    let _ = next_chat_event(&mut b, "created").await;

    let m2 = send_and_confirm(&mut b, "Rocket fuel looks nominal").await;
    let m2_id = m2["id"].as_i64().unwrap();
    let _ = next_chat_event(&mut a, "created").await;

    let m3 = send_and_confirm(&mut a, "See foo-bar (alpha) OR NOT *").await;
    let m3_id = m3["id"].as_i64().unwrap();
    let _ = next_chat_event(&mut b, "created").await;

    // Prefix match returns newest first and paginates with before=.
    let first = get_auth(
        env.addr,
        "/api/v1/messages/search?q=rock&limit=1",
        &alice_token,
    )
    .await
    .json();
    assert_eq!(first["hasMore"], json!(true));
    assert_eq!(first["messages"][0]["id"], m2_id);

    let second = get_auth(
        env.addr,
        &format!("/api/v1/messages/search?q=rock&limit=1&before={m2_id}"),
        &alice_token,
    )
    .await
    .json();
    assert_eq!(second["hasMore"], json!(false));
    assert_eq!(second["messages"][0]["id"], m1_id);

    // Editing updates the FTS5 index: old term disappears, new term matches.
    send_text(
        &mut a,
        &json!({
            "t": "MESSAGE_EDIT",
            "rid": "edit-fts-1",
            "d": { "messageId": m1_id, "content": "Deploying the turbine tonight" }
        })
        .to_string(),
    )
    .await;
    let _ = next_chat_event(&mut b, "edited").await;

    let old_term = get_auth(env.addr, "/api/v1/messages/search?q=engine", &alice_token)
        .await
        .json();
    assert_eq!(old_term["messages"], json!([]));

    let new_term = get_auth(env.addr, "/api/v1/messages/search?q=turbine", &alice_token)
        .await
        .json();
    assert_eq!(new_term["messages"][0]["id"], m1_id);

    // Deleting removes the Message from FTS5 search results.
    send_text(
        &mut a,
        &json!({
            "t": "MESSAGE_DELETE",
            "rid": "del-fts-1",
            "d": { "messageId": m1_id }
        })
        .to_string(),
    )
    .await;
    let _ = next_chat_event(&mut b, "deleted").await;

    let after_del = get_auth(env.addr, "/api/v1/messages/search?q=turbine", &alice_token)
        .await
        .json();
    assert_eq!(after_del["messages"], json!([]));

    // Punctuation and FTS5 operators never cause a 500 or syntax error.
    for encoded in [
        "foo-bar",
        "%28alpha%29",
        "OR%20NOT%20%2A",
        "---%20%3F%3F%3F%20%28%29",
        "%22quoted%22",
    ] {
        let res = get_auth(
            env.addr,
            &format!("/api/v1/messages/search?q={encoded}"),
            &alice_token,
        )
        .await;
        assert_eq!(res.status, 200, "query {encoded:?} should succeed");
    }
    let punct = get_auth(env.addr, "/api/v1/messages/search?q=foo-bar", &alice_token)
        .await
        .json();
    assert_eq!(punct["messages"][0]["id"], m3_id);

    let empty = get_auth(env.addr, "/api/v1/messages/search?q=%20%20", &alice_token).await;
    assert_envelope(&empty, 400, "INVALID_REQUEST");
    assert!(env.shutdown().await.is_clean());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn emotes_sync_live_and_work_as_reactions() {
    let env = TestServer::start_with_members(&["alice", "bob"], |_| {}).await;
    let alice_auth = sign_in(&env, "alice").await;
    let bob_auth = sign_in(&env, "bob").await;
    let alice_token = access(&alice_auth);
    let bob_token = access(&bob_auth);

    let (mut a, _) = identify(&env.ws_url(), &alice_token).await;

    // Any Member can add a 7TV emote; connected clients get EMOTE_UPSERT.
    let add = http(
        env.addr,
        "POST",
        "/api/v1/emotes",
        &[
            ("Authorization", &format!("Bearer {alice_token}")),
            ("Content-Type", "application/json"),
        ],
        &json!({
            "name": "catJAM",
            "sevenTvId": "01F6MQ33FG000FFJ97ZB8MWV52",
            "width": 64,
            "height": 64,
            "animated": true
        })
        .to_string(),
    )
    .await;
    assert_eq!(add.status, 201, "{}", add.body);
    let upsert = next_of(&mut a, "EMOTE_UPSERT").await;
    assert_eq!(upsert["emote"]["name"], "catJAM");
    assert_eq!(upsert["emote"]["sevenTvId"], "01F6MQ33FG000FFJ97ZB8MWV52");

    // Duplicate name (case-insensitive) is rejected with CONFLICT / EMOTE_NAME_TAKEN.
    let dup = http(
        env.addr,
        "POST",
        "/api/v1/emotes",
        &[
            ("Authorization", &format!("Bearer {bob_token}")),
            ("Content-Type", "application/json"),
        ],
        &json!({
            "name": "catjam",
            "sevenTvId": "01F6MQ33FG000FFJ97ZB8MWV52",
            "width": 64,
            "height": 64,
            "animated": true
        })
        .to_string(),
    )
    .await;
    assert_envelope(&dup, 409, "CONFLICT");
    assert_eq!(dup.json()["error"]["detail"], "EMOTE_NAME_TAKEN");

    // Newly connecting Members receive existing emotes in READY.
    let (mut b, b_ready) = identify(&env.ws_url(), &bob_token).await;
    let _ = next_of(&mut a, "MEMBER_UPSERT").await;
    assert_eq!(b_ready["emotes"][0]["name"], "catJAM");

    // 7TV emotes work as message reactions using the `7tv:<id>` key.
    let msg = send_and_confirm(&mut a, "vibes :catJAM:").await;
    let msg_id = msg["id"].as_i64().unwrap();
    let _ = next_chat_event(&mut b, "created").await;

    send_text(
        &mut b,
        &json!({
            "t": "REACTION_SET",
            "rid": "react-7tv-1",
            "d": {
                "messageId": msg_id,
                "emoji": "7tv:01F6MQ33FG000FFJ97ZB8MWV52",
                "active": true
            }
        })
        .to_string(),
    )
    .await;
    let updated = next_chat_event(&mut a, "reactionSet").await;
    assert_eq!(updated["event"]["emoji"], "7tv:01F6MQ33FG000FFJ97ZB8MWV52");

    // Any Member can remove an emote; everyone receives EMOTE_REMOVED.
    let del = http(
        env.addr,
        "DELETE",
        "/api/v1/emotes/catJAM",
        &[("Authorization", &format!("Bearer {bob_token}"))],
        "",
    )
    .await;
    assert_eq!(del.status, 204, "{}", del.body);
    let removed = next_of(&mut a, "EMOTE_REMOVED").await;
    assert_eq!(removed["name"], "catJAM");

    assert!(env.shutdown().await.is_clean());
}
