//! Push subscription storage, wake-up delivery rules, single-message hydration, REST reply send,
//! and automatic stale-subscription cleanup on HTTP 410 Gone.

use std::{
    sync::{
        Arc,
        atomic::{AtomicU16, Ordering},
    },
    time::Duration,
};

use axum::{Json, Router, extract::State, http::StatusCode, routing::post};
use lobby_protocol::{PushWakeup, PushWakeupKind};
use lobby_server::testing::TestServer;
use serde_json::json;
use tokio::{net::TcpListener, sync::mpsc};

use crate::common::{self, admission};

struct MockRelay {
    url: String,
    rx: mpsc::UnboundedReceiver<PushWakeup>,
    status: Arc<AtomicU16>,
    shutdown: tokio::sync::oneshot::Sender<()>,
    task: tokio::task::JoinHandle<()>,
}

impl MockRelay {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = mpsc::unbounded_channel();
        let status = Arc::new(AtomicU16::new(200));
        let st = status.clone();
        let app = Router::new()
            .route(
                "/fcm",
                post(
                    |State((tx, status)): State<(
                        mpsc::UnboundedSender<PushWakeup>,
                        Arc<AtomicU16>,
                    )>,
                     Json(wakeup): Json<PushWakeup>| async move {
                        let _ = tx.send(wakeup);
                        StatusCode::from_u16(status.load(Ordering::Relaxed))
                            .unwrap_or(StatusCode::OK)
                    },
                ),
            )
            .with_state((tx, st));
        let (shutdown, stop_rx) = tokio::sync::oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async {
                    let _ = stop_rx.await;
                })
                .await;
        });
        Self {
            url: format!("http://{addr}/fcm"),
            rx,
            status,
            shutdown,
            task,
        }
    }

    async fn next(&mut self) -> PushWakeup {
        tokio::time::timeout(common::WAIT, self.rx.recv())
            .await
            .unwrap_or_else(|_| panic!("push wake-up within {:?}", common::WAIT))
            .expect("relay channel open")
    }

    async fn assert_quiet(&mut self) {
        let res = tokio::time::timeout(Duration::from_millis(250), self.rx.recv()).await;
        assert!(res.is_err(), "expected no push wake-up, got {res:?}");
    }

    async fn stop(self) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
    }
}

async fn put_sub(
    env: &TestServer,
    token: &str,
    device_id: &str,
    endpoint: &str,
    push_token: &str,
    level: &str,
) -> common::HttpResponse {
    let bearer = format!("Bearer {token}");
    common::http(
        env.addr,
        "PUT",
        "/api/v1/push/subscription",
        &[
            ("Content-Type", "application/json"),
            ("Authorization", bearer.as_str()),
        ],
        &json!({
            "deviceId": device_id,
            "endpoint": endpoint,
            "token": push_token,
            "level": level,
        })
        .to_string(),
    )
    .await
}

