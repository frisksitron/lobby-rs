//! The public routes and middleware, outermost first: trace → reject `Origin` → client IP → drain
//! guard → JSON envelope for bare errors → catch panic → the route group's own body limit and
//! timeout (JSON, events, uploads, media) → the route's per-IP limit → routes. [`table`] is the
//! one place that decides a route's path, group and limit, driven exhaustively from
//! [`Operation::ALL`].

use std::{any::Any, sync::Arc, time::Duration};

use axum::{
    Extension, Json, Router,
    extract::{MatchedPath, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{Next, from_fn_with_state, map_response},
    response::{IntoResponse, Response},
    routing::{MethodRouter, delete, get, patch, post, put},
};
use ipnet::IpNet;
use lobby_protocol::{Capability, LobbyInfo, Operation, UnixMs, limits};
use serde::Serialize;
use tower_http::{
    catch_panic::CatchPanicLayer, limit::RequestBodyLimitLayer, timeout::TimeoutLayer,
    trace::TraceLayer,
};
use tracing::{Span, debug, error, field::Empty, info, info_span};

use crate::{
    auth, chat,
    client_ip::{self, ClientIp},
    emotes,
    error::ApiError,
    events, landing, media, members, push,
    server::App,
    uploads, voice,
};

const HEALTH_PATH: &str = "/health";
const JSON_REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// Uploads and media stream big bodies.
const BLOB_REQUEST_TIMEOUT: Duration = Duration::from_secs(120);

/// What a route's group decides: its body limit and timeout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Group {
    Json,
    Events,
    Uploads,
    Media,
}

/// How many requests one client IP may make to a route in one
/// [`ROUTE_WINDOW`](crate::limits::ROUTE_WINDOW). A route that must not be limited says so with
/// `Unlimited`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Limit {
    PerWindow(usize),
    Unlimited,
}

/// What routes get unless something about them says otherwise, so nothing is unlimited by omission.
const BASELINE: Limit = Limit::PerWindow(120);

struct Route {
    path: &'static str,
    group: Group,
    limit: Limit,
    capability: Option<Capability>,
    methods: MethodRouter<App>,
}

