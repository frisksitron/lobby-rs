//! Low-level HTTP error types, response body caps, and JSON/empty helpers for `api`.

use std::{error::Error as _, io, time::Duration};

use lobby_protocol::{ErrorCode, ErrorDetail, ErrorEnvelope, LobbyInfo, PROTOCOL_VERSION};
use reqwest::{RequestBuilder, StatusCode};
use serde::de::DeserializeOwned;
use tracing::warn;

use crate::{copy, drafts::UploadError, tokens::TokenStoreError};

pub(crate) const JSON_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// The most a response, or an SSE frame, from the Lobby may weigh. The largest honest one
/// is a page of 200 Messages of 8000 characters at their longest, about 10 MiB.
pub(crate) const RESPONSE_MAX_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct ApiError {
    pub status: Option<u16>,
    pub kind: ApiKind,
    pub message: String,
    /// On a 429: how long until the Lobby takes the next try (`retryAfterMs`, relative, so a
    /// skewed clock does not matter).
    pub retry_after: Option<Duration>,
    pub detail: Option<ErrorDetail>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApiKind {
    Server(ErrorCode),
    Network,
    Timeout,
    Decode,
    SessionExpired,
    /// The token store failed; tokens are never kept in memory only.
    KeychainUnavailable,
}

impl ApiError {
    pub(super) fn new(status: Option<u16>, kind: ApiKind, message: impl Into<String>) -> Self {
        Self {
            status,
            kind,
            message: message.into(),
            retry_after: None,
            detail: None,
        }
    }

    /// The Lobby answered with something this client cannot read.
    pub(super) fn unexpected(status: Option<u16>) -> Self {
        Self::new(status, ApiKind::Decode, copy::UNEXPECTED_RESPONSE)
    }

    pub(super) fn session_expired() -> Self {
        Self::new(None, ApiKind::SessionExpired, copy::SESSION_EXPIRED)
    }

    pub(super) fn keychain(e: &TokenStoreError) -> Self {
        warn!(error = %e, "token store failed");
        Self::new(
            None,
            ApiKind::KeychainUnavailable,
            copy::KEYCHAIN_UNAVAILABLE,
        )
    }

    pub fn is_retryable(&self) -> bool {
        match self.kind {
            ApiKind::Network | ApiKind::Timeout => true,
            ApiKind::Server(ErrorCode::RateLimited) => true,
            ApiKind::Server(_) => self.status.is_some_and(|s| s >= 500),
            ApiKind::Decode | ApiKind::SessionExpired | ApiKind::KeychainUnavailable => false,
        }
    }

    /// The user sees fixed copy; the cause (DNS, TLS, refused, …) goes to the support log here,
    /// in the caller's span, since `ApiError` does not keep it.
    pub(crate) fn from_reqwest(e: &reqwest::Error) -> Self {
        warn!(error = %error_chain(e), "request failed");
        let status = e.status().map(|s| s.as_u16());
        if e.is_timeout() {
            Self::new(status, ApiKind::Timeout, "The request timed out")
        } else if e.is_decode() {
            Self::unexpected(status)
        } else {
            Self::new(status, ApiKind::Network, copy::NETWORK_ERROR)
        }
    }

    pub(crate) fn from_error_response(status: StatusCode, body: &[u8]) -> Self {
        match serde_json::from_slice::<ErrorEnvelope>(body) {
            Ok(ErrorEnvelope { error }) => Self {
                status: Some(status.as_u16()),
                kind: ApiKind::Server(error.code),
                message: copy::server_error(error.code, &error.message),
                retry_after: error.retry_after_ms.map(Duration::from_millis),
                detail: error.detail,
            },
            Err(_) => Self::unexpected(Some(status.as_u16())),
        }
    }
}

/// Why `GET /lobby` did not reach a Lobby this client can talk to. `Display` is the user copy;
/// the cause is logged where it happened.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LobbyInfoError {
    #[error("{}", copy::FAILED_TO_CONNECT)]
    Api(#[source] ApiError),
    #[error("{}", copy::PROTOCOL_MISMATCH)]
    ProtocolMismatch { server: u32 },
}

pub(crate) fn check_protocol(info: LobbyInfo) -> Result<LobbyInfo, LobbyInfoError> {
    if info.protocol_version == PROTOCOL_VERSION {
        Ok(info)
    } else {
        warn!(
            server = info.protocol_version,
            client = PROTOCOL_VERSION,
            "protocol mismatch"
        );
        Err(LobbyInfoError::ProtocolMismatch {
            server: info.protocol_version,
        })
    }
}

pub(crate) fn is_no_network(e: &reqwest::Error) -> bool {
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(e);
    while let Some(cause) = source {
        if let Some(io) = cause.downcast_ref::<io::Error>()
            && matches!(
                io.kind(),
                io::ErrorKind::NetworkUnreachable
                    | io::ErrorKind::HostUnreachable
                    | io::ErrorKind::NetworkDown
            )
        {
            return true;
        }
        source = cause.source();
    }
    false
}

/// `e` and its sources: reqwest's own message names only the URL.
fn error_chain(e: &reqwest::Error) -> String {
    let mut chain = e.to_string();
    let mut source = e.source();
    while let Some(cause) = source {
        chain.push_str(": ");
        chain.push_str(&cause.to_string());
        source = cause.source();
    }
    chain
}

/// An error [`super::ApiClient::authed`] can tell a refused access token from: the plain API error
/// and an upload's.
pub(super) trait TokenRefused: From<ApiError> {
    fn token_refused(&self) -> bool;
}

impl TokenRefused for ApiError {
    fn token_refused(&self) -> bool {
        self.status == Some(401)
    }
}

impl From<ApiError> for UploadError {
    fn from(e: ApiError) -> Self {
        UploadError::Api(e)
    }
}

impl TokenRefused for UploadError {
    fn token_refused(&self) -> bool {
        matches!(self, UploadError::Api(e) if e.token_refused())
    }
}

pub(super) async fn json<T: DeserializeOwned>(req: RequestBuilder) -> Result<T, ApiError> {
    let res = req
        .timeout(JSON_REQUEST_TIMEOUT)
        .send()
        .await
        .map_err(|e| ApiError::from_reqwest(&e))?;
    let status = res.status();
    let body = read_body(res).await?;
    if !status.is_success() {
        return Err(ApiError::from_error_response(status, &body));
    }
    serde_json::from_slice(&body).map_err(|_| ApiError::unexpected(Some(status.as_u16())))
}

pub(super) async fn empty(req: RequestBuilder) -> Result<(), ApiError> {
    let res = req
        .timeout(JSON_REQUEST_TIMEOUT)
        .send()
        .await
        .map_err(|e| ApiError::from_reqwest(&e))?;
    let status = res.status();
    if status.is_success() {
        return Ok(());
    }
    let body = read_body(res).await?;
    Err(ApiError::from_error_response(status, &body))
}

/// The body of a response, read until it ends or passes [`RESPONSE_MAX_BYTES`]. A Lobby that
/// sends more is not one this client can talk to, whatever its `Content-Length` says.
pub(crate) async fn read_body(mut res: reqwest::Response) -> Result<Vec<u8>, ApiError> {
    let mut body = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(|e| ApiError::from_reqwest(&e))? {
        if body.len() + chunk.len() > RESPONSE_MAX_BYTES {
            warn!("response body over the size limit");
            return Err(ApiError::unexpected(Some(res.status().as_u16())));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}
