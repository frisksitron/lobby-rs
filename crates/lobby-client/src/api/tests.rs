use lobby_protocol::RefreshToken;

use super::*;
use crate::{
    MemoryTokenStore, TokenStore as _,
    testing::{FakeBehavior, FakeLobby, LobbyInfoReply, Observed, RefreshReply},
};

fn expiring(tag: &str, access_in: Duration) -> SessionTokens {
    SessionTokens {
        access_token: AccessToken::new(format!("access-{tag}")),
        access_expires_at: UnixMs::now().saturating_add(access_in),
        refresh_token: RefreshToken::new(format!("refresh-{tag}")),
        refresh_expires_at: UnixMs::now().saturating_add(Duration::from_secs(86_400)),
    }
}

fn api_for(fake: &FakeLobby, store: &MemoryTokenStore) -> Arc<ApiClient> {
    crate::client::ensure_tls_provider();
    Arc::new(ApiClient::new(
        reqwest::Client::new(),
        reqwest::Client::new(),
        fake.origin(),
        Keychain::new(Arc::new(store.clone())),
    ))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ten_concurrent_callers_cause_one_refresh() {
    let mut fake = FakeLobby::start(FakeBehavior::default()).await;
    let store = MemoryTokenStore::new();
    store
        .save(&fake.origin(), &expiring("old", Duration::from_secs(10)))
        .unwrap();
    let api = api_for(&fake, &store);
    let calls = (0..10).map(|_| {
        let api = api.clone();
        tokio::spawn(async move { api.access_token().await })
    });
    let tokens: Vec<_> = futures_util::future::join_all(calls)
        .await
        .into_iter()
        .map(|r| r.unwrap().unwrap().0)
        .collect();
    assert!(
        tokens.iter().all(|t| *t == tokens[0]),
        "everyone sees the fresh pair"
    );
    assert_ne!(tokens[0].expose(), "access-old");
    assert_eq!(fake.next_observed().await, Observed::RefreshRequested);
    assert_eq!(
        fake.observed_now(),
        Vec::<Observed>::new(),
        "exactly one refresh"
    );
    assert_eq!(store.peek(&fake.origin()).unwrap().access_token, tokens[0]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_401_or_403_from_refresh_clears_the_tokens() {
    for (reply, cleared) in [
        (RefreshReply::Status(503), false),
        (RefreshReply::Status(500), false),
        (RefreshReply::Status(401), true),
        (RefreshReply::Status(403), true),
    ] {
        let fake = FakeLobby::start(FakeBehavior {
            refresh: reply.clone(),
            ..FakeBehavior::default()
        })
        .await;
        let store = MemoryTokenStore::new();
        store
            .save(&fake.origin(), &expiring("old", Duration::from_secs(1)))
            .unwrap();
        let api = api_for(&fake, &store);
        let err = api.access_token().await.unwrap_err();
        assert_eq!(store.peek(&fake.origin()).is_none(), cleared, "{reply:?}");
        assert_eq!(
            err.kind == ApiKind::SessionExpired,
            cleared,
            "{reply:?}: {err:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_response_over_the_size_limit_is_refused() {
    let behavior = FakeBehavior {
        lobby_info: LobbyInfoReply::Oversized,
        ..FakeBehavior::default()
    };
    let fake = FakeLobby::start(behavior).await;
    crate::client::ensure_tls_provider();
    let err = lobby_info(&reqwest::Client::new(), &fake.origin())
        .await
        .unwrap_err();
    assert_eq!(err.kind, ApiKind::Decode, "{err:?}");
    assert_eq!(err.status, Some(200));
}
