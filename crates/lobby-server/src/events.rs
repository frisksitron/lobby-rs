//! Live SSE event stream (`GET /api/v1/events`) and unified heartbeat + live re-auth
//! (`POST /api/v1/connections/{connId}/heartbeat`).

use std::{collections::VecDeque, convert::Infallible, sync::Arc, time::Duration};

use axum::{
    Json,
    extract::{Query, State, rejection::QueryRejection},
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header},
    response::{
        IntoResponse, Response,
        sse::{Event, Sse},
    },
};
use futures_util::stream;
use lobby_protocol::{
    LobbyInstanceId, Presence, ShareStart as ProtocolShareStart, SourceSize as ProtocolSourceSize,
    SyncCursor, UnixMs, UserId,
    generated::{
        Closed, ClosedReason, Operation, RtcAnswer, RtcRestart, ShareStart, ShareUpdate,
        ShareWatch, VoiceFlags, VoiceJoined,
    },
};
use serde::Deserialize;
use tokio::{
    sync::mpsc,
    time::{Instant, sleep, sleep_until},
};
use tokio_util::task::task_tracker::TaskTrackerToken;
use tracing::{debug, info};

use crate::{
    auth::{self, AuthError, AuthUser},
    error::{ApiError, AppJson, AppPath},
    lobby::{
        CloseReason, EPHEMERAL_MAX_AGE, EPHEMERAL_QUEUE_FRAMES, HeartbeatError, Kick, Lobby,
        RegisterError, SseConn, SseEphemeralQueue, SseFrame, SseHeartbeat, VoiceRestError,
    },
    refusal,
    server::App,
    tiers::ConnId,
    voice::{VoiceCommand, VoiceOutcome},
};

/// Per-Member `/api/v1/events` open limit per `ROUTE_WINDOW` (friends behind one NAT get separate
/// buckets).
const EVENTS_PER_MEMBER_LIMIT: usize = 30;
/// Per-Member heartbeat limit per `ROUTE_WINDOW` (generous for multi-device + OS resume probes).
const HEARTBEAT_PER_MEMBER_LIMIT: usize = 120;
/// Per-Member presence update limit per `ROUTE_WINDOW`.
const PRESENCE_PER_MEMBER_LIMIT: usize = 60;
/// Per-Member RTC signaling limit per `ROUTE_WINDOW` (`voice/answer`, `voice/restart`).
const RTC_PER_MEMBER_LIMIT: usize = 300;
/// Per-Member Screen Share control limit per `ROUTE_WINDOW`.
const SHARE_PER_MEMBER_LIMIT: usize = 120;
const SYNC_STALE_RETRIES: usize = 3;

#[derive(Deserialize)]
pub(crate) struct EventsQuery {
    #[serde(default)]
    presence: Option<Presence>,
}

fn parse_last_event_id(headers: &HeaderMap) -> Option<SyncCursor> {
    let raw = headers.get("last-event-id")?.to_str().ok()?.trim();
    let (inst, cur) = raw.split_once(':')?;
    let instance_id: LobbyInstanceId = inst.parse().ok()?;
    let cursor: u64 = cur.parse().ok()?;
    Some(SyncCursor {
        instance_id,
        cursor,
    })
}

fn sse_event_from_frame(frame: SseFrame) -> Event {
    let mut ev = Event::default().event(frame.event).data(frame.data);
    if let Some(id) = frame.id {
        ev = ev.id(id);
    }
    ev
}

fn closed_event(reason: ClosedReason) -> Event {
    let data = serde_json::to_string(&Closed { reason }).expect("Closed serializes");
    Event::default().event("closed").data(data)
}

struct UnregisterGuard {
    lobby: Lobby,
    user: UserId,
    conn_id: ConnId,
}

impl Drop for UnregisterGuard {
    fn drop(&mut self) {
        self.lobby.unregister(&self.user, self.conn_id);
    }
}

