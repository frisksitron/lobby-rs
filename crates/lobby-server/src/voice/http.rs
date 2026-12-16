//! REST signaling handlers for Voice and Screen Share, bound to an active SSE connection.

use axum::{Json, extract::State, http::StatusCode};
use lobby_protocol::{
    Capability, ErrorCode, Operation, RtcAnswer, RtcRestart, ShareStart, ShareUpdate, ShareWatch,
    UserId, VoiceFlags, VoiceJoined,
};
use tokio::time::Instant;

use crate::{
    auth::AuthUser,
    db::sessions::SessionId,
    error::{ApiError, AppJson, AppPath},
    events::parse_conn_id,
    lobby::VoiceRestError,
    refusal,
    server::App,
    voice::{VoiceCommand, VoiceOutcome},
};

/// Per-Member RTC signaling limit per `ROUTE_WINDOW` (`voice/answer`, `voice/restart`).
const RTC_PER_MEMBER_LIMIT: usize = 300;
/// Per-Member Screen Share control limit per `ROUTE_WINDOW`.
const SHARE_PER_MEMBER_LIMIT: usize = 120;

fn map_voice_err(err: VoiceRestError, now: Instant) -> ApiError {
    match err {
        VoiceRestError::ConnectionClosed => ApiError::connection_closed(),
        VoiceRestError::Refusal(r) => refusal::voice_api_error(r, now),
    }
}

fn check_signaling_limit(
    app: &App,
    op: Operation,
    limit: usize,
    user: &UserId,
    message: &'static str,
    now: Instant,
) -> Result<(), ApiError> {
    if let Err(retry_at) = app.limits.try_acquire_member(op.path(), limit, user, now) {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            ErrorCode::SignalingRateLimited,
            message,
        )
        .with_retry_after(retry_at.saturating_duration_since(now)));
    }
    Ok(())
}

fn exec_voice(
    app: &App,
    user: &UserId,
    session: SessionId,
    conn_id: &lobby_protocol::ConnId,
    cmd: VoiceCommand,
    now: Instant,
) -> Result<VoiceOutcome, ApiError> {
    let server_conn = parse_conn_id(conn_id)?;
    app.lobby
        .voice_rest(user, session, server_conn, cmd, now)
        .map_err(|e| map_voice_err(e, now))
}

pub(crate) async fn join_voice(
    State(app): State<App>,
    AuthUser(who): AuthUser,
    AppPath(conn_id): AppPath<lobby_protocol::ConnId>,
    AppJson(flags): AppJson<VoiceFlags>,
) -> Result<Json<VoiceJoined>, ApiError> {
    let outcome = exec_voice(
        &app,
        &who.user,
        who.session,
        &conn_id,
        VoiceCommand::Join {
            muted: flags.muted,
            deafened: flags.deafened,
        },
        Instant::now(),
    )?;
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
    let outcome = exec_voice(
        &app,
        &who.user,
        who.session,
        &conn_id,
        VoiceCommand::SetState {
            muted: flags.muted,
            deafened: flags.deafened,
        },
        Instant::now(),
    )?;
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
    exec_voice(
        &app,
        &who.user,
        who.session,
        &conn_id,
        VoiceCommand::Leave,
        Instant::now(),
    )?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn voice_answer(
    State(app): State<App>,
    AuthUser(who): AuthUser,
    AppPath(conn_id): AppPath<lobby_protocol::ConnId>,
    AppJson(ans): AppJson<RtcAnswer>,
) -> Result<StatusCode, ApiError> {
    let now = Instant::now();
    check_signaling_limit(
        &app,
        Operation::SendVoiceAnswer,
        RTC_PER_MEMBER_LIMIT,
        &who.user,
        "Too many signaling messages",
        now,
    )?;
    exec_voice(
        &app,
        &who.user,
        who.session,
        &conn_id,
        VoiceCommand::Answer {
            vsid: ans.voice_session_id,
            rev: ans.rev.get(),
            sdp: ans.sdp,
        },
        now,
    )?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn voice_restart(
    State(app): State<App>,
    AuthUser(who): AuthUser,
    AppPath(conn_id): AppPath<lobby_protocol::ConnId>,
    AppJson(req): AppJson<RtcRestart>,
) -> Result<StatusCode, ApiError> {
    let now = Instant::now();
    check_signaling_limit(
        &app,
        Operation::RestartVoice,
        RTC_PER_MEMBER_LIMIT,
        &who.user,
        "Too many signaling messages",
        now,
    )?;
    exec_voice(
        &app,
        &who.user,
        who.session,
        &conn_id,
        VoiceCommand::Restart {
            vsid: req.voice_session_id,
        },
        now,
    )?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn start_screen_share(
    State(app): State<App>,
    AuthUser(who): AuthUser,
    AppPath(conn_id): AppPath<lobby_protocol::ConnId>,
    AppJson(req): AppJson<ShareStart>,
) -> Result<StatusCode, ApiError> {
    let now = Instant::now();
    check_signaling_limit(
        &app,
        Operation::StartScreenShare,
        SHARE_PER_MEMBER_LIMIT,
        &who.user,
        "Too many screen share changes",
        now,
    )?;
    exec_voice(
        &app,
        &who.user,
        who.session,
        &conn_id,
        VoiceCommand::ShareStart(req),
        now,
    )?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn update_screen_share(
    State(app): State<App>,
    AuthUser(who): AuthUser,
    AppPath(conn_id): AppPath<lobby_protocol::ConnId>,
    AppJson(req): AppJson<ShareUpdate>,
) -> Result<StatusCode, ApiError> {
    if req.drawing == Some(true) && !app.lobby.has_capability(Capability::Ink) {
        return Err(ApiError::not_found("Not found"));
    }
    let now = Instant::now();
    check_signaling_limit(
        &app,
        Operation::UpdateScreenShare,
        SHARE_PER_MEMBER_LIMIT,
        &who.user,
        "Too many screen share changes",
        now,
    )?;
    exec_voice(
        &app,
        &who.user,
        who.session,
        &conn_id,
        VoiceCommand::ShareUpdate {
            audio: req.audio,
            source: req.source,
            drawing: req.drawing,
        },
        now,
    )?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn stop_screen_share(
    State(app): State<App>,
    AuthUser(who): AuthUser,
    AppPath(conn_id): AppPath<lobby_protocol::ConnId>,
) -> Result<StatusCode, ApiError> {
    exec_voice(
        &app,
        &who.user,
        who.session,
        &conn_id,
        VoiceCommand::ShareStop,
        Instant::now(),
    )?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn watch_screen_share(
    State(app): State<App>,
    AuthUser(who): AuthUser,
    AppPath(conn_id): AppPath<lobby_protocol::ConnId>,
    AppJson(req): AppJson<ShareWatch>,
) -> Result<StatusCode, ApiError> {
    exec_voice(
        &app,
        &who.user,
        who.session,
        &conn_id,
        VoiceCommand::Watch {
            sharer: req.sharer_id,
        },
        Instant::now(),
    )?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn unwatch_screen_share(
    State(app): State<App>,
    AuthUser(who): AuthUser,
    AppPath(conn_id): AppPath<lobby_protocol::ConnId>,
) -> Result<StatusCode, ApiError> {
    exec_voice(
        &app,
        &who.user,
        who.session,
        &conn_id,
        VoiceCommand::Unwatch,
        Instant::now(),
    )?;
    Ok(StatusCode::NO_CONTENT)
}
