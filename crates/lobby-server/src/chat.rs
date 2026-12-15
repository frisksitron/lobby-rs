use std::collections::HashSet;

use axum::{
    Json,
    extract::{Query, State, rejection::QueryRejection},
    http::StatusCode,
};
use lobby_protocol::{
    ErrorCode, Message, MessageDelete, MessageEdit, MessageId, MessagePage, MessageSend,
    ReactionSet, RestMessageSend, Rid, UserId, content, limits,
    routes::{HistoryQuery, SearchQuery},
};
use tokio::time::Instant;
use tracing::debug;

use crate::{
    auth::AuthUser,
    db::messages::{self, Page},
    domain::WriteError,
    error::{ApiError, AppJson, AppPath},
    server::App,
    tiers::ConnId,
};

/// `MESSAGE_SEND` rids become nonces, so they must be long and random.
const NONCE_LEN: std::ops::RangeInclusive<usize> = 16..=64;

#[derive(Debug, thiserror::Error)]
pub enum ChatError {
    #[error("MESSAGE_SEND needs a rid of 16-64 characters")]
    BadNonce,
    #[error("Too many attachments")]
    TooManyAttachments,
    #[error("Message is too long")]
    TooLong,
    #[error(transparent)]
    TooNested(#[from] content::ContentError),
    #[error("You are sending Messages too quickly")]
    RateLimited(Instant),
    #[error("Message is empty")]
    Empty,
    #[error("Invalid reaction emoji")]
    InvalidEmoji,
    #[error(transparent)]
    Write(#[from] WriteError),
}

struct ValidatedSend {
    nonce: Rid,
    content: String,
    attachments: Vec<lobby_protocol::BlobId>,
}

fn validate_send(
    app: &App,
    user: &UserId,
    rid: Option<&Rid>,
    content: String,
    mut attachments: Vec<lobby_protocol::BlobId>,
) -> Result<ValidatedSend, ChatError> {
    let nonce = rid
        .filter(|r| NONCE_LEN.contains(&r.as_str().len()))
        .ok_or(ChatError::BadNonce)?
        .clone();
    let mut seen = HashSet::new();
    attachments.retain(|id| seen.insert(id.clone()));
    if attachments.len() > limits::ATTACHMENTS_MAX {
        return Err(ChatError::TooManyAttachments);
    }
    if content.chars().count() > limits::MESSAGE_MAX_CHARS {
        return Err(ChatError::TooLong);
    }
    if app.limits.enabled() {
        app.lobby
            .try_send_slot(user, Instant::now())
            .map_err(ChatError::RateLimited)?;
    }
    if content.trim().is_empty() && attachments.is_empty() {
        return Err(ChatError::Empty);
    }
    content::parse(&content)?;
    Ok(ValidatedSend {
        nonce,
        content,
        attachments,
    })
}

impl From<ChatError> for ApiError {
    fn from(e: ChatError) -> ApiError {
        match e {
            ChatError::Write(w) => w.into(),
            ChatError::TooLong => ApiError::new(
                StatusCode::BAD_REQUEST,
                ErrorCode::MessageTooLong,
                e.to_string(),
            ),
            ChatError::TooNested(_) => ApiError::new(
                StatusCode::BAD_REQUEST,
                ErrorCode::MessageTooNested,
                "Message is nested too deeply",
            ),
            ChatError::RateLimited(retry_at) => ApiError::rate_limited(
                "You are sending Messages too quickly",
                retry_at.saturating_duration_since(Instant::now()),
            ),
            ChatError::BadNonce
            | ChatError::TooManyAttachments
            | ChatError::Empty
            | ChatError::InvalidEmoji => ApiError::invalid_request(e.to_string()),
        }
    }
}

pub async fn send(
    app: &App,
    user: &UserId,
    conn: ConnId,
    rid: Option<&Rid>,
    cmd: MessageSend,
) -> Result<(), ChatError> {
    let valid = validate_send(app, user, rid, cmd.content, cmd.attachment_ids)?;
    app.domain
        .send_message(
            user.clone(),
            conn,
            valid.nonce,
            valid.content,
            valid.attachments,
            cmd.reply_to,
        )
        .await?;
    Ok(())
}

pub async fn edit(app: &App, user: &UserId, cmd: MessageEdit) -> Result<(), ChatError> {
    if cmd.content.chars().count() > limits::MESSAGE_MAX_CHARS {
        return Err(ChatError::TooLong);
    }
    if app.limits.enabled() {
        app.lobby
            .try_send_slot(user, Instant::now())
            .map_err(ChatError::RateLimited)?;
    }
    if cmd.content.trim().is_empty() {
        return Err(ChatError::Empty);
    }
    content::parse(&cmd.content)?;
    app.domain
        .edit_message(user.clone(), cmd.message_id, cmd.content)
        .await?;
    Ok(())
}

pub async fn delete(app: &App, user: &UserId, cmd: MessageDelete) -> Result<(), ChatError> {
    app.domain
        .delete_message(user.clone(), cmd.message_id)
        .await?;
    Ok(())
}

pub async fn react(app: &App, user: &UserId, cmd: ReactionSet) -> Result<(), ChatError> {
    let emoji = cmd.emoji.trim();
    if emoji.is_empty()
        || emoji.len() > limits::REACTION_EMOJI_MAX_BYTES
        || emoji.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(ChatError::InvalidEmoji);
    }
    if app.limits.enabled() {
        app.lobby
            .try_send_slot(user, Instant::now())
            .map_err(ChatError::RateLimited)?;
    }
    app.domain
        .set_reaction(user.clone(), cmd.message_id, emoji.to_owned(), cmd.active)
        .await?;
    Ok(())
}

pub async fn history(
    State(app): State<App>,
    AuthUser(who): AuthUser,
    query: Result<Query<HistoryQuery>, QueryRejection>,
) -> Result<Json<MessagePage>, ApiError> {
    let Query(query) = query.map_err(|e| ApiError::invalid_request(e.body_text()))?;
    let limit = match query.limit {
        None => limits::HISTORY_DEFAULT,
        Some(l) if (1..=limits::HISTORY_MAX).contains(&l) => l,
        Some(_) => {
            return Err(ApiError::invalid_request(
                "Query parameter 'limit' must be between 1 and 100",
            ));
        }
    };
    let page = match query.before {
        Some(before) => Page::Before(before),
        None => Page::Latest,
    };
    let result = app
        .db
        .read_async(move |db| messages::page(db, page, limit))
        .await?;
    debug!(
        user = %who.user,
        ?page,
        limit,
        returned = result.messages.len(),
        "history page"
    );
    Ok(Json(result))
}

pub async fn get_one(
    State(app): State<App>,
    AuthUser(_who): AuthUser,
    AppPath(id): AppPath<MessageId>,
) -> Result<Json<Message>, ApiError> {
    let message = app
        .db
        .read_async(move |db| messages::get(db, id))
        .await?
        .ok_or_else(|| ApiError::not_found("Message not found"))?;
    Ok(Json(message))
}

pub async fn send_rest(
    State(app): State<App>,
    AuthUser(who): AuthUser,
    AppJson(cmd): AppJson<RestMessageSend>,
) -> Result<(StatusCode, Json<Message>), ApiError> {
    let valid = validate_send(
        &app,
        &who.user,
        Some(&cmd.nonce),
        cmd.content,
        cmd.attachment_ids,
    )?;
    let (message, created) = app
        .domain
        .send_message_rest(
            who.user,
            valid.nonce,
            valid.content,
            valid.attachments,
            cmd.reply_to,
        )
        .await?;
    let status = if created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((status, Json(message)))
}

pub async fn edit_rest(
    State(app): State<App>,
    AuthUser(who): AuthUser,
    AppPath(id): AppPath<MessageId>,
    AppJson(cmd): AppJson<lobby_protocol::generated::MessageEdit>,
) -> Result<StatusCode, ApiError> {
    edit(
        &app,
        &who.user,
        MessageEdit {
            message_id: id,
            content: cmd.content,
        },
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn delete_rest(
    State(app): State<App>,
    AuthUser(who): AuthUser,
    AppPath(id): AppPath<MessageId>,
) -> Result<StatusCode, ApiError> {
    delete(&app, &who.user, MessageDelete { message_id: id }).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn react_rest(
    State(app): State<App>,
    AuthUser(who): AuthUser,
    AppPath(id): AppPath<MessageId>,
    AppJson(cmd): AppJson<lobby_protocol::generated::ReactionSet>,
) -> Result<StatusCode, ApiError> {
    react(
        &app,
        &who.user,
        ReactionSet {
            message_id: id,
            emoji: cmd.emoji.as_str().to_owned(),
            active: cmd.active,
        },
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn search(
    State(app): State<App>,
    AuthUser(who): AuthUser,
    query: Result<Query<SearchQuery>, QueryRejection>,
) -> Result<Json<MessagePage>, ApiError> {
    let Query(query) = query.map_err(|e| ApiError::invalid_request(e.body_text()))?;
    let trimmed = query.q.trim().to_owned();
    if trimmed.is_empty() {
        return Err(ApiError::invalid_request(
            "Query parameter 'q' must not be empty",
        ));
    }
    if trimmed.chars().count() > limits::SEARCH_QUERY_MAX_CHARS {
        return Err(ApiError::invalid_request(format!(
            "Query parameter 'q' must be at most {} characters",
            limits::SEARCH_QUERY_MAX_CHARS
        )));
    }
    let limit = match query.limit {
        None => limits::SEARCH_DEFAULT,
        Some(l) if (1..=limits::SEARCH_MAX).contains(&l) => l,
        Some(_) => {
            return Err(ApiError::invalid_request(format!(
                "Query parameter 'limit' must be between 1 and {}",
                limits::SEARCH_MAX
            )));
        }
    };
    let author = query.author;
    let before = query.before;
    let result = app
        .db
        .read_async(move |db| messages::search(db, &trimmed, author.as_ref(), before, limit))
        .await?;
    debug!(
        user = %who.user,
        returned = result.messages.len(),
        has_more = result.has_more,
        "message search"
    );
    Ok(Json(result))
}