struct StreamState {
    initial: VecDeque<SseFrame>,
    replay_through: u64,
    rx: mpsc::Receiver<SseFrame>,
    ephemeral: SseEphemeralQueue,
    heartbeat: Arc<SseHeartbeat>,
    heartbeat_timeout: Duration,
    kick: Kick,
    done: bool,
    _unregister: UnregisterGuard,
    _tracker: TaskTrackerToken,
}

async fn next_sse_item(mut state: StreamState) -> Option<(Result<Event, Infallible>, StreamState)> {
    if state.done {
        return None;
    }
    // 1. Direct-stream `ready` + replayed `chat` events before reading the bounded live queue.
    // If already kicked (e.g. shutdown during a large delta replay), skip remaining replay frames.
    if state.kick.is_cancelled() {
        state.initial.clear();
    } else if let Some(frame) = state.initial.pop_front() {
        return Some((Ok(sse_event_from_frame(frame)), state));
    }

    loop {
        // Flush any already-queued live frames (e.g. `voice_ended` queued just before kick)
        // before emitting `event: closed`.
        if state.kick.is_cancelled() {
            while let Ok(frame) = state.rx.try_recv() {
                if frame
                    .chat_cursor
                    .is_some_and(|c| state.replay_through > 0 && c <= state.replay_through)
                {
                    continue;
                }
                return Some((Ok(sse_event_from_frame(frame)), state));
            }
            state.done = true;
            return Some((Ok(closed_event(state.kick.reason().sse_reason())), state));
        }

        let (last_beat, auth_deadline) = state.heartbeat.snapshot();
        let hb_deadline = last_beat + state.heartbeat_timeout;
        let auth_wait = Duration::from_millis(
            u64::try_from(auth_deadline.0.saturating_sub(UnixMs::now().0)).unwrap_or(0),
        );

        enum Action {
            Frame(SseFrame),
            KickFired,
            TimedOut(CloseReason),
            RefreshTimers,
        }

        let action = tokio::select! {
            biased;
            maybe = state.rx.recv() => match maybe {
                Some(frame) => Action::Frame(frame),
                None => Action::KickFired,
            },
            _ = state.kick.kicked() => Action::KickFired,
            frame = state.ephemeral.pop() => Action::Frame(frame),
            _ = state.heartbeat.notified() => Action::RefreshTimers,
            _ = sleep_until(hb_deadline) => Action::TimedOut(CloseReason::HeartbeatTimeout),
            _ = sleep(auth_wait) => Action::TimedOut(CloseReason::AuthExpired),
        };

        match action {
            Action::RefreshTimers => continue,
            Action::KickFired => continue,
            Action::Frame(frame) => {
                if frame
                    .chat_cursor
                    .is_some_and(|c| state.replay_through > 0 && c <= state.replay_through)
                {
                    continue;
                }
                return Some((Ok(sse_event_from_frame(frame)), state));
            }
            Action::TimedOut(why) => {
                state.kick.kick(why);
                state
                    ._unregister
                    .lobby
                    .unregister(&state._unregister.user, state._unregister.conn_id);
                continue;
            }
        }
    }
}

