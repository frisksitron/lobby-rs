//! Outgoing push wake-ups and the REST handlers that register or remove a device's push endpoint.
//!
//! Each wake-up carries only [`PushWakeup`] (opaque token, Lobby instance id, kind, optional
//! message id): zero chat text, zero usernames, zero attachments. Delivery runs in bounded tasks
//! on the services tier using `hyper` + `tokio-rustls` + `rustls-graviola` (never `reqwest`).
//! An HTTP 404 or 410 from the endpoint reports the device as stale so it is deleted from `redb`.

use std::{
    collections::{HashMap, HashSet},
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    sync::Arc,
    time::Duration,
};

use axum::{extract::State, http::StatusCode};
use bytes::Bytes;
use http::{Method, Request, header};
use http_body_util::Full;
use hyper::client::conn::http1;
use hyper_util::rt::TokioIo;
use lobby_protocol::{
    EVERYONE, LobbyInstanceId, Message, MessageId, NotificationLevel, Presence,
    PushSubscriptionRequest, PushWakeup, PushWakeupKind, UserId, Username, content, limits,
};
use rustls_pki_types::ServerName;
use tokio::{
    net::TcpStream,
    sync::{Semaphore, mpsc},
};
use tokio_rustls::{
    TlsConnector,
    rustls::{ClientConfig, RootCertStore},
};
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use tracing::{Instrument as _, debug, info, info_span, warn};
use url::{Host, Url};

use crate::{
    auth::AuthUser,
    db::schema::PushSubscriptionRow,
    error::{ApiError, AppJson, AppPath},
    server::App,
};

const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(10);
const RETRY_BACKOFF: Duration = Duration::from_secs(1);
const ATTEMPTS: usize = 2;
const CONCURRENT: usize = 8;
const QUEUED_MAX: usize = 128;
const STALE_QUEUE: usize = 64;

#[derive(Debug, Clone)]
pub struct StaleSubscription {
    pub user_id: UserId,
    pub device_id: String,
    pub token: String,
}

#[derive(Clone)]
pub struct Pusher {
    tls: TlsConnector,
    permits: Arc<Semaphore>,
    queued: Arc<Semaphore>,
    tracker: TaskTracker,
    stop: CancellationToken,
    stale_tx: mpsc::Sender<StaleSubscription>,
    allow_loopback: bool,
}

impl Pusher {
    pub fn new(
        tracker: TaskTracker,
        stop: CancellationToken,
        allow_loopback: bool,
    ) -> (Pusher, mpsc::Receiver<StaleSubscription>) {
        // rustls-graviola is the repo's one rustls provider (ring and aws-lc are forbidden).
        let _ = rustls_graviola::default_provider().install_default();
        let roots = RootCertStore {
            roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
        };
        let cfg =
            ClientConfig::builder_with_provider(Arc::new(rustls_graviola::default_provider()))
                .with_safe_default_protocol_versions()
                .expect("safe TLS protocol versions")
                .with_root_certificates(roots)
                .with_no_client_auth();
        let (stale_tx, stale_rx) = mpsc::channel(STALE_QUEUE);
        let pusher = Pusher {
            tls: TlsConnector::from(Arc::new(cfg)),
            permits: Arc::new(Semaphore::new(CONCURRENT)),
            queued: Arc::new(Semaphore::new(QUEUED_MAX)),
            tracker,
            stop,
            stale_tx,
            allow_loopback,
        };
        (pusher, stale_rx)
    }

    pub fn allow_loopback(&self) -> bool {
        self.allow_loopback
    }

    /// Evaluates who should receive a push wake-up for a newly stored Message and spawns delivery.
    pub fn notify_message(
        &self,
        instance_id: &LobbyInstanceId,
        message: &Message,
        reply_to_author: Option<&UserId>,
        recipients: &[(UserId, Username, Presence)],
        subscriptions: Vec<PushSubscriptionRow>,
    ) {
        if subscriptions.is_empty() {
            return;
        }
        let by_user: HashMap<&UserId, (&Username, Presence)> = recipients
            .iter()
            .map(|(id, name, presence)| (id, (name, *presence)))
            .collect();
        let eligible: Vec<(PushSubscriptionRow, &Username)> = subscriptions
            .into_iter()
            .filter_map(|sub| {
                if sub.user_id == message.author.id || sub.level == NotificationLevel::Muted {
                    return None;
                }
                let &(username, presence) = by_user.get(&sub.user_id)?;
                if matches!(presence, Presence::Online | Presence::Dnd) {
                    return None;
                }
                Some((sub, username))
            })
            .collect();
        if eligible.is_empty() {
            return;
        }

        let mut allowed = HashSet::with_capacity(recipients.len() + 1);
        allowed.insert(EVERYONE.to_owned());
        for (_, name, _) in recipients {
            allowed.insert(name.as_str().to_lowercase());
        }
        let mentioned = content::mentioned_names(&message.content, &allowed);
        let everyone = mentioned.contains(EVERYONE);

        for (sub, username) in eligible {
            let is_mention = everyone || mentioned.contains(&username.as_str().to_lowercase());
            let is_reply = reply_to_author == Some(&sub.user_id);
            let kind = if is_mention {
                PushWakeupKind::Mention
            } else if is_reply {
                PushWakeupKind::Reply
            } else if sub.level == NotificationLevel::All {
                PushWakeupKind::Message
            } else {
                continue;
            };
            self.enqueue(sub, instance_id, kind, Some(message.id));
        }
    }

