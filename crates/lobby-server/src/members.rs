//! Member routes: Vouch and Decline, rename, Leave Lobby, remove a Member and hand ownership on.

use axum::{Json, extract::State, http::StatusCode};
use lobby_protocol::{AccessRequestId, OwnerTransfer, User, UserId, UsernameChange};

use crate::{
    auth::AuthUser,
    error::{ApiError, AppJson, AppPath},
    server::App,
};

pub async fn vouch(
    State(app): State<App>,
    AuthUser(me): AuthUser,
    AppPath(id): AppPath<AccessRequestId>,
) -> Result<StatusCode, ApiError> {
    app.domain.vouch(me.user, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn decline(
    State(app): State<App>,
    AuthUser(me): AuthUser,
    AppPath(id): AppPath<AccessRequestId>,
) -> Result<StatusCode, ApiError> {
    app.domain.decline(me.user, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn rename(
    State(app): State<App>,
    AuthUser(me): AuthUser,
    AppJson(req): AppJson<UsernameChange>,
) -> Result<Json<User>, ApiError> {
    Ok(Json(app.domain.rename(me.user, req.username).await?))
}

pub async fn remove(
    State(app): State<App>,
    AuthUser(me): AuthUser,
    AppPath(user): AppPath<UserId>,
) -> Result<StatusCode, ApiError> {
    app.domain.remove_member(me.user, user).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /api/v1/users/me` (Leave Lobby).
pub async fn leave(State(app): State<App>, AuthUser(me): AuthUser) -> Result<StatusCode, ApiError> {
    app.domain.leave(me.user).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn transfer(
    State(app): State<App>,
    AuthUser(me): AuthUser,
    AppJson(req): AppJson<OwnerTransfer>,
) -> Result<StatusCode, ApiError> {
    app.domain.transfer_owner(me.user, req.user_id).await?;
    Ok(StatusCode::NO_CONTENT)
}