pub(crate) async fn stream(
    State(app): State<App>,
    headers: HeaderMap,
    query: Result<Query<EventsQuery>, QueryRejection>,
) -> Result<Response, ApiError> {
    let Query(query) = query.map_err(|e| ApiError::invalid_request(e.body_text()))?;
    let presence = query.presence.unwrap_or(Presence::Online);
    if !presence.is_settable() {
        return Err(ApiError::invalid_request(
            "Query parameter 'presence' cannot be 'offline'",
        ));
    }

    // Read `auth_epoch` before checking the token so a revocation during the DB lookup is caught
    // atomically in `register_sse`.
    let auth_epoch = app.lobby.auth_epoch();
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .ok_or(AuthError::InvalidToken)?;
    let who = auth::authenticate(&app, token.trim()).await?;

    let now = Instant::now();
    if let Err(retry_at) = app.limits.try_acquire_member(
        Operation::StreamEvents.path(),
        EVENTS_PER_MEMBER_LIMIT,
        &who.user,
        now,
    ) {
        return Err(ApiError::rate_limited(
            "Too many event stream connections",
            retry_at.saturating_duration_since(now),
        ));
    }

    let client_sync = parse_last_event_id(&headers);
    let conn_id = app.conns.next_id();
    let heartbeat_interval = app.cfg.events.heartbeat_interval;
    let heartbeat_ms = u32::try_from(heartbeat_interval.as_millis())
        .unwrap_or(10_000)
        .max(50);
    let heartbeat_timeout = Duration::from_millis(u64::from(heartbeat_ms)).saturating_mul(5) / 2;

    let mut registered = None;
    for attempt in 0..=SYNC_STALE_RETRIES {
        let sync_arg = client_sync.clone();
        let sync = app
            .db
            .read_async(move |db| crate::db::messages::ready_sync(db, sync_arg.as_ref()))
            .await?;

        let kick = Kick::child_of(&app.conns.tier.token);
        let (tx, rx) = mpsc::channel::<SseFrame>(app.cfg.events.outbound_queue);
        let ephemeral = SseEphemeralQueue::new(EPHEMERAL_QUEUE_FRAMES, EPHEMERAL_MAX_AGE);
        let heartbeat = Arc::new(SseHeartbeat::new(Instant::now(), who.access_expires_at));
        let sse_conn = SseConn {
            id: conn_id,
            session: who.session,
            tx,
            ephemeral: ephemeral.clone(),
            heartbeat: heartbeat.clone(),
            kick: kick.clone(),
            auth_epoch,
        };
        match app
            .lobby
            .register_sse(&who.user, sse_conn, presence, sync, heartbeat_ms)
        {
            Ok(reg) => {
                registered = Some((reg, rx, ephemeral, heartbeat, kick));
                break;
            }
            Err(RegisterError::SyncStale) if attempt < SYNC_STALE_RETRIES => {
                debug!(user = %who.user, attempt, "SSE sync snapshot stale; retrying");
                continue;
            }
            Err(RegisterError::NotAMember | RegisterError::Revoked) => {
                return Err(AuthError::InvalidToken.into());
            }
            Err(RegisterError::SyncStale) => {
                return Err(ApiError::unavailable("Chat sync busy; retry shortly"));
            }
        }
    }

    let (reg, rx, ephemeral, heartbeat, kick) = registered.expect("loop either broke or returned");
    info!(
        user = %who.user,
        conn = conn_id.0,
        replay = reg.replay.len(),
        "sse connected"
    );

    let mut initial = VecDeque::with_capacity(1 + reg.replay.len());
    initial.push_back(reg.ready);
    initial.extend(reg.replay);

    let state = StreamState {
        initial,
        replay_through: reg.replay_through,
        rx,
        ephemeral,
        heartbeat,
        heartbeat_timeout,
        kick,
        done: false,
        _unregister: UnregisterGuard {
            lobby: app.lobby.clone(),
            user: who.user,
            conn_id,
        },
        _tracker: app.conns.tier.tracker.token(),
    };

    let mut response = Sse::new(stream::unfold(state, next_sse_item)).into_response();
    let resp_headers = response.headers_mut();
    resp_headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    resp_headers.insert(
        HeaderName::from_static("x-accel-buffering"),
        HeaderValue::from_static("no"),
    );
    Ok(response)
}