    /// Evaluates who should receive a push wake-up for a new Ask to Join request.
    pub fn notify_access_request(
        &self,
        instance_id: &LobbyInstanceId,
        recipients: &[(UserId, Username, Presence)],
        subscriptions: Vec<PushSubscriptionRow>,
    ) {
        if subscriptions.is_empty() {
            return;
        }
        let presence_by_user: HashMap<&UserId, Presence> = recipients
            .iter()
            .map(|(id, _, presence)| (id, *presence))
            .collect();
        for sub in subscriptions {
            if sub.level == NotificationLevel::Muted {
                continue;
            }
            let Some(&presence) = presence_by_user.get(&sub.user_id) else {
                continue;
            };
            if matches!(presence, Presence::Online | Presence::Dnd) {
                continue;
            }
            self.enqueue(sub, instance_id, PushWakeupKind::AccessRequest, None);
        }
    }

    fn enqueue(
        &self,
        sub: PushSubscriptionRow,
        instance_id: &LobbyInstanceId,
        kind: PushWakeupKind,
        message_id: Option<MessageId>,
    ) {
        let Ok(queue_slot) = self.queued.clone().try_acquire_owned() else {
            warn!(user = %sub.user_id, device = %sub.device_id, "push queue full; dropping wake-up");
            return;
        };
        let Ok(url) = validate_endpoint(&sub.endpoint, self.allow_loopback) else {
            return;
        };
        let token = sub.token;
        let wakeup = PushWakeup {
            token: lobby_protocol::PushToken::new(token.clone()),
            lobby_instance_id: instance_id.clone(),
            kind,
            message_id,
        };
        let Ok(body) = serde_json::to_vec(&wakeup) else {
            return;
        };
        let tls = self.tls.clone();
        let permits = self.permits.clone();
        let stop = self.stop.clone();
        let stale_tx = self.stale_tx.clone();
        let allow_loopback = self.allow_loopback;
        let user_id = sub.user_id;
        let device_id = sub.device_id;
        let span =
            info_span!("push", user = %user_id, device = %device_id, kind = wakeup.kind.as_str());
        self.tracker.spawn(
            async move {
                let _queue_slot = queue_slot;
                tokio::select! {
                    () = stop.cancelled() => debug!("push abandoned: shutting down"),
                    outcome = deliver(&tls, &permits, &url, Bytes::from(body), allow_loopback) => {
                        match outcome {
                            Outcome::Sent => debug!("push wake-up delivered"),
                            Outcome::Gone => {
                                info!("push subscription gone: removing");
                                let _ = stale_tx.try_send(StaleSubscription {
                                    user_id,
                                    device_id,
                                    token,
                                });
                            }
                            Outcome::Failed => {}
                        }
                    }
                }
            }
            .instrument(span),
        );
    }
}

enum Outcome {
    Sent,
    Gone,
    Failed,
}

async fn deliver(
    tls: &TlsConnector,
    permits: &Semaphore,
    url: &Url,
    body: Bytes,
    allow_loopback: bool,
) -> Outcome {
    let Ok(_permit) = permits.acquire().await else {
        return Outcome::Failed;
    };
    for attempt in 1..=ATTEMPTS {
        match tokio::time::timeout(
            ATTEMPT_TIMEOUT,
            send_once(tls, url, body.clone(), allow_loopback),
        )
        .await
        {
            Ok(Ok(status)) if status.is_success() => return Outcome::Sent,
            Ok(Ok(status)) if status == StatusCode::NOT_FOUND || status == StatusCode::GONE => {
                return Outcome::Gone;
            }
            Ok(Ok(status)) if status.is_client_error() => {
                warn!(status = status.as_u16(), "push endpoint rejected wake-up");
                return Outcome::Failed;
            }
            Ok(Ok(status)) => {
                warn!(
                    attempt,
                    status = status.as_u16(),
                    "push endpoint returned error"
                );
            }
            Ok(Err(e)) => warn!(attempt, error = %e, "push delivery failed"),
            Err(_) => warn!(attempt, "push delivery timed out"),
        }
        if attempt < ATTEMPTS {
            tokio::time::sleep(RETRY_BACKOFF).await;
        }
    }
    Outcome::Failed
}

