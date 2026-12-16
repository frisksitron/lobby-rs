//! Stateless FCM wake-up relay for Lobby.
//!
//! Accepts opaque [`lobby_protocol::PushWakeup`] JSON payloads at `POST /fcm`, signs Google OAuth2
//! RS256 JWTs with `graviola` from a Firebase Service Account JSON file, and forwards high-priority
//! data-only messages to FCM HTTP v1. Holds no database and sees no chat text, usernames or Lobby
//! addresses.

use std::{
    collections::{HashMap, VecDeque},
    net::{IpAddr, SocketAddr},
    path::Path,
    sync::{Arc, Mutex as StdMutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use axum::{
    Json, Router,
    extract::{ConnectInfo, State},
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::{get, post},
};
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use graviola::signing::rsa::SigningKey;
use lobby_protocol::{PushWakeup, limits};
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, Semaphore};
use tower_http::limit::RequestBodyLimitLayer;
use tracing::{info, warn};
use zeroize::Zeroizing;

pub const DEFAULT_TOKEN_URI: &str = "https://oauth2.googleapis.com/token";
pub const DEFAULT_FCM_BASE: &str = "https://fcm.googleapis.com";
const FCM_SCOPE: &str = "https://www.googleapis.com/auth/firebase.messaging";
const JWT_LIFETIME_SECS: u64 = 3600;
const TOKEN_REFRESH_LEAD: Duration = Duration::from_secs(300);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const HANDLER_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_BODY_BYTES: usize = 4 * 1024;
const MAX_IN_FLIGHT: usize = 64;
const RATE_WINDOW: Duration = Duration::from_secs(60);
const MAX_PER_TOKEN_PER_MIN: usize = 30;
const MAX_PER_IP_PER_MIN: usize = 240;
const RATE_TABLE_MAX_KEYS: usize = 4096;

#[derive(Debug, thiserror::Error)]
pub enum RelayError {
    #[error("cannot read service account file: {0}")]
    ReadCredentials(#[source] std::io::Error),
    #[error("invalid service account JSON: {0}")]
    ParseCredentials(#[source] serde_json::Error),
    #[error("invalid service account credentials: {0}")]
    InvalidCredentials(String),
    #[error("could not build HTTP client: {0}")]
    HttpClient(#[source] reqwest::Error),
    #[error("JWT signing failed: {0}")]
    Sign(String),
    #[error("OAuth2 token request failed: {0}")]
    OAuth(String),
}

#[derive(Debug, Clone)]
pub struct RelayConfig {
    pub bind: SocketAddr,
    pub fcm_base: String,
    pub token_uri_override: Option<String>,
}

impl Default for RelayConfig {
    fn default() -> Self {
        Self {
            bind: SocketAddr::from(([127, 0, 0, 1], 8090)),
            fcm_base: DEFAULT_FCM_BASE.to_owned(),
            token_uri_override: None,
        }
    }
}

fn deserialize_zeroizing<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Zeroizing<String>, D::Error> {
    String::deserialize(deserializer).map(Zeroizing::new)
}

#[derive(Deserialize)]
struct ServiceAccountJson {
    project_id: String,
    client_email: String,
    #[serde(deserialize_with = "deserialize_zeroizing")]
    private_key: Zeroizing<String>,
    #[serde(default)]
    token_uri: Option<String>,
}

pub struct ServiceAccount {
    pub project_id: String,
    pub client_email: String,
    pub token_uri: String,
    key: SigningKey,
}

impl ServiceAccount {
    pub fn from_file(path: &Path) -> Result<Self, RelayError> {
        let raw =
            Zeroizing::new(std::fs::read_to_string(path).map_err(RelayError::ReadCredentials)?);
        Self::from_json(&raw)
    }

    pub fn from_json(raw: &str) -> Result<Self, RelayError> {
        let parsed: ServiceAccountJson =
            serde_json::from_str(raw).map_err(RelayError::ParseCredentials)?;
        if parsed.project_id.trim().is_empty() || parsed.client_email.trim().is_empty() {
            return Err(RelayError::InvalidCredentials(
                "project_id and client_email must be non-empty".into(),
            ));
        }
        let der = decode_pkcs8_pem(&parsed.private_key)?;
        let key = SigningKey::from_pkcs8_der(&der)
            .map_err(|e| RelayError::InvalidCredentials(format!("{e:?}")))?;
        Ok(Self {
            project_id: parsed.project_id,
            client_email: parsed.client_email,
            token_uri: parsed
                .token_uri
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| DEFAULT_TOKEN_URI.to_owned()),
            key,
        })
    }

    pub fn from_parts(
        project_id: String,
        client_email: String,
        token_uri: String,
        key: SigningKey,
    ) -> Self {
        Self {
            project_id,
            client_email,
            token_uri,
            key,
        }
    }

    /// Signs a Google OAuth2 RS256 JWT assertion valid for 1 hour.
    pub fn sign_oauth_jwt(&self, now_secs: u64) -> Result<String, RelayError> {
        let header = URL_SAFE_NO_PAD.encode(r#"{"alg":"RS256","typ":"JWT"}"#);
        let claims = serde_json::json!({
            "iss": self.client_email,
            "scope": FCM_SCOPE,
            "aud": self.token_uri,
            "iat": now_secs,
            "exp": now_secs + JWT_LIFETIME_SECS,
        });
        let payload = URL_SAFE_NO_PAD.encode(claims.to_string());
        let signing_input = format!("{header}.{payload}");
        let mut sig_buf = vec![0u8; self.key.modulus_len_bytes()];
        let sig = self
            .key
            .sign_pkcs1_sha256(&mut sig_buf, signing_input.as_bytes())
            .map_err(|e| RelayError::Sign(format!("{e:?}")))?;
        let sig_b64 = URL_SAFE_NO_PAD.encode(sig);
        Ok(format!("{signing_input}.{sig_b64}"))
    }
}

fn decode_pkcs8_pem(pem: &str) -> Result<Zeroizing<Vec<u8>>, RelayError> {
    let mut b64 = Zeroizing::new(String::new());
    let mut inside = false;
    for line in pem.lines() {
        let trimmed = line.trim();
        if trimmed == "-----BEGIN PRIVATE KEY-----" {
            inside = true;
            continue;
        }
        if trimmed == "-----END PRIVATE KEY-----" {
            break;
        }
        if inside {
            b64.push_str(trimmed);
        }
    }
    if b64.is_empty() {
        return Err(RelayError::InvalidCredentials(
            "expected PEM PKCS#8 PRIVATE KEY block".into(),
        ));
    }
    let der = STANDARD
        .decode(b64.as_bytes())
        .map_err(|e| RelayError::InvalidCredentials(e.to_string()))?;
    Ok(Zeroizing::new(der))
}

struct CachedToken {
    access_token: Zeroizing<String>,
    refresh_at: Instant,
}

#[derive(Default)]
struct RateTable {
    entries: HashMap<String, VecDeque<Instant>>,
}

impl RateTable {
    fn check(&mut self, key: &str, limit: usize, now: Instant) -> bool {
        if self.entries.len() >= RATE_TABLE_MAX_KEYS && !self.entries.contains_key(key) {
            self.entries.retain(|_, q| {
                while q
                    .front()
                    .is_some_and(|t| now.saturating_duration_since(*t) >= RATE_WINDOW)
                {
                    q.pop_front();
                }
                !q.is_empty()
            });
            if self.entries.len() >= RATE_TABLE_MAX_KEYS {
                self.entries.clear();
            }
        }
        let q = self.entries.entry(key.to_owned()).or_default();
        while q
            .front()
            .is_some_and(|t| now.saturating_duration_since(*t) >= RATE_WINDOW)
        {
            q.pop_front();
        }
        if q.len() >= limit {
            return false;
        }
        q.push_back(now);
        true
    }
}

#[derive(Clone)]
pub struct RelayState {
    account: Arc<ServiceAccount>,
    fcm_url: String,
    http: reqwest::Client,
    token: Arc<Mutex<Option<CachedToken>>>,
    permits: Arc<Semaphore>,
    ip_rates: Arc<StdMutex<RateTable>>,
    token_rates: Arc<StdMutex<RateTable>>,
}

impl RelayState {
    pub fn new(mut account: ServiceAccount, cfg: &RelayConfig) -> Result<Self, RelayError> {
        let _ = rustls_graviola::default_provider().install_default();
        if let Some(uri) = &cfg.token_uri_override {
            account.token_uri = uri.clone();
        }
        let http = reqwest::Client::builder()
            .tls_backend_rustls()
            .timeout(REQUEST_TIMEOUT)
            .user_agent(concat!("lobby-push/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(RelayError::HttpClient)?;
        let fcm_url = format!(
            "{}/v1/projects/{}/messages:send",
            cfg.fcm_base.trim_end_matches('/'),
            account.project_id
        );
        Ok(Self {
            account: Arc::new(account),
            fcm_url,
            http,
            token: Arc::new(Mutex::new(None)),
            permits: Arc::new(Semaphore::new(MAX_IN_FLIGHT)),
            ip_rates: Arc::new(StdMutex::new(RateTable::default())),
            token_rates: Arc::new(StdMutex::new(RateTable::default())),
        })
    }

    async fn bearer_token(&self, rejected: Option<&str>) -> Result<Zeroizing<String>, RelayError> {
        let mut guard = self.token.lock().await;
        if let Some(cached) = guard.as_ref()
            && Instant::now() < cached.refresh_at
            && rejected != Some(cached.access_token.as_str())
        {
            return Ok(cached.access_token.clone());
        }
        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let assertion = self.account.sign_oauth_jwt(now_secs)?;
        let form_body = format!(
            "grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Ajwt-bearer&assertion={assertion}"
        );
        let res = self
            .http
            .post(&self.account.token_uri)
            .header(
                reqwest::header::CONTENT_TYPE,
                "application/x-www-form-urlencoded",
            )
            .body(form_body)
            .send()
            .await
            .map_err(|e| RelayError::OAuth(e.to_string()))?;
        let status = res.status();
        let body = res
            .text()
            .await
            .map_err(|e| RelayError::OAuth(e.to_string()))?;
        if !status.is_success() {
            return Err(RelayError::OAuth(format!(
                "token endpoint returned {status}: {body}"
            )));
        }
        #[derive(Deserialize)]
        struct TokenResponse {
            #[serde(deserialize_with = "deserialize_zeroizing")]
            access_token: Zeroizing<String>,
            #[serde(default = "default_expires_in")]
            expires_in: u64,
        }
        fn default_expires_in() -> u64 {
            3600
        }
        let parsed: TokenResponse =
            serde_json::from_str(&body).map_err(|e| RelayError::OAuth(e.to_string()))?;
        let ttl = Duration::from_secs(parsed.expires_in).saturating_sub(TOKEN_REFRESH_LEAD);
        let refresh_at = Instant::now() + ttl;
        let token = parsed.access_token.clone();
        *guard = Some(CachedToken {
            access_token: parsed.access_token,
            refresh_at,
        });
        Ok(token)
    }

    async fn send_fcm(&self, token_str: &str, wakeup: &PushWakeup) -> StatusCode {
        let mut data = HashMap::new();
        data.insert(
            "lobbyInstanceId".to_owned(),
            wakeup.lobby_instance_id.as_str().to_owned(),
        );
        data.insert("kind".to_owned(), wakeup.kind.as_str().to_owned());
        if let Some(id) = wakeup.message_id {
            data.insert("messageId".to_owned(), id.get().to_string());
        }
        let payload = FcmEnvelope {
            message: FcmMessage {
                token: token_str,
                android: FcmAndroid { priority: "HIGH" },
                data,
            },
        };

        let mut rejected: Option<Zeroizing<String>> = None;
        for attempt in 0..2 {
            let bearer = match self
                .bearer_token(rejected.as_deref().map(String::as_str))
                .await
            {
                Ok(t) => t,
                Err(e) => {
                    warn!(error = %e, "failed to acquire OAuth2 token for FCM");
                    return StatusCode::BAD_GATEWAY;
                }
            };
            let res = match self
                .http
                .post(&self.fcm_url)
                .bearer_auth(bearer.as_str())
                .json(&payload)
                .send()
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    warn!(error = %e, "FCM request failed");
                    return StatusCode::BAD_GATEWAY;
                }
            };
            let status = res.status();
            if status == StatusCode::UNAUTHORIZED && attempt == 0 {
                rejected = Some(bearer);
                continue;
            }
            if status.is_success() {
                return StatusCode::NO_CONTENT;
            }
            let body = res.text().await.unwrap_or_default();
            if status == StatusCode::NOT_FOUND || body.contains("UNREGISTERED") {
                info!("FCM token unregistered; reporting 410 Gone");
                return StatusCode::GONE;
            }
            if status == StatusCode::BAD_REQUEST {
                warn!(body = %body, "FCM rejected request as invalid");
                return StatusCode::BAD_REQUEST;
            }
            if status == StatusCode::TOO_MANY_REQUESTS {
                return StatusCode::TOO_MANY_REQUESTS;
            }
            warn!(status = status.as_u16(), body = %body, "FCM upstream error");
            return StatusCode::BAD_GATEWAY;
        }
        StatusCode::BAD_GATEWAY
    }
}

#[derive(Serialize)]
struct FcmEnvelope<'a> {
    message: FcmMessage<'a>,
}

#[derive(Serialize)]
struct FcmMessage<'a> {
    token: &'a str,
    android: FcmAndroid,
    data: HashMap<String, String>,
}

#[derive(Serialize)]
struct FcmAndroid {
    priority: &'static str,
}

pub fn router(state: RelayState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/fcm", post(forward_fcm))
        .layer(RequestBodyLimitLayer::new(MAX_BODY_BYTES))
        .with_state(state)
}

async fn health() -> impl IntoResponse {
    (StatusCode::OK, Json(serde_json::json!({ "status": "ok" })))
}

fn client_ip(headers: &HeaderMap, peer: Option<SocketAddr>) -> String {
    let forwarded = headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(',').next())
        .map(str::trim)
        .and_then(|s| s.parse::<IpAddr>().ok());
    let peer_ip = peer.map(|a| a.ip());
    // Trust X-Forwarded-For only when the peer is loopback/private (Caddy reverse proxy).
    let ip = match (peer_ip, forwarded) {
        (Some(p), Some(fwd)) if p.is_loopback() => fwd,
        (Some(p), _) => p,
        (None, Some(fwd)) => fwd,
        (None, None) => return "unknown".to_owned(),
    };
    ip.to_string()
}

async fn forward_fcm(
    State(state): State<RelayState>,
    extensions: axum::http::Extensions,
    headers: HeaderMap,
    Json(wakeup): Json<PushWakeup>,
) -> StatusCode {
    let token = wakeup.token.expose().trim();
    if token.is_empty() || token.len() > limits::PUSH_TOKEN_MAX_LEN {
        return StatusCode::BAD_REQUEST;
    }
    let now = Instant::now();
    let peer = extensions.get::<ConnectInfo<SocketAddr>>().map(|c| c.0);
    let ip = client_ip(&headers, peer);
    {
        let mut ips = state.ip_rates.lock().expect("ip rate table poisoned");
        if !ips.check(&ip, MAX_PER_IP_PER_MIN, now) {
            return StatusCode::TOO_MANY_REQUESTS;
        }
    }
    {
        let mut tokens = state.token_rates.lock().expect("token rate table poisoned");
        if !tokens.check(token, MAX_PER_TOKEN_PER_MIN, now) {
            return StatusCode::TOO_MANY_REQUESTS;
        }
    }
    let Ok(_permit) = state.permits.try_acquire() else {
        return StatusCode::SERVICE_UNAVAILABLE;
    };
    tokio::time::timeout(HANDLER_TIMEOUT, state.send_fcm(token, &wakeup))
        .await
        .unwrap_or(StatusCode::GATEWAY_TIMEOUT)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use graviola::signing::rsa::KeySize;
    use lobby_protocol::{LobbyInstanceId, MessageId, PushWakeupKind};
    use tokio::net::TcpListener;

    use super::*;

    #[tokio::test]
    async fn signs_rs256_jwt_caches_oauth_token_and_maps_unregistered_to_410() {
        let key = SigningKey::generate(KeySize::Rsa2048).unwrap();
        let verifying = key.public_key();

        let oauth_calls = Arc::new(AtomicUsize::new(0));
        let oauth_calls_c = oauth_calls.clone();
        let verify_arc = Arc::new(verifying);

        let fcm_payloads: Arc<Mutex<Vec<serde_json::Value>>> = Arc::new(Mutex::new(Vec::new()));
        let fcm_payloads_c = fcm_payloads.clone();

        let mock_app = Router::new()
            .route(
                "/token",
                post(move |body: String| {
                    let calls = oauth_calls_c.clone();
                    let vk = verify_arc.clone();
                    async move {
                        calls.fetch_add(1, Ordering::SeqCst);
                        let assertion = body
                            .split('&')
                            .find_map(|kv| kv.strip_prefix("assertion="))
                            .expect("assertion form field");
                        let parts: Vec<&str> = assertion.split('.').collect();
                        assert_eq!(parts.len(), 3, "JWT has 3 parts");
                        let sig = URL_SAFE_NO_PAD.decode(parts[2]).unwrap();
                        let input = format!("{}.{}", parts[0], parts[1]);
                        vk.verify_pkcs1_sha256(&sig, input.as_bytes())
                            .expect("RS256 signature verifies");
                        Json(serde_json::json!({
                            "access_token": "mock_access_tok",
                            "expires_in": 3600
                        }))
                    }
                }),
            )
            .route(
                "/v1/projects/lobby-test/messages:send",
                post(move |Json(val): Json<serde_json::Value>| {
                    let payloads = fcm_payloads_c.clone();
                    async move {
                        let tok = val["message"]["token"].as_str().unwrap_or("");
                        payloads.lock().await.push(val.clone());
                        if tok == "dead_token" {
                            (
                                StatusCode::NOT_FOUND,
                                Json(serde_json::json!({
                                    "error": {
                                        "status": "NOT_FOUND",
                                        "details": [{"errorCode": "UNREGISTERED"}]
                                    }
                                })),
                            )
                        } else {
                            (
                                StatusCode::OK,
                                Json(
                                    serde_json::json!({ "name": "projects/lobby-test/messages/1" }),
                                ),
                            )
                        }
                    }
                }),
            );

        let mock_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mock_addr = mock_listener.local_addr().unwrap();
        let mock_task = tokio::spawn(async move {
            let _ = axum::serve(mock_listener, mock_app).await;
        });

        let account = ServiceAccount::from_parts(
            "lobby-test".into(),
            "push@lobby-test.iam.gserviceaccount.com".into(),
            format!("http://{mock_addr}/token"),
            key,
        );
        let cfg = RelayConfig {
            fcm_base: format!("http://{mock_addr}"),
            ..RelayConfig::default()
        };
        let state = RelayState::new(account, &cfg).unwrap();
        let relay_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let relay_addr = relay_listener.local_addr().unwrap();
        let relay_task = tokio::spawn(async move {
            let _ = axum::serve(relay_listener, router(state)).await;
        });

        let client = reqwest::Client::new();
        let instance: LobbyInstanceId = "lby_0123456789abcdef01234567".parse().unwrap();

        // First wake-up -> 204, fetches OAuth token once.
        let r1 = client
            .post(format!("http://{relay_addr}/fcm"))
            .json(&PushWakeup {
                token: lobby_protocol::PushToken::new("live_token"),
                lobby_instance_id: instance.clone(),
                kind: PushWakeupKind::Mention,
                message_id: Some(MessageId::new(42).unwrap()),
            })
            .send()
            .await
            .unwrap();
        assert_eq!(r1.status(), StatusCode::NO_CONTENT);

        // Second wake-up with dead token -> 410 Gone, reuses cached OAuth token.
        let r2 = client
            .post(format!("http://{relay_addr}/fcm"))
            .json(&PushWakeup {
                token: lobby_protocol::PushToken::new("dead_token"),
                lobby_instance_id: instance,
                kind: PushWakeupKind::AccessRequest,
                message_id: None,
            })
            .send()
            .await
            .unwrap();
        assert_eq!(r2.status(), StatusCode::GONE);
        assert_eq!(oauth_calls.load(Ordering::SeqCst), 1, "OAuth token cached");

        let sent = fcm_payloads.lock().await;
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0]["message"]["android"]["priority"], "HIGH");
        assert_eq!(sent[0]["message"]["data"]["kind"], "mention");
        assert_eq!(sent[0]["message"]["data"]["messageId"], "42");
        assert!(sent[0]["message"].get("notification").is_none());

        relay_task.abort();
        mock_task.abort();
    }
}
