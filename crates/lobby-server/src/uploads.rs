//! Upload routes: chat attachments (`POST /api/v1/uploads`), avatars (`PUT`/`DELETE
//! /api/v1/users/me/avatar`) and the Lobby's icon (`PUT`/`DELETE /api/v1/lobby/icon`). Every
//! upload is staged before the write is accepted; `domain::files` swaps the rows.

use axum::{
    Json,
    body::Body,
    extract::{Query, State},
    http::{HeaderMap, StatusCode, header},
};
use lobby_protocol::{Attachment, LobbyInfo, User, routes::UploadQuery};
use tracing::debug;

use crate::{
    auth::AuthUser,
    blobs::{BlobError, BlobKind},
    domain::Staged,
    error::ApiError,
    server::App,
};

/// A body that says up front that it is too big is refused before a byte of it is read.
fn refuse_declared_too_large(app: &App, headers: &HeaderMap) -> Result<(), BlobError> {
    let declared = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    if declared.is_some_and(|n| n > app.blobs.max_bytes()) {
        return Err(BlobError::TooLarge);
    }
    Ok(())
}

/// Extractor order: state, auth, then the query, headers and the body. Decoding and encoding the
/// preview finish before the write is accepted.
pub async fn create(
    State(app): State<App>,
    AuthUser(who): AuthUser,
    Query(q): Query<UploadQuery>,
    headers: HeaderMap,
    body: Body,
) -> Result<(StatusCode, Json<Attachment>), ApiError> {
    refuse_declared_too_large(&app, &headers)?;
    let staged = Staged::upload(
        &app.blobs,
        &app.cpu,
        BlobKind::ChatAttachment,
        q.name.as_deref(),
        body.into_data_stream(),
    )
    .await?;
    let attachment = app.domain.store_upload(who.user, staged).await?;
    debug!(blob = %attachment.id, size = attachment.size, "upload stored");
    Ok((StatusCode::CREATED, Json(attachment)))
}

pub async fn set_avatar(
    State(app): State<App>,
    AuthUser(me): AuthUser,
    Query(q): Query<UploadQuery>,
    headers: HeaderMap,
    body: Body,
) -> Result<Json<User>, ApiError> {
    refuse_declared_too_large(&app, &headers)?;
    let staged = Staged::upload(
        &app.blobs,
        &app.cpu,
        BlobKind::Avatar,
        q.name.as_deref(),
        body.into_data_stream(),
    )
    .await?;
    Ok(Json(app.domain.set_avatar(me.user, Some(staged)).await?))
}

pub async fn remove_avatar(
    State(app): State<App>,
    AuthUser(me): AuthUser,
) -> Result<Json<User>, ApiError> {
    Ok(Json(app.domain.set_avatar(me.user, None).await?))
}

pub async fn set_icon(
    State(app): State<App>,
    AuthUser(me): AuthUser,
    Query(q): Query<UploadQuery>,
    headers: HeaderMap,
    body: Body,
) -> Result<Json<LobbyInfo>, ApiError> {
    refuse_declared_too_large(&app, &headers)?;
    let staged = Staged::upload(
        &app.blobs,
        &app.cpu,
        BlobKind::LobbyIcon,
        q.name.as_deref(),
        body.into_data_stream(),
    )
    .await?;
    Ok(Json(app.domain.set_icon(me.user, Some(staged)).await?))
}

pub async fn remove_icon(
    State(app): State<App>,
    AuthUser(me): AuthUser,
) -> Result<Json<LobbyInfo>, ApiError> {
    Ok(Json(app.domain.set_icon(me.user, None).await?))
}
