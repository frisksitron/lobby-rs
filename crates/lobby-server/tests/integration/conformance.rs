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
        c.ws.ping_interval = Duration::from_millis(200);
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
