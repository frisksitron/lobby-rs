//! Lobby emote routes: add or remove 7TV emotes shared across the Lobby.

use axum::{Json, extract::State, http::StatusCode};
use lobby_protocol::{Emote, EmoteAdd, EmoteName, limits};

use crate::{
    auth::AuthUser,
    error::{ApiError, AppJson, AppPath},
    server::App,
};

pub async fn add(
    State(app): State<App>,
    AuthUser(me): AuthUser,
    AppJson(req): AppJson<EmoteAdd>,
) -> Result<(StatusCode, Json<Emote>), ApiError> {
    if req.width == 0
        || req.height == 0
        || req.width > limits::EMOTE_MAX_EDGE
        || req.height > limits::EMOTE_MAX_EDGE
    {
        return Err(ApiError::invalid_request("Emote dimensions are invalid"));
    }
    let emote = app.domain.add_emote(me.user, req).await?;
    Ok((StatusCode::CREATED, Json(emote)))
}

pub async fn remove(
    State(app): State<App>,
    AuthUser(me): AuthUser,
    AppPath(name): AppPath<EmoteName>,
) -> Result<StatusCode, ApiError> {
    app.domain.remove_emote(me.user, name).await?;
    Ok(StatusCode::NO_CONTENT)
}