pub(crate) async fn heartbeat(
    State(app): State<App>,
    AuthUser(who): AuthUser,
    AppPath(conn_id): AppPath<lobby_protocol::ConnId>,
) -> Result<StatusCode, ApiError> {
    let now = Instant::now();
    if let Err(retry_at) = app.limits.try_acquire_member(
        Operation::ConnectionHeartbeat.path(),
        HEARTBEAT_PER_MEMBER_LIMIT,
        &who.user,
        now,
    ) {
        return Err(ApiError::rate_limited(
            "Too many heartbeats",
            retry_at.saturating_duration_since(now),
        ));
    }
    let Some(server_conn) = conn_id.as_str().parse::<u64>().ok().map(ConnId) else {
        return Err(ApiError::connection_closed());
    };
    match app.lobby.heartbeat(
        &who.user,
        who.session,
        server_conn,
        who.access_expires_at,
        now,
    ) {
        Ok(()) => Ok(StatusCode::NO_CONTENT),
        Err(HeartbeatError::ConnectionClosed) => Err(ApiError::connection_closed()),
    }
}

pub(crate) async fn set_presence(
    State(app): State<App>,
    AuthUser(who): AuthUser,
    AppPath(conn_id): AppPath<lobby_protocol::ConnId>,
    AppJson(cmd): AppJson<lobby_protocol::generated::PresenceSet>,
) -> Result<StatusCode, ApiError> {
    if !cmd.presence.is_settable() {
        return Err(ApiError::invalid_request("Presence cannot be 'offline'"));
    }
    let now = Instant::now();
    if let Err(retry_at) = app.limits.try_acquire_member(
        Operation::SetPresence.path(),
        PRESENCE_PER_MEMBER_LIMIT,
        &who.user,
        now,
    ) {
        return Err(ApiError::rate_limited(
            "Too many presence updates",
            retry_at.saturating_duration_since(now),
        ));
    }
    let Some(server_conn) = conn_id.as_str().parse::<u64>().ok().map(ConnId) else {
        return Err(ApiError::connection_closed());
    };
    match app
        .lobby
        .set_presence_for_session(&who.user, who.session, server_conn, cmd.presence)
    {
        Ok(_) => Ok(StatusCode::NO_CONTENT),
        Err(HeartbeatError::ConnectionClosed) => Err(ApiError::connection_closed()),
    }
}

pub(crate) async fn typing(
    State(app): State<App>,
    AuthUser(who): AuthUser,
    AppPath(conn_id): AppPath<lobby_protocol::ConnId>,
) -> Result<StatusCode, ApiError> {
    let Some(server_conn) = conn_id.as_str().parse::<u64>().ok().map(ConnId) else {
        return Err(ApiError::connection_closed());
    };
    match app.lobby.typing_for_session(
        &who.user,
        who.session,
        server_conn,
        Instant::now(),
        app.limits.enabled(),
    ) {
        Ok(()) => Ok(StatusCode::NO_CONTENT),
        Err(HeartbeatError::ConnectionClosed) => Err(ApiError::connection_closed()),
    }
}

fn parse_conn_id(conn_id: &lobby_protocol::ConnId) -> Result<ConnId, ApiError> {
    conn_id
        .as_str()
        .parse::<u64>()
        .ok()
        .map(ConnId)
        .ok_or_else(ApiError::connection_closed)
}

fn map_voice_err(err: VoiceRestError, now: Instant) -> ApiError {
    match err {
        VoiceRestError::ConnectionClosed => ApiError::connection_closed(),
        VoiceRestError::Refusal(r) => refusal::voice_api_error(r, now),
    }
}

pub(crate) async fn join_voice(
    State(app): State<App>,
    AuthUser(who): AuthUser,
    AppPath(conn_id): AppPath<lobby_protocol::ConnId>,
    AppJson(flags): AppJson<VoiceFlags>,
) -> Result<Json<VoiceJoined>, ApiError> {
    let server_conn = parse_conn_id(&conn_id)?;
    let now = Instant::now();
    let outcome = app
        .lobby
        .voice_rest(
            &who.user,
            who.session,
            server_conn,
            VoiceCommand::Join {
                muted: flags.muted,
                deafened: flags.deafened,
            },
            now,
        )
        .map_err(|e| map_voice_err(e, now))?;
    let VoiceOutcome::Joined {
        voice_session_id,
        muted,
        deafened,
    } = outcome
    else {
        return Err(ApiError::internal());
    };
    Ok(Json(VoiceJoined {
        deafened,
        muted,
        voice_session_id,
    }))
}