/// Exhaustive handler binding for every OpenAPI [`Operation`]. Adding an operation to the spec
/// fails compilation here until its handler, group and per-IP rate limit are wired.
fn bind_operation(op: Operation) -> (Group, Limit, MethodRouter<App>) {
    use Group::{Events, Json, Media, Uploads};
    use Limit::PerWindow;
    use Operation as Op;

    match op {
        Op::GetLobby => (Json, PerWindow(60), get(lobby_info)),
        Op::RequestMagicCode => (Json, PerWindow(5), post(auth::magic::request_code)),
        Op::VerifyMagicCode => (Json, PerWindow(5), post(auth::magic::verify_code)),
        Op::JoinLobby => (Json, PerWindow(5), post(auth::join::join)),
        // Waiting for a Vouch checks every 5 s; a LAN party of five waiters shares one IP.
        Op::CheckJoinStatus => (Json, PerWindow(60), post(auth::join::status)),
        Op::RefreshSession => (Json, PerWindow(30), post(auth::refresh)),
        Op::SignOut => (Json, BASELINE, post(auth::sign_out)),
        Op::RenameMe => (Json, PerWindow(10), patch(members::rename)),
        Op::LeaveLobby => (Json, PerWindow(10), delete(members::leave)),
        // Scrolling back pages quickly, and friends share one NAT.
        Op::ListMessages => (Json, PerWindow(300), get(chat::history)),
        Op::SendMessage => (Json, PerWindow(300), post(chat::send_rest)),
        Op::GetMessage => (Json, PerWindow(300), get(chat::get_one)),
        Op::EditMessage => (Json, PerWindow(300), patch(chat::edit_rest)),
        Op::DeleteMessage => (Json, PerWindow(300), delete(chat::delete_rest)),
        Op::SetReaction => (Json, PerWindow(300), put(chat::react_rest)),
        Op::SearchMessages => (Json, PerWindow(60), get(chat::search)),
        Op::UpsertPushSubscription => (Json, PerWindow(60), put(push::upsert)),
        Op::DeletePushSubscription => (Json, PerWindow(60), delete(push::delete)),
        Op::VouchAccessRequest => (Json, PerWindow(5), post(members::vouch)),
        Op::DeclineAccessRequest => (Json, PerWindow(5), post(members::decline)),
        Op::RemoveMember => (Json, PerWindow(5), post(members::remove)),
        Op::TransferOwnership => (Json, PerWindow(5), post(members::transfer)),
        Op::AddEmote => (Json, PerWindow(60), post(emotes::add)),
        Op::RemoveEmote => (Json, PerWindow(60), delete(emotes::remove)),
        // Per-Member limit enforced inside `events::stream`; generous IP backstop for shared NATs.
        Op::StreamEvents => (Events, PerWindow(120), get(events::stream)),
        // Per-Member limit enforced inside `events::heartbeat`; IP backstop for shared NATs.
        Op::ConnectionHeartbeat => (Json, PerWindow(600), post(events::heartbeat)),
        Op::SetPresence => (Json, PerWindow(300), put(events::set_presence)),
        Op::SendTyping => (Json, PerWindow(600), post(events::typing)),
        Op::JoinVoice => (Json, PerWindow(300), post(voice::http::join_voice)),
        Op::SetVoiceFlags => (Json, PerWindow(300), patch(voice::http::set_voice_flags)),
        Op::LeaveVoice => (Json, PerWindow(300), delete(voice::http::leave_voice)),
        Op::SendVoiceAnswer => (Json, PerWindow(600), post(voice::http::voice_answer)),
        Op::RestartVoice => (Json, PerWindow(300), post(voice::http::voice_restart)),
        Op::StartScreenShare => (Json, PerWindow(300), post(voice::http::start_screen_share)),
        Op::UpdateScreenShare => (
            Json,
            PerWindow(300),
            patch(voice::http::update_screen_share),
        ),
        Op::StopScreenShare => (Json, PerWindow(300), delete(voice::http::stop_screen_share)),
        Op::WatchScreenShare => (Json, PerWindow(300), put(voice::http::watch_screen_share)),
        Op::UnwatchScreenShare => (
            Json,
            PerWindow(300),
            delete(voice::http::unwatch_screen_share),
        ),
        Op::UploadAttachment => (Uploads, PerWindow(10), post(uploads::create)),
        Op::SetAvatar => (Uploads, PerWindow(10), put(uploads::set_avatar)),
        Op::RemoveAvatar => (Uploads, PerWindow(10), delete(uploads::remove_avatar)),
        Op::SetLobbyIcon => (Uploads, PerWindow(10), put(uploads::set_icon)),
        Op::RemoveLobbyIcon => (Uploads, PerWindow(10), delete(uploads::remove_icon)),
        // A history page asks for up to 100 previews, and friends share one NAT.
        Op::GetMedia => (Media, PerWindow(600), get(media::full)),
        Op::GetMediaPreview => (Media, PerWindow(600), get(media::preview)),
    }
}

/// Every route, with its group and limit. Operations sharing a path are merged onto one
/// [`MethodRouter`] so each path has a single per-IP rate-limit bucket.
fn table() -> Vec<Route> {
    let mut routes = vec![
        Route {
            path: landing::PATH,
            group: Group::Json,
            limit: BASELINE,
            capability: None,
            methods: get(landing::page),
        },
        Route {
            path: HEALTH_PATH,
            group: Group::Json,
            limit: Limit::Unlimited,
            capability: None,
            methods: get(health),
        },
    ];
    for &op in Operation::ALL {
        let path = op.path();
        let capability = op.capability();
        let (group, limit, methods) = bind_operation(op);
        if let Some(existing) = routes.iter_mut().find(|r| r.path == path) {
            assert_eq!(
                existing.group, group,
                "group mismatch on shared path {path}"
            );
            assert_eq!(
                existing.limit, limit,
                "limit mismatch on shared path {path}"
            );
            assert_eq!(
                existing.capability, capability,
                "capability mismatch on shared path {path}"
            );
            let prev = std::mem::replace(&mut existing.methods, MethodRouter::new());
            existing.methods = prev.merge(methods);
        } else {
            routes.push(Route {
                path,
                group,
                limit,
                capability,
                methods,
            });
        }
    }
    routes
}

