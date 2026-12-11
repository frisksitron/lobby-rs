//! `lobby-push`: stateless FCM wake-up relay binary.

use std::{net::SocketAddr, path::PathBuf};

use anyhow::Context as _;
use lobby_push::{DEFAULT_FCM_BASE, RelayConfig, RelayState, ServiceAccount, router};
use tokio::net::TcpListener;
use tracing::info;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let bind: SocketAddr = std::env::var("LOBBY_PUSH_BIND")
        .unwrap_or_else(|_| "127.0.0.1:8090".to_owned())
        .parse()
        .context("invalid LOBBY_PUSH_BIND")?;
    let creds_path = PathBuf::from(
        std::env::var("LOBBY_PUSH_CREDENTIALS_FILE")
            .context("LOBBY_PUSH_CREDENTIALS_FILE must point to a Firebase service account JSON")?,
    );
    let fcm_base =
        std::env::var("LOBBY_PUSH_FCM_BASE").unwrap_or_else(|_| DEFAULT_FCM_BASE.to_owned());
    let token_uri_override = std::env::var("LOBBY_PUSH_TOKEN_URI").ok();

    let account = ServiceAccount::from_file(&creds_path)?;
    let project_id = account.project_id.clone();
    let cfg = RelayConfig {
        bind,
        fcm_base,
        token_uri_override,
    };
    let state = RelayState::new(account, &cfg)?;
    let listener = TcpListener::bind(cfg.bind)
        .await
        .with_context(|| format!("bind {}", cfg.bind))?;
    info!(%bind, %project_id, "lobby-push listening");

    axum::serve(
        listener,
        router(state).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await
    .context("server error")?;
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {}
        () = terminate => {}
    }
    info!("shutting down lobby-push");
}
