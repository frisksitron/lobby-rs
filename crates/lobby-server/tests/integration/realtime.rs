//! SSE `ready`, presence, replacement, chat commands, search, emotes, and history over real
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
    let (mut a, ready) = connect_sse(env.addr, &access(&alice)).await;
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
    let (b, ready_b) = connect_sse(env.addr, &access(&bob)).await;
    assert_eq!(
        member_names(&ready_b)[..2],
        [
            ("alice".into(), "online".into()),
            ("bob".into(), "online".into())
        ]
    );
    let up = next_of(&mut a, "member_upsert").await;
    assert_eq!(up["member"]["username"], "bob");
    assert_eq!(up["member"]["presence"], "online");

    drop(b);
    let down = next_of(&mut a, "member_upsert").await;
    assert_eq!(down["member"]["username"], "bob");
    assert_eq!(down["member"]["presence"], "offline");
    assert!(env.shutdown().await.is_clean());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn same_session_replaces_while_distinct_sessions_stay_connected() {
    let env = TestServer::start_with_members(&["alice", "bob"], |_| {}).await;
    let (mut watcher, _) = connect_sse(env.addr, &access(&sign_in(&env, "bob").await)).await;
    let session_a = sign_in(&env, "alice").await;
    let tok_a = access(&session_a);
    let (mut first, _) = connect_sse(env.addr, &tok_a).await;
    assert_eq!(
        next_of(&mut watcher, "member_upsert").await["member"]["presence"],
        "online"
    );

    // Reconnecting with the same session token replaces the older stream with `replaced`.
    let (device_a, ready) = connect_sse(env.addr, &tok_a).await;
    assert_eq!(member_names(&ready)[0], ("alice".into(), "online".into()));
    assert_eq!(expect_closed(&mut first).await, "replaced");
    expect_quiet(&mut watcher, Duration::from_millis(200)).await;
    assert_eq!(env.server.counts().online, 2);

    // Signing in on a second device (distinct session) keeps both devices connected and in sync.
    let session_b = sign_in(&env, "alice").await;
    let (mut device_b, ready_b) = connect_sse(env.addr, &access(&session_b)).await;
    assert_eq!(member_names(&ready_b)[0], ("alice".into(), "online".into()));
    assert_eq!(env.server.counts().connections, 3);
    assert_eq!(env.server.counts().online, 2);

    // A chat message sent from device A reaches device B and other Members live.
    let sent = send_and_confirm(env.addr, &tok_a, "from desktop").await;
    let echoed = next_chat_event(&mut device_b, "created").await;
    assert_eq!(echoed["event"]["message"]["id"], sent["id"]);
    assert_eq!(echoed["event"]["message"]["content"], "from desktop");
    let seen_by_bob = next_chat_event(&mut watcher, "created").await;
    assert_eq!(seen_by_bob["event"]["message"]["id"], sent["id"]);

    // Closing device A keeps Alice online while device B is still connected.
    drop(device_a);
    expect_quiet(&mut watcher, Duration::from_millis(200)).await;
    assert_eq!(env.server.counts().online, 2);

    // Closing the last device takes Alice offline.
    drop(device_b);
    let down = next_of(&mut watcher, "member_upsert").await;
    assert_eq!(down["member"]["username"], "alice");
    assert_eq!(down["member"]["presence"], "offline");
    assert!(env.shutdown().await.is_clean());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn events_and_heartbeat_refuse_expired_or_foreign_tokens() {
    let short = TestServer::start_with_members(&["alice"], |c| {
        c.auth.access_ttl = Duration::from_millis(300);
    })
    .await;
    let stale = access(&sign_in(&short, "alice").await);
    tokio::time::sleep(Duration::from_millis(400)).await;
    let res = get_auth(short.addr, "/api/v1/events", &stale).await;
    assert_envelope(&res, 401, "AUTH_EXPIRED");
    assert!(short.shutdown().await.is_clean());

    let env = TestServer::start_with_members(&["alice", "bob"], |_| {}).await;
    let alice_tok = access(&sign_in(&env, "alice").await);
    let bob_tok = access(&sign_in(&env, "bob").await);
    let (a, _) = connect_sse(env.addr, &alice_tok).await;
    // Bob cannot heartbeat Alice's connection.
    let res = req_auth_empty(
        env.addr,
        "POST",
        &format!("/api/v1/connections/{}/heartbeat", a.conn_id),
        &bob_tok,
    )
    .await;
    assert_envelope(&res, 410, "CONNECTION_CLOSED");
    assert!(env.shutdown().await.is_clean());
}

async fn member(env: &TestServer, name: &str) -> (SseClient, String) {
    let token = access(&sign_in(env, name).await);
    let (sse, _) = connect_sse(env.addr, &token).await;
    (sse, token)
}

/// No send slot comes back within a test, however slowly its sends reach the Lobby.
const SEND_EVERY_NEVER: Duration = Duration::from_secs(3600);

/// The send throttle is part of what `http.rate_limits` switches: back to back sends all go
/// through with it off; with it on, a burst of five does, and the sixth is refused with when
/// to try again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_send_throttle_follows_the_rate_limits_switch() {
    let env = TestServer::start_with_members(&["alice"], |_| {}).await;
    let (_sse, token) = member(&env, "alice").await;
    for i in 0..7 {
        send_and_confirm(env.addr, &token, &format!("quick {i}")).await;
    }
    assert!(env.shutdown().await.is_clean());

    let env = TestServer::start_with_members(&["alice"], |c| {
        c.http.rate_limits = true;
        c.events.send_every = SEND_EVERY_NEVER;
    })
    .await;
    let (_sse, token) = member(&env, "alice").await;
    for i in 0..5 {
        send_and_confirm(env.addr, &token, &format!("quick {i}")).await;
    }
    let refused = send_message_http(env.addr, &token, &nonce(), "quick 5", &[]).await;
    assert_envelope(&refused, 429, "RATE_LIMITED");
    let after = refused.json()["error"]["retryAfterMs"].as_u64().unwrap();
    assert!(
        after > 0 && u128::from(after) <= SEND_EVERY_NEVER.as_millis(),
        "{}",
        refused.body
    );
    assert!(env.shutdown().await.is_clean());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn message_send_validation_table() {
    let env = TestServer::start_with_members(&["alice"], |_| {}).await;
    let (_sse, token) = member(&env, "alice").await;
    let too_many: Vec<String> = (0..11).map(|i| format!("blb_{i:024x}")).collect();
    let cases = [
        (
            json!({"nonce": "short", "content": "hi"}),
            400,
            "INVALID_REQUEST",
            "nonce: invalid SendNonce: expected 16-64 characters of [A-Za-z0-9_-]",
        ),
        (
            json!({"nonce": nonce(), "content": "hi", "attachmentIds": too_many}),
            400,
            "INVALID_REQUEST",
            "Too many attachments",
        ),
        (
            json!({"nonce": nonce(), "content": "x".repeat(8001)}),
            400,
            "MESSAGE_TOO_LONG",
            "Message is too long",
        ),
        (
            json!({"nonce": nonce(), "content": " \n\t "}),
            400,
            "INVALID_REQUEST",
            "Message is empty",
        ),
        (
            json!({"nonce": nonce(), "content": ">".repeat(100)}),
            400,
            "MESSAGE_TOO_NESTED",
            "Message is nested too deeply",
        ),
        (
            json!({"nonce": nonce(), "content": "x", "attachmentIds": ["blb_2582c529769d2a353bd49743"]}),
            400,
            "ATTACHMENT_INVALID",
            "One or more attachments are no longer available",
        ),
    ];
    for (body, status, code, message) in cases {
        let res = req_auth_json(env.addr, "POST", "/api/v1/messages", &token, &body).await;
        assert_envelope(&res, status, code);
        assert_eq!(res.json()["error"]["message"], message, "{body}");
    }
    let bad_json = http(
        env.addr,
        "POST",
        "/api/v1/messages",
        &[
            ("Content-Type", "application/json"),
            ("Authorization", &format!("Bearer {token}")),
        ],
        "{nope",
    )
    .await;
    assert_envelope(&bad_json, 400, "INVALID_REQUEST");

    let max_ok = send_and_confirm(env.addr, &token, &"y".repeat(8000)).await;
    assert_eq!(max_ok["content"].as_str().unwrap().len(), 8000);
    assert!(env.shutdown().await.is_clean());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn messages_are_stored_as_typed_broadcast_to_all_and_duplicate_nonce_is_idempotent() {
    let env = TestServer::start_with_members(&["alice", "bob"], |_| {}).await;
    let (mut a, token) = member(&env, "alice").await;
    let (mut b, _) = member(&env, "bob").await;
    next_of(&mut a, "member_upsert").await;

    let idemp = nonce();
    let raw = "**hi** <script>alert(1)</script>\n- a";
    let res = send_message_http(env.addr, &token, &idemp, raw, &[]).await;
    assert_eq!(res.status, 201, "{}", res.body);
    let mine = next_chat_event(&mut a, "created").await["event"]["message"].clone();
    let theirs = next_chat_event(&mut b, "created").await["event"]["message"].clone();
    assert_eq!(mine, theirs, "one shape, one serialization, for everyone");
    assert_eq!(mine["nonce"], idemp.as_str());
    assert_eq!(mine["content"], raw);
    assert_eq!(mine["author"]["username"], "alice");

    let dup = send_message_http(env.addr, &token, &idemp, "different text, same nonce", &[]).await;
    assert_eq!(dup.status, 200, "{}", dup.body);
    assert_eq!(dup.json(), mine);
    expect_quiet(&mut b, Duration::from_millis(300)).await;
    let page = get_auth(env.addr, "/api/v1/messages", &token).await.json();
    assert_eq!(page["messages"].as_array().unwrap().len(), 1);

    // A fresh SSE connection's `ready` carries cursor 1 and `reset`.
    let (_c, ready) = connect_sse(env.addr, &access(&sign_in(&env, "bob").await)).await;
    assert_eq!(ready["cursor"], 1);
    assert_eq!(ready["sync"]["kind"], "reset");
    assert!(env.shutdown().await.is_clean());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn history_pages_in_both_directions() {
    let env = TestServer::start_with_members(&["alice", "bob"], |_| {}).await;
    let token = access(&sign_in(&env, "alice").await);
    let bob_tok = access(&sign_in(&env, "bob").await);
    for i in 1..=7 {
        let sender = if i % 2 == 0 { &bob_tok } else { &token };
        send_and_confirm(env.addr, sender, &format!("{i}")).await;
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
    let alice_tok = access(&alice_auth);
    let bob_tok = access(&bob_auth);
    let (mut a, _) = connect_sse(env.addr, &alice_tok).await;
    let (mut b, _) = connect_sse(env.addr, &bob_tok).await;
    let _ = next_of(&mut a, "member_upsert").await;

    let first = send_and_confirm(env.addr, &alice_tok, "hello world").await;
    let first_id = first["id"].as_i64().unwrap();
    let _ = next_chat_event(&mut a, "created").await;
    let _ = next_chat_event(&mut b, "created").await;

    let reply_res = req_auth_json(
        env.addr,
        "POST",
        "/api/v1/messages",
        &bob_tok,
        &json!({ "nonce": "reply-nonce-0001", "content": "hi back", "replyTo": first_id }),
    )
    .await;
    assert_eq!(reply_res.status, 201, "{}", reply_res.body);
    let reply = next_chat_event(&mut a, "created").await["event"]["message"].clone();
    let reply_id = reply["id"].as_i64().unwrap();
    let _ = next_chat_event(&mut b, "created").await;
    assert_eq!(reply["replyTo"]["id"], first_id);
    assert_eq!(reply["replyTo"]["author"]["username"], "alice");
    assert_eq!(reply["replyTo"]["content"], "hello world");
    assert!(reply["replyTo"]["deleted"].is_null());

    // Bob reacts with thumbs up; idempotent second add emits only one event.
    let react_path = format!("/api/v1/messages/{reply_id}/reactions");
    for _ in 0..2 {
        let res = req_auth_json(
            env.addr,
            "PUT",
            &react_path,
            &bob_tok,
            &json!({ "emoji": "👍", "active": true }),
        )
        .await;
        assert_eq!(res.status, 204, "{}", res.body);
    }
    let ev = next_chat_event(&mut a, "reaction_set").await;
    let _ = next_chat_event(&mut b, "reaction_set").await;
    assert_eq!(
        ev["event"],
        json!({
            "kind": "reaction_set",
            "messageId": reply_id,
            "userId": &bob_id,
            "emoji": "👍",
            "active": true
        })
    );

    // Alice also reacts, then Bob removes his reaction.
    let res = req_auth_json(
        env.addr,
        "PUT",
        &react_path,
        &alice_tok,
        &json!({ "emoji": "👍", "active": true }),
    )
    .await;
    assert_eq!(res.status, 204, "{}", res.body);
    let ev = next_chat_event(&mut b, "reaction_set").await;
    let _ = next_chat_event(&mut a, "reaction_set").await;
    assert_eq!(ev["event"]["userId"], alice_id.as_str());
    assert_eq!(ev["event"]["active"], true);

    let res = req_auth_json(
        env.addr,
        "PUT",
        &react_path,
        &bob_tok,
        &json!({ "emoji": "👍", "active": false }),
    )
    .await;
    assert_eq!(res.status, 204, "{}", res.body);
    let ev = next_chat_event(&mut a, "reaction_set").await;
    assert_eq!(ev["event"]["userId"], bob_id.as_str());
    assert_eq!(ev["event"]["active"], false);

    // Deleting the original marks the reply quote as deleted and strips its content.
    let del = req_auth_empty(
        env.addr,
        "DELETE",
        &format!("/api/v1/messages/{first_id}"),
        &alice_tok,
    )
    .await;
    assert_eq!(del.status, 204, "{}", del.body);
    let _ = next_chat_event(&mut b, "deleted").await;

    let page = get_auth(env.addr, "/api/v1/messages", &bob_tok)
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
    let bob_token = access(&bob_auth);
    let (mut a, _) = connect_sse(env.addr, &alice_token).await;
    let (mut b, _) = connect_sse(env.addr, &bob_token).await;
    let _ = next_of(&mut a, "member_upsert").await;

    let m1 = send_and_confirm(
        env.addr,
        &alice_token,
        "Deploying the rocket engine tonight",
    )
    .await;
    let m1_id = m1["id"].as_i64().unwrap();
    let _ = next_chat_event(&mut b, "created").await;

    let m2 = send_and_confirm(env.addr, &bob_token, "Rocket fuel looks nominal").await;
    let m2_id = m2["id"].as_i64().unwrap();
    let _ = next_chat_event(&mut a, "created").await;

    let m3 = send_and_confirm(env.addr, &alice_token, "See foo-bar (alpha) OR NOT *").await;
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

    // Editing updates search: old term disappears, new term matches.
    let edit = req_auth_json(
        env.addr,
        "PATCH",
        &format!("/api/v1/messages/{m1_id}"),
        &alice_token,
        &json!({ "content": "Deploying the turbine tonight" }),
    )
    .await;
    assert_eq!(edit.status, 204, "{}", edit.body);
    let _ = next_chat_event(&mut b, "edited").await;

    let old_term = get_auth(env.addr, "/api/v1/messages/search?q=engine", &alice_token)
        .await
        .json();
    assert_eq!(old_term["messages"], json!([]));

    let new_term = get_auth(env.addr, "/api/v1/messages/search?q=turbine", &alice_token)
        .await
        .json();
    assert_eq!(new_term["messages"][0]["id"], m1_id);

    // Deleting removes the Message from search results.
    let del = req_auth_empty(
        env.addr,
        "DELETE",
        &format!("/api/v1/messages/{m1_id}"),
        &alice_token,
    )
    .await;
    assert_eq!(del.status, 204, "{}", del.body);
    let _ = next_chat_event(&mut b, "deleted").await;

    let after_del = get_auth(env.addr, "/api/v1/messages/search?q=turbine", &alice_token)
        .await
        .json();
    assert_eq!(after_del["messages"], json!([]));

    // Punctuation and operators never cause a 500 or syntax error.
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

    let (mut a, _) = connect_sse(env.addr, &alice_token).await;

    // Any Member can add a 7TV emote; connected clients get emote_upsert.
    let add = req_auth_json(
        env.addr,
        "POST",
        "/api/v1/emotes",
        &alice_token,
        &json!({
            "name": "catJAM",
            "sevenTvId": "01F6MQ33FG000FFJ97ZB8MWV52",
            "width": 64,
            "height": 64,
            "animated": true
        }),
    )
    .await;
    assert_eq!(add.status, 201, "{}", add.body);
    let upsert = next_of(&mut a, "emote_upsert").await;
    assert_eq!(upsert["emote"]["name"], "catJAM");
    assert_eq!(upsert["emote"]["sevenTvId"], "01F6MQ33FG000FFJ97ZB8MWV52");

    // Duplicate name (case-insensitive) is rejected with CONFLICT / EMOTE_NAME_TAKEN.
    let dup = req_auth_json(
        env.addr,
        "POST",
        "/api/v1/emotes",
        &bob_token,
        &json!({
            "name": "catjam",
            "sevenTvId": "01F6MQ33FG000FFJ97ZB8MWV52",
            "width": 64,
            "height": 64,
            "animated": true
        }),
    )
    .await;
    assert_envelope(&dup, 409, "CONFLICT");
    assert_eq!(dup.json()["error"]["detail"], "EMOTE_NAME_TAKEN");

    // Newly connecting Members receive existing emotes in ready.
    let (mut b, b_ready) = connect_sse(env.addr, &bob_token).await;
    let _ = next_of(&mut a, "member_upsert").await;
    assert_eq!(b_ready["emotes"][0]["name"], "catJAM");

    // 7TV emotes work as message reactions using the `7tv:<id>` key.
    let msg = send_and_confirm(env.addr, &alice_token, "vibes :catJAM:").await;
    let msg_id = msg["id"].as_i64().unwrap();
    let _ = next_chat_event(&mut b, "created").await;

    let react = req_auth_json(
        env.addr,
        "PUT",
        &format!("/api/v1/messages/{msg_id}/reactions"),
        &bob_token,
        &json!({
            "emoji": "7tv:01F6MQ33FG000FFJ97ZB8MWV52",
            "active": true
        }),
    )
    .await;
    assert_eq!(react.status, 204, "{}", react.body);
    let updated = next_chat_event(&mut a, "reaction_set").await;
    assert_eq!(updated["event"]["emoji"], "7tv:01F6MQ33FG000FFJ97ZB8MWV52");

    // Any Member can remove an emote; everyone receives emote_removed.
    let del = req_auth_empty(env.addr, "DELETE", "/api/v1/emotes/catJAM", &bob_token).await;
    assert_eq!(del.status, 204, "{}", del.body);
    let removed = next_of(&mut a, "emote_removed").await;
    assert_eq!(removed["name"], "catJAM");

    assert!(env.shutdown().await.is_clean());
}