/// What [`gate`] needs to count one request: the route, its limit and the shared counters.
#[derive(Clone)]
struct Gate {
    app: App,
    path: &'static str,
    limit: usize,
}

/// Refuses the request with `RATE_LIMITED` and a retry time once its client IP is over the route's
/// limit. It runs before the handler's own extractors, so a request that fails sign-in counts too.
async fn gate(
    State(gate): State<Gate>,
    Extension(client): Extension<ClientIp>,
    req: Request,
    next: Next,
) -> Response {
    let now = tokio::time::Instant::now();
    match gate
        .app
        .limits
        .try_acquire(gate.path, gate.limit, client, now)
    {
        Ok(()) => next.run(req).await,
        Err(retry_at) => {
            debug!(ip = %client.ip(), route = gate.path, "rate limited");
            ApiError::rate_limited("Too many requests", retry_at.saturating_duration_since(now))
                .into_response()
        }
    }
}

/// The routes of one group, each behind its own limit, with the group's body limit and timeout.
fn build_group(app: &App, group: Group, routes: Vec<Route>) -> Router<App> {
    let router = routes.into_iter().fold(Router::new(), |router, r| {
        let methods = match r.limit {
            Limit::PerWindow(limit) => r.methods.layer(from_fn_with_state(
                Gate {
                    app: app.clone(),
                    path: r.path,
                    limit,
                },
                gate,
            )),
            Limit::Unlimited => r.methods,
        };
        router.route(r.path, methods)
    });
    match group {
        Group::Json => router
            .layer(TimeoutLayer::with_status_code(
                StatusCode::REQUEST_TIMEOUT,
                JSON_REQUEST_TIMEOUT,
            ))
            .layer(RequestBodyLimitLayer::new(limits::JSON_BODY_MAX_BYTES)),
        Group::Events => router.layer(RequestBodyLimitLayer::new(limits::JSON_BODY_MAX_BYTES)),
        Group::Uploads => {
            // One past the limit: a body of exactly `upload_max_bytes + 1` reaches `save`, which
            // refuses it with our own message; the layer is the backstop for anything bigger.
            let upload_limit =
                usize::try_from(app.blobs.max_bytes().saturating_add(1)).unwrap_or(usize::MAX);
            router
                .layer(TimeoutLayer::with_status_code(
                    StatusCode::REQUEST_TIMEOUT,
                    BLOB_REQUEST_TIMEOUT,
                ))
                .layer(RequestBodyLimitLayer::new(upload_limit))
        }
        Group::Media => router
            .layer(TimeoutLayer::with_status_code(
                StatusCode::REQUEST_TIMEOUT,
                BLOB_REQUEST_TIMEOUT,
            ))
            .layer(RequestBodyLimitLayer::new(limits::JSON_BODY_MAX_BYTES)),
    }
}

pub(crate) fn router(app: App) -> Router {
    let proxies: Arc<[IpNet]> = app.cfg.http.trusted_proxy_cidrs.clone().into();
    let mut rest: Vec<Route> = table()
        .into_iter()
        .filter(|r| r.capability.is_none_or(|cap| app.lobby.has_capability(cap)))
        .collect();
    let mut routed = Router::new();
    for g in [Group::Json, Group::Events, Group::Uploads, Group::Media] {
        let (mine, others) = rest.into_iter().partition(|r| r.group == g);
        rest = others;
        routed = routed.merge(build_group(&app, g, mine));
    }
    routed
        .fallback(not_found)
        .method_not_allowed_fallback(method_not_allowed)
        .layer(CatchPanicLayer::custom(handler_panicked))
        .layer(map_response(json_error_body))
        .layer(from_fn_with_state(app.clone(), refuse_while_draining))
        .layer(from_fn_with_state(app.clone(), cors_origin))
        .layer(from_fn_with_state(app.clone(), client_ip::resolve))
        .layer(
            TraceLayer::new_for_http()
                .make_span_with(move |req: &Request| http_span(req, &proxies))
                .on_response(record_response)
                // `ApiError` already logs every 5xx at the edge.
                .on_failure(()),
        )
        .with_state(app)
}