pub(crate) async fn set_voice_flags(
    State(app): State<App>,
    AuthUser(who): AuthUser,
    AppPath(conn_id): AppPath<lobby_protocol::ConnId>,
    AppJson(flags): AppJson<VoiceFlags>,
) -> Result<Json<VoiceFlags>, ApiError> {
    let server_conn = parse_conn_id(&conn_id)?;
    let now = Instant::now();
    let outcome = app
        .lobby
        .voice_rest(
            &who.user,
            who.session,
            server_conn,
            VoiceCommand::SetState {
                muted: flags.muted,
                deafened: flags.deafened,
            },
            now,
        )
        .map_err(|e| map_voice_err(e, now))?;
    let VoiceOutcome::Flags { muted, deafened } = outcome else {
        return Err(ApiError::internal());
    };
    Ok(Json(VoiceFlags { deafened, muted }))
}

pub(crate) async fn leave_voice(
    State(app): State<App>,
    AuthUser(who): AuthUser,
    AppPath(conn_id): AppPath<lobby_protocol::ConnId>,
) -> Result<StatusCode, ApiError> {
    let server_conn = parse_conn_id(&conn_id)?;
    let now = Instant::now();
    app.lobby
        .voice_rest(
            &who.user,
            who.session,
            server_conn,
            VoiceCommand::Leave,
            now,
        )
        .map_err(|e| map_voice_err(e, now))?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn voice_answer(
    State(app): State<App>,
    AuthUser(who): AuthUser,
    AppPath(conn_id): AppPath<lobby_protocol::ConnId>,
    AppJson(ans): AppJson<RtcAnswer>,
) -> Result<StatusCode, ApiError> {
    let server_conn = parse_conn_id(&conn_id)?;
    let now = Instant::now();
    if let Err(retry_at) = app.limits.try_acquire_member(
        Operation::SendVoiceAnswer.path(),
        RTC_PER_MEMBER_LIMIT,
        &who.user,
        now,
    ) {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            lobby_protocol::ErrorCode::SignalingRateLimited,
            "Too many signaling messages",
        )
        .with_retry_after(retry_at.saturating_duration_since(now)));
    }
    app.lobby
        .voice_rest(
            &who.user,
            who.session,
            server_conn,
            VoiceCommand::Answer {
                vsid: ans.voice_session_id,
                rev: ans.rev.get(),
                sdp: ans.sdp,
            },
            now,
        )
        .map_err(|e| map_voice_err(e, now))?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn voice_restart(
    State(app): State<App>,
    AuthUser(who): AuthUser,
    AppPath(conn_id): AppPath<lobby_protocol::ConnId>,
    AppJson(req): AppJson<RtcRestart>,
) -> Result<StatusCode, ApiError> {
    let server_conn = parse_conn_id(&conn_id)?;
    let now = Instant::now();
    if let Err(retry_at) = app.limits.try_acquire_member(
        Operation::RestartVoice.path(),
        RTC_PER_MEMBER_LIMIT,
        &who.user,
        now,
    ) {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            lobby_protocol::ErrorCode::SignalingRateLimited,
            "Too many signaling messages",
        )
        .with_retry_after(retry_at.saturating_duration_since(now)));
    }
    app.lobby
        .voice_rest(
            &who.user,
            who.session,
            server_conn,
            VoiceCommand::Restart {
                vsid: req.voice_session_id,
            },
            now,
        )
        .map_err(|e| map_voice_err(e, now))?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn start_screen_share(
    State(app): State<App>,
    AuthUser(who): AuthUser,
    AppPath(conn_id): AppPath<lobby_protocol::ConnId>,
    AppJson(req): AppJson<ShareStart>,
) -> Result<StatusCode, ApiError> {
    let server_conn = parse_conn_id(&conn_id)?;
    let now = Instant::now();
    if let Err(retry_at) = app.limits.try_acquire_member(
        Operation::StartScreenShare.path(),
        SHARE_PER_MEMBER_LIMIT,
        &who.user,
        now,
    ) {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            lobby_protocol::ErrorCode::SignalingRateLimited,
            "Too many screen share changes",
        )
        .with_retry_after(retry_at.saturating_duration_since(now)));
    }
    app.lobby
        .voice_rest(
            &who.user,
            who.session,
            server_conn,
            VoiceCommand::ShareStart(ProtocolShareStart {
                audio: req.audio,
                quality: req.quality,
            }),
            now,
        )
        .map_err(|e| map_voice_err(e, now))?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn update_screen_share(
    State(app): State<App>,
    AuthUser(who): AuthUser,
    AppPath(conn_id): AppPath<lobby_protocol::ConnId>,
    AppJson(req): AppJson<ShareUpdate>,
) -> Result<StatusCode, ApiError> {
    let server_conn = parse_conn_id(&conn_id)?;
    if req.drawing == Some(true) && !app.lobby.has_capability("ink") {
        return Err(ApiError::not_found("Not found"));
    }
    let now = Instant::now();
    if let Err(retry_at) = app.limits.try_acquire_member(
        Operation::UpdateScreenShare.path(),
        SHARE_PER_MEMBER_LIMIT,
        &who.user,
        now,
    ) {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            lobby_protocol::ErrorCode::SignalingRateLimited,
            "Too many screen share changes",
        )
        .with_retry_after(retry_at.saturating_duration_since(now)));
    }
    let source = req.source.map(|s| ProtocolSourceSize {
        width: s.width,
        height: s.height,
    });
    app.lobby
        .voice_rest(
            &who.user,
            who.session,
            server_conn,
            VoiceCommand::ShareUpdate {
                audio: req.audio,
                source,
                drawing: req.drawing,
            },
            now,
        )
        .map_err(|e| map_voice_err(e, now))?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn stop_screen_share(
    State(app): State<App>,
    AuthUser(who): AuthUser,
    AppPath(conn_id): AppPath<lobby_protocol::ConnId>,
) -> Result<StatusCode, ApiError> {
    let server_conn = parse_conn_id(&conn_id)?;
    let now = Instant::now();
    app.lobby
        .voice_rest(
            &who.user,
            who.session,
            server_conn,
            VoiceCommand::ShareStop,
            now,
        )
        .map_err(|e| map_voice_err(e, now))?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn watch_screen_share(
    State(app): State<App>,
    AuthUser(who): AuthUser,
    AppPath(conn_id): AppPath<lobby_protocol::ConnId>,
    AppJson(req): AppJson<ShareWatch>,
) -> Result<StatusCode, ApiError> {
    let server_conn = parse_conn_id(&conn_id)?;
    let now = Instant::now();
    app.lobby
        .voice_rest(
            &who.user,
            who.session,
            server_conn,
            VoiceCommand::Watch {
                sharer: req.sharer_id,
            },
            now,
        )
        .map_err(|e| map_voice_err(e, now))?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn unwatch_screen_share(
    State(app): State<App>,
    AuthUser(who): AuthUser,
    AppPath(conn_id): AppPath<lobby_protocol::ConnId>,
) -> Result<StatusCode, ApiError> {
    let server_conn = parse_conn_id(&conn_id)?;
    let now = Instant::now();
    app.lobby
        .voice_rest(
            &who.user,
            who.session,
            server_conn,
            VoiceCommand::Unwatch,
            now,
        )
        .map_err(|e| map_voice_err(e, now))?;
    Ok(StatusCode::NO_CONTENT)
}