async fn send_once(
    tls: &TlsConnector,
    url: &Url,
    body: Bytes,
    allow_loopback: bool,
) -> Result<StatusCode, String> {
    let raw_host = url.host_str().ok_or("missing host")?;
    let host = raw_host.trim_start_matches('[').trim_end_matches(']');
    let port = url.port_or_known_default().ok_or("missing port")?;
    let addr = tokio::net::lookup_host((host, port))
        .await
        .map_err(|e| format!("dns lookup failed: {e}"))?
        .find(|a| ip_allowed(a.ip(), allow_loopback))
        .ok_or("endpoint resolved to a disallowed address")?;

    let stream = TcpStream::connect(addr)
        .await
        .map_err(|e| format!("tcp connect failed: {e}"))?;
    let path_and_query = match url.query() {
        Some(q) => format!("{}?{q}", url.path()),
        None => url.path().to_owned(),
    };
    let host_header = match url.port() {
        Some(p) => format!("{raw_host}:{p}"),
        None => raw_host.to_owned(),
    };
    let req = Request::builder()
        .method(Method::POST)
        .uri(path_and_query)
        .header(header::HOST, host_header)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CONTENT_LENGTH, body.len())
        .header(
            header::USER_AGENT,
            concat!("lobby-server/", env!("CARGO_PKG_VERSION")),
        )
        .body(Full::new(body))
        .map_err(|e| format!("request build failed: {e}"))?;

    if url.scheme() == "https" {
        let server_name = ServerName::try_from(host.to_owned())
            .map_err(|_| "invalid TLS server name".to_owned())?;
        let tls_stream = tls
            .connect(server_name, stream)
            .await
            .map_err(|e| format!("tls handshake failed: {e}"))?;
        drive_http1(TokioIo::new(tls_stream), req).await
    } else {
        drive_http1(TokioIo::new(stream), req).await
    }
}

async fn drive_http1<IO>(io: IO, req: Request<Full<Bytes>>) -> Result<StatusCode, String>
where
    IO: hyper::rt::Read + hyper::rt::Write + Unpin + Send + 'static,
{
    let (mut sender, conn) = http1::handshake(io)
        .await
        .map_err(|e| format!("http handshake failed: {e}"))?;
    tokio::pin!(conn);
    let res = tokio::select! {
        res = sender.send_request(req) => res.map_err(|e| format!("http request failed: {e}"))?,
        conn_res = &mut conn => {
            return Err(match conn_res {
                Ok(()) => "http connection closed before response".to_owned(),
                Err(e) => format!("http connection failed: {e}"),
            });
        }
    };
    // Only the status code matters; dropping `res` avoids buffering an untrusted body.
    Ok(res.status())
}

/// Validates a push endpoint URL before saving and before sending.
pub fn validate_endpoint(raw: &str, allow_loopback: bool) -> Result<Url, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > limits::PUSH_ENDPOINT_MAX_LEN {
        return Err("Push endpoint URL is invalid");
    }
    let url = Url::parse(trimmed).map_err(|_| "Push endpoint must be a valid URL")?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err("Push endpoint must not include credentials");
    }
    let is_loopback_host = match url.host() {
        Some(Host::Domain(d)) => {
            d.eq_ignore_ascii_case("localhost") || d.to_ascii_lowercase().ends_with(".localhost")
        }
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        None => return Err("Push endpoint must include a host"),
    };
    match url.scheme() {
        "https" => {}
        "http" if allow_loopback && is_loopback_host => {}
        _ => return Err("Push endpoint must use https://"),
    }
    if !allow_loopback && is_loopback_host {
        return Err("Push endpoint host is not allowed");
    }
    match url.host() {
        Some(Host::Ipv4(ip)) if !ip_allowed(IpAddr::V4(ip), allow_loopback) => {
            return Err("Push endpoint host is not allowed");
        }
        Some(Host::Ipv6(ip)) if !ip_allowed(IpAddr::V6(ip), allow_loopback) => {
            return Err("Push endpoint host is not allowed");
        }
        _ => {}
    }
    Ok(url)
}