async fn send_rest(
    env: &TestServer,
    token: &str,
    nonce: &str,
    content: &str,
    reply_to: Option<i64>,
) -> common::HttpResponse {
    let mut body = json!({ "nonce": nonce, "content": content });
    if let Some(id) = reply_to {
        body["replyTo"] = json!(id);
    }
    admission::post_auth(env, "/api/v1/messages", token, &body).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mentions_replies_levels_online_suppression_and_gone_cleanup() {
    let env = TestServer::start_with_members(&["alice", "bob"], |_| {}).await;
    let mut relay = MockRelay::start().await;

    let alice = common::sign_in(&env, "alice").await;
    let bob = common::sign_in(&env, "bob").await;
    let alice_tok = common::access(&alice);
    let bob_tok = common::access(&bob);

    // Register Bob's phone with default "mentions" level while Bob is offline.
    let res = put_sub(
        &env,
        &bob_tok,
        "dev_bob_phone",
        &relay.url,
        "fcm_bob_1",
        "mentions",
    )
    .await;
    assert_eq!(res.status, 204, "{}", res.body);

    // Plain message from Alice: Bob is on "mentions", so no wake-up.
    let plain = send_rest(&env, &alice_tok, "nonce_0000000000000001", "hello", None).await;
    assert_eq!(plain.status, 201, "{}", plain.body);
    relay.assert_quiet().await;

    // Mention @bob: triggers Mention wake-up with message_id and zero content.
    let mention = send_rest(
        &env,
        &alice_tok,
        "nonce_0000000000000002",
        "hey @bob check this",
        None,
    )
    .await;
    assert_eq!(mention.status, 201, "{}", mention.body);
    let mention_id = mention.json()["id"].as_i64().unwrap();
    let w = relay.next().await;
    assert_eq!(w.token.expose(), "fcm_bob_1");
    assert_eq!(w.kind, PushWakeupKind::Mention);
    assert_eq!(w.message_id.unwrap().get(), mention_id);

    // Bob hydrates the single message via GET /api/v1/messages/{id}.
    let bearer = format!("Bearer {bob_tok}");
    let fetched = common::http(
        env.addr,
        "GET",
        &format!("/api/v1/messages/{mention_id}"),
        &[("Authorization", bearer.as_str())],
        "",
    )
    .await;
    assert_eq!(fetched.status, 200, "{}", fetched.body);
    assert_eq!(fetched.json()["content"], "hey @bob check this");

    // Bob sends a message, then Alice replies directly to it -> Reply wake-up even under Mentions.
    let bobs_msg = send_rest(&env, &bob_tok, "nonce_0000000000000003", "my msg", None).await;
    assert_eq!(bobs_msg.status, 201, "{}", bobs_msg.body);
    let bobs_msg_id = bobs_msg.json()["id"].as_i64().unwrap();
    let reply = send_rest(
        &env,
        &alice_tok,
        "nonce_0000000000000004",
        "agreed",
        Some(bobs_msg_id),
    )
    .await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    let reply_id = reply.json()["id"].as_i64().unwrap();
    let w = relay.next().await;
    assert_eq!(w.kind, PushWakeupKind::Reply);
    assert_eq!(w.message_id.unwrap().get(), reply_id);

    // Switch Bob to "all": plain message now triggers Message wake-up.
    let res = put_sub(
        &env,
        &bob_tok,
        "dev_bob_phone",
        &relay.url,
        "fcm_bob_1",
        "all",
    )
    .await;
    assert_eq!(res.status, 204);
    let m_all = send_rest(&env, &alice_tok, "nonce_0000000000000005", "ping", None).await;
    assert_eq!(m_all.status, 201);
    let w = relay.next().await;
    assert_eq!(w.kind, PushWakeupKind::Message);

    // When Bob connects Online on SSE, push is suppressed.
    let (mut bob_sse, _) = common::connect_sse(env.addr, &bob_tok).await;
    let m_sup = send_rest(
        &env,
        &alice_tok,
        "nonce_0000000000000006",
        "hey @bob online",
        None,
    )
    .await;
    assert_eq!(m_sup.status, 201);
    relay.assert_quiet().await;

    // When Bob goes Idle, push fires again!
    let res = common::req_auth_json(
        env.addr,
        "PUT",
        &format!("/api/v1/connections/{}/presence", bob_sse.conn_id),
        &bob_tok,
        &json!({ "presence": "idle" }),
    )
    .await;
    assert_eq!(res.status, 204, "{}", res.body);
    let _ = common::next_of(&mut bob_sse, "member_upsert").await;
    let m_idle = send_rest(
        &env,
        &alice_tok,
        "nonce_0000000000000007",
        "hey @bob idle",
        None,
    )
    .await;
    assert_eq!(m_idle.status, 201);
    let w = relay.next().await;
    assert_eq!(w.kind, PushWakeupKind::Mention);

    // When Bob sets DND, push is suppressed.
    let res = common::req_auth_json(
        env.addr,
        "PUT",
        &format!("/api/v1/connections/{}/presence", bob_sse.conn_id),
        &bob_tok,
        &json!({ "presence": "dnd" }),
    )
    .await;
    assert_eq!(res.status, 204, "{}", res.body);
    let _ = common::next_of(&mut bob_sse, "member_upsert").await;
    let m_dnd = send_rest(
        &env,
        &alice_tok,
        "nonce_0000000000000008",
        "hey @bob dnd",
        None,
    )
    .await;
    assert_eq!(m_dnd.status, 201);
    relay.assert_quiet().await;

    // Disconnect Bob so he is Offline again, then test Muted -> silent.
    drop(bob_sse);
    tokio::time::timeout(common::WAIT, async {
        while env.server.counts().online > 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("bob should go offline after dropping SSE stream");
    let res = put_sub(
        &env,
        &bob_tok,
        "dev_bob_phone",
        &relay.url,
        "fcm_bob_1",
        "muted",
    )
    .await;
    assert_eq!(res.status, 204);
    let m_muted = send_rest(
        &env,
        &alice_tok,
        "nonce_0000000000000009",
        "@everyone hello",
        None,
    )
    .await;
    assert_eq!(m_muted.status, 201);
    relay.assert_quiet().await;

    // Re-enable "mentions", make relay return 410 Gone -> server deletes stale subscription!
    let res = put_sub(
        &env,
        &bob_tok,
        "dev_bob_phone",
        &relay.url,
        "fcm_bob_1",
        "mentions",
    )
    .await;
    assert_eq!(res.status, 204);
    relay.status.store(410, Ordering::Relaxed);
    let _ = send_rest(
        &env,
        &alice_tok,
        "nonce_0000000000000010",
        "@bob gone",
        None,
    )
    .await;
    let _ = relay.next().await;
    // Wait deterministically for the stale-subscription drainer to remove the row, then verify
    // the next mention sends nothing.
    tokio::time::timeout(common::WAIT, async {
        while env.server.push_subscription_count().await > 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("stale push subscription should be deleted after 410 Gone");
    relay.status.store(200, Ordering::Relaxed);
    let _ = send_rest(
        &env,
        &alice_tok,
        "nonce_0000000000000011",
        "@bob after gone",
        None,
    )
    .await;
    relay.assert_quiet().await;

    relay.stop().await;
    assert!(env.shutdown().await.is_clean());
}