fn http_span(req: &Request, proxies: &[IpNet]) -> Span {
    let path = req
        .extensions()
        .get::<MatchedPath>()
        .map_or(req.uri().path(), MatchedPath::as_str);
    let ip = client_ip::client_ip(client_ip::peer_of(req.extensions()), req.headers(), proxies);
    info_span!(
        "http",
        method = %req.method(),
        path,
        %ip,
        status = Empty,
        latency_ms = Empty
    )
}

/// TraceLayer's default logs responses at `debug`, below the default filter; every request's
/// outcome belongs in the log.
pub(crate) fn record_response(res: &Response, latency: Duration, span: &Span) {
    span.record("status", res.status().as_u16());
    span.record(
        "latency_ms",
        u64::try_from(latency.as_millis()).unwrap_or(u64::MAX),
    );
    info!("response");
}

/// A panicking handler answers 500 `INTERNAL_ERROR` instead of dropping the connection.
pub(crate) fn handler_panicked(panic: Box<dyn Any + Send + 'static>) -> Response {
    let message = panic
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| panic.downcast_ref::<&str>().copied())
        .unwrap_or("non-string panic payload");
    error!(panic = message, "handler panicked");
    ApiError::internal().into_response()
}

const CORS_METHODS: &str = "GET, POST, PUT, PATCH, DELETE, OPTIONS";
const CORS_HEADERS: &str =
    "Authorization, Content-Type, Last-Event-ID, Range, If-Range, If-None-Match";
const CORS_MAX_AGE: &str = "600";
const MEDIA_EXPOSE_HEADERS: &str = "Content-Range, Accept-Ranges, ETag";

fn attach_cors_headers(headers: &mut HeaderMap, origin: &HeaderValue, is_media: bool) {
    headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin.clone());
    headers.insert(header::VARY, HeaderValue::from_static("Origin"));
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static(CORS_METHODS),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static(CORS_HEADERS),
    );
    headers.insert(
        header::ACCESS_CONTROL_MAX_AGE,
        HeaderValue::from_static(CORS_MAX_AGE),
    );
    if is_media {
        headers.insert(
            header::ACCESS_CONTROL_EXPOSE_HEADERS,
            HeaderValue::from_static(MEDIA_EXPOSE_HEADERS),
        );
    }
}

/// Native clients send no `Origin` header and pass through. Browsers send `Origin`: exact match
/// against `http.allowed_origins` adds CORS headers (including on errors and `OPTIONS` preflight
/// behind the baseline per-IP rate limit); anything else (including `Origin: null`) gets `403`.
async fn cors_origin(
    State(app): State<App>,
    Extension(client): Extension<ClientIp>,
    req: Request,
    next: Next,
) -> Response {
    let mut origins = req.headers().get_all(header::ORIGIN).iter();
    let Some(origin_hdr) = origins.next().cloned() else {
        return next.run(req).await;
    };
    if origins.next().is_some() {
        return ApiError::forbidden("Multiple Origin headers are not allowed").into_response();
    }
    let allowed = origin_hdr.to_str().is_ok_and(|origin| {
        origin != "null"
            && app
                .cfg
                .http
                .allowed_origins
                .iter()
                .any(|entry| entry == origin)
    });
    if !allowed {
        return ApiError::forbidden("Browser origins are not allowed").into_response();
    }
    let is_media = req.uri().path().starts_with("/media/");
    if req.method() == Method::OPTIONS {
        let now = tokio::time::Instant::now();
        let Limit::PerWindow(baseline) = BASELINE else {
            unreachable!()
        };
        let mut resp = match app.limits.try_acquire("OPTIONS", baseline, client, now) {
            Ok(()) => StatusCode::NO_CONTENT.into_response(),
            Err(retry_at) => {
                ApiError::rate_limited("Too many requests", retry_at.saturating_duration_since(now))
                    .into_response()
            }
        };
        attach_cors_headers(resp.headers_mut(), &origin_hdr, is_media);
        return resp;
    }
    let mut resp = next.run(req).await;
    attach_cors_headers(resp.headers_mut(), &origin_hdr, is_media);
    resp
}