fn ip_allowed(ip: IpAddr, allow_loopback: bool) -> bool {
    if allow_loopback && ip.is_loopback() {
        return true;
    }
    match ip {
        IpAddr::V4(v4) => is_global_v4(v4),
        IpAddr::V6(v6) => is_global_v6(v6),
    }
}

fn is_global_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(a == 0
        || ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_unspecified()
        || ip.is_multicast()
        // Shared address space (RFC 6598, 100.64.0.0/10).
        || (a == 100 && (b & 0b1100_0000) == 64)
        // IETF protocol assignments (192.0.0.0/24).
        || (a == 192 && b == 0 && c == 0)
        // Benchmarking (198.18.0.0/15).
        || (a == 198 && (b == 18 || b == 19))
        // Reserved for future use (240.0.0.0/4).
        || a >= 240)
}

fn is_global_v6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_global_v4(v4);
    }
    let seg = ip.segments();
    let is_unique_local = (seg[0] & 0xfe00) == 0xfc00;
    let is_link_local = (seg[0] & 0xffc0) == 0xfe80;
    let is_site_local = (seg[0] & 0xffc0) == 0xfec0;
    let is_documentation = seg[0] == 0x2001 && seg[1] == 0x0db8;
    // IPv4-compatible (::/96), IPv4-translated (::ffff:0:0:0/96) and NAT64 (64:ff9b::/96, /48).
    let is_v4_compat = seg[0..6] == [0, 0, 0, 0, 0, 0];
    let is_v4_translated = seg[0..5] == [0, 0, 0, 0, 0xffff] && seg[5] == 0;
    let is_nat64 = seg[0] == 0x0064 && seg[1] == 0xff9b;
    !(ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || is_unique_local
        || is_link_local
        || is_site_local
        || is_documentation
        || is_v4_compat
        || is_v4_translated
        || is_nat64)
}

fn validate_device_id(id: &str) -> Result<String, ApiError> {
    let id = id.trim();
    if id.is_empty()
        || id.len() > limits::PUSH_DEVICE_ID_MAX_LEN
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    {
        return Err(ApiError::invalid_request("Invalid push deviceId"));
    }
    Ok(id.to_owned())
}

pub async fn upsert(
    State(app): State<App>,
    AuthUser(who): AuthUser,
    AppJson(req): AppJson<PushSubscriptionRequest>,
) -> Result<StatusCode, ApiError> {
    let device_id = validate_device_id(&req.device_id)?;
    let url = validate_endpoint(&req.endpoint, app.pusher.allow_loopback())
        .map_err(ApiError::invalid_request)?;
    let token = req.token.expose().trim();
    if token.is_empty() || token.len() > limits::PUSH_TOKEN_MAX_LEN {
        return Err(ApiError::invalid_request("Invalid push token"));
    }
    app.domain
        .upsert_push_subscription(
            who.user,
            who.session,
            device_id,
            url.to_string(),
            token.to_owned(),
            req.level,
        )
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn delete(
    State(app): State<App>,
    AuthUser(who): AuthUser,
    AppPath(device_id): AppPath<String>,
) -> Result<StatusCode, ApiError> {
    let device_id = validate_device_id(&device_id)?;
    app.domain
        .delete_push_subscription(who.user, device_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_validation_rejects_private_and_http_in_production() {
        assert!(validate_endpoint("https://push.late.fm/fcm", false).is_ok());
        assert!(validate_endpoint("http://push.late.fm/fcm", false).is_err());
        assert!(validate_endpoint("https://127.0.0.1/fcm", false).is_err());
        assert!(validate_endpoint("https://localhost/fcm", false).is_err());
        assert!(validate_endpoint("https://10.0.0.1/fcm", false).is_err());
        assert!(validate_endpoint("https://192.168.1.5/fcm", false).is_err());
        assert!(validate_endpoint("https://169.254.169.254/latest", false).is_err());
        assert!(validate_endpoint("https://user:pass@push.late.fm/fcm", false).is_err());
        assert!(validate_endpoint("http://127.0.0.1:9999/fcm", true).is_ok());
        assert!(validate_endpoint("http://10.0.0.1:9999/fcm", true).is_err());
        assert!(validate_endpoint("https://10.0.0.1/fcm", true).is_err());
        assert!(validate_endpoint("https://0.0.0.1/fcm", false).is_err());
        assert!(validate_endpoint("https://[::127.0.0.1]/fcm", false).is_err());
        assert!(validate_endpoint("https://[64:ff9b::127.0.0.1]/fcm", false).is_err());
    }
}