async fn refuse_while_draining(State(app): State<App>, req: Request, next: Next) -> Response {
    if app.conns.is_draining() && req.uri().path() != HEALTH_PATH {
        return ApiError::unavailable("Server is shutting down").into_response();
    }
    next.run(req).await
}

/// Errors produced outside our handlers (timeout, body limit, extractor rejections) carry plain
/// text or nothing; every error a client sees has the JSON envelope.
pub(crate) async fn json_error_body(res: Response) -> Response {
    let status = res.status();
    let is_json = res
        .headers()
        .get(header::CONTENT_TYPE)
        .is_some_and(|v| v.as_bytes().starts_with(b"application/json"));
    if is_json || !(status.is_client_error() || status.is_server_error()) {
        return res;
    }
    ApiError::for_status(status).into_response()
}

pub(crate) async fn not_found() -> ApiError {
    ApiError::not_found("Not found")
}

pub(crate) async fn method_not_allowed() -> ApiError {
    ApiError::for_status(StatusCode::METHOD_NOT_ALLOWED)
}

#[derive(Serialize)]
struct Health {
    status: &'static str,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    failing: Vec<&'static str>,
}

/// `/health`: a reader answers and the SFU loop is alive.
async fn health(State(app): State<App>) -> Response {
    let (status, body) = if app.conns.is_draining() {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Health {
                status: "draining",
                failing: vec![],
            },
        )
    } else {
        let mut failing = Vec::new();
        if !app.db.read_async(|db| Ok(db.ping())).await.unwrap_or(false) {
            failing.push("db");
        }
        if !app.sfu.is_alive(UnixMs::now()) {
            failing.push("sfu");
        }
        if failing.is_empty() {
            (
                StatusCode::OK,
                Health {
                    status: "ok",
                    failing,
                },
            )
        } else {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Health {
                    status: "degraded",
                    failing,
                },
            )
        }
    };
    (status, Json(body)).into_response()
}

async fn lobby_info(State(app): State<App>) -> Json<LobbyInfo> {
    Json(app.lobby.info())
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    const UNLIMITED: &[&str] = &[HEALTH_PATH];

    #[test]
    fn every_route_is_routed_once_and_limited_unless_it_is_on_the_unlimited_list() {
        let table = table();
        let mut seen = HashSet::new();
        for route in &table {
            assert!(
                seen.insert(route.path),
                "{} is in the table twice",
                route.path
            );
            match route.limit {
                Limit::PerWindow(per_window) => {
                    assert!(per_window > 0, "{} allows no request", route.path);
                    assert!(
                        !UNLIMITED.contains(&route.path),
                        "{} is on the unlimited list but has a limit",
                        route.path
                    );
                }
                Limit::Unlimited => assert!(
                    UNLIMITED.contains(&route.path),
                    "{} has no rate limit and is not on the unlimited list",
                    route.path
                ),
            }
        }
        for path in UNLIMITED {
            assert!(seen.contains(path), "{path} is unlimited but not routed");
        }
        for op in Operation::ALL {
            assert!(
                seen.contains(op.path()),
                "Operation::{op:?} ({}) is missing from the router table",
                op.path()
            );
        }
    }
}
