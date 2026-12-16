//! REST. Crate-private: the desktop reaches it only through `Client`, Entry and the `Session`,
//! which spawn on the client's runtime.
//!
//! `ApiClient`'s token mutex makes refresh single-flight: a refresh happens while it is held,
//! so concurrent callers wait and then see the fresh pair. A new pair is written to the
//! token store *before* it replaces the old one in memory or is used (persist before use), and
//! tokens are cleared only when the refresh endpoint says 401/403.

use std::{error::Error as _, future::Future, io, pin::Pin, sync::Arc, time::Duration};

use lobby_protocol::{
    AccessRequestId, AccessToken, Attachment, ConnId, Emote, EmoteAdd, EmoteName, ErrorCode,
    ErrorDetail, ErrorEnvelope, HistoryQuery, JoinOutcome, JoinRequest, JoinStatus,
    JoinStatusRequest, LobbyInfo, MagicCodeRequest, MagicCodeRequested, MagicCodeVerify, Message,
    MessageId, MessagePage, OwnerTransfer, PROTOCOL_VERSION, Presence, PushSubscriptionRequest,
    RefreshRequest, RestMessageSend, RtcAnswer, RtcRestart, SearchQuery, SessionTokens, ShareStart,
    ShareWatch, SignOutRequest, SyncCursor, UnixMs, UploadQuery, User, UserId, Username,
    UsernameChange, VerifyOutcome, VoiceFlags,
    generated::{
        DeviceId, MessageEdit as GenMessageEdit, Operation, PresenceSet as GenPresenceSet,
        ReactionEmoji, ReactionSet as GenReactionSet, ShareUpdate as GenShareUpdate, VoiceJoined,
        paths as gen_paths,
    },
};
use reqwest::{
    Method, RequestBuilder, StatusCode,
    header::{ACCEPT, CONTENT_LENGTH, CONTENT_TYPE},
};
use serde::{Serialize, de::DeserializeOwned};
use tokio::{
    io::{AsyncRead, AsyncReadExt as _},
    sync::Mutex,
};
use tracing::{info, warn};

use crate::{
    LobbyOrigin, copy,
    drafts::{DraftSource, UploadError},
    tokens::{Keychain, TokenStoreError},
};

pub(crate) const JSON_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
pub(crate) const EVENTS_OPEN_TIMEOUT: Duration = Duration::from_secs(15);
pub(crate) const UPLOAD_REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
const UPLOAD_CHUNK: usize = 64 * 1024;
/// The most a response, or a WebSocket message, from the Lobby may weigh. The largest honest one
/// is a page of 200 Messages of 8000 characters at their longest, about 10 MiB.
pub(crate) const RESPONSE_MAX_BYTES: usize = 16 * 1024 * 1024;

pub(crate) type Progress = Arc<dyn Fn(u64) + Send + Sync>;
/// A token this close to expiry could lapse on its way to the server.
pub(crate) const REFRESH_BEFORE_USE: Duration = Duration::from_secs(60);
/// Sign Out is local-first: the server gets this long, then the device signs out anyway.
pub(crate) const SIGN_OUT_TIMEOUT: Duration = Duration::from_secs(5);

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
    fn new(status: Option<u16>, kind: ApiKind, message: impl Into<String>) -> Self {
        Self {
            status,
            kind,
            message: message.into(),
            retry_after: None,
            detail: None,
        }
    }

    /// The Lobby answered with something this client cannot read.
    fn unexpected(status: Option<u16>) -> Self {
        Self::new(status, ApiKind::Decode, copy::UNEXPECTED_RESPONSE)
    }

    fn session_expired() -> Self {
        Self::new(None, ApiKind::SessionExpired, copy::SESSION_EXPIRED)
    }

    fn keychain(e: &TokenStoreError) -> Self {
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

/// An error [`ApiClient::authed`] can tell a refused access token from: the plain API error and
/// an upload's.
trait TokenRefused: From<ApiError> {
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

async fn json<T: DeserializeOwned>(req: RequestBuilder) -> Result<T, ApiError> {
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

async fn empty(req: RequestBuilder) -> Result<(), ApiError> {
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

pub(crate) async fn request_magic_code(
    http: &reqwest::Client,
    origin: &LobbyOrigin,
    body: MagicCodeRequest,
) -> Result<MagicCodeRequested, ApiError> {
    json(
        http.post(origin.http_url(Operation::RequestMagicCode.path()))
            .json(&body),
    )
    .await
}

pub(crate) async fn verify_magic_code(
    http: &reqwest::Client,
    origin: &LobbyOrigin,
    body: MagicCodeVerify,
) -> Result<VerifyOutcome, ApiError> {
    json(
        http.post(origin.http_url(Operation::VerifyMagicCode.path()))
            .json(&body),
    )
    .await
}

pub(crate) async fn join(
    http: &reqwest::Client,
    origin: &LobbyOrigin,
    body: JoinRequest,
) -> Result<JoinOutcome, ApiError> {
    json(
        http.post(origin.http_url(Operation::JoinLobby.path()))
            .json(&body),
    )
    .await
}

pub(crate) async fn join_status(
    http: &reqwest::Client,
    origin: &LobbyOrigin,
    body: JoinStatusRequest,
) -> Result<JoinStatus, ApiError> {
    json(
        http.post(origin.http_url(Operation::CheckJoinStatus.path()))
            .json(&body),
    )
    .await
}

pub(crate) async fn lobby_info(
    http: &reqwest::Client,
    origin: &LobbyOrigin,
) -> Result<LobbyInfo, ApiError> {
    json(http.get(origin.http_url(Operation::GetLobby.path()))).await
}

pub(crate) async fn checked_lobby_info(
    http: &reqwest::Client,
    origin: &LobbyOrigin,
) -> Result<LobbyInfo, LobbyInfoError> {
    let info = lobby_info(http, origin)
        .await
        .map_err(LobbyInfoError::Api)?;
    check_protocol(info)
}

pub(crate) struct ApiClient {
    http: reqwest::Client,
    media_http: reqwest::Client,
    origin: LobbyOrigin,
    keychain: Keychain,
    tokens: Mutex<Option<SessionTokens>>,
}

impl ApiClient {
    pub fn new(
        http: reqwest::Client,
        media_http: reqwest::Client,
        origin: LobbyOrigin,
        keychain: Keychain,
    ) -> Self {
        Self {
            http,
            media_http,
            origin,
            keychain,
            tokens: Mutex::new(None),
        }
    }

    /// Seeds cached tokens when empty (e.g. after `stored_session` read the store).
    pub async fn seed_tokens(&self, tokens: SessionTokens) {
        let mut slot = self.tokens.lock().await;
        if slot.is_none() {
            *slot = Some(tokens);
        }
    }

    pub fn origin(&self) -> &LobbyOrigin {
        &self.origin
    }

    async fn current<'a>(
        &self,
        slot: &'a mut Option<SessionTokens>,
    ) -> Result<&'a mut Option<SessionTokens>, ApiError> {
        if slot.is_none() {
            *slot = self
                .keychain
                .load(&self.origin)
                .await
                .map_err(|e| ApiError::keychain(&e))?;
        }
        Ok(slot)
    }

    pub async fn access_token(&self) -> Result<(AccessToken, UnixMs), ApiError> {
        self.fresh_within(REFRESH_BEFORE_USE).await
    }

    pub async fn fresh_within(&self, lead: Duration) -> Result<(AccessToken, UnixMs), ApiError> {
        let mut slot = self.tokens.lock().await;
        let tokens = self.current(&mut slot).await?;
        let Some(current) = tokens.as_ref() else {
            return Err(ApiError::session_expired());
        };
        if current.access_expires_at > UnixMs::now().saturating_add(lead) {
            return Ok((current.access_token.clone(), current.access_expires_at));
        }
        let fresh = self.refresh_locked(tokens).await?;
        Ok((fresh.access_token, fresh.access_expires_at))
    }

    /// After a 401 on `stale`: refresh, unless another caller already replaced it.
    pub async fn force_refresh(&self, stale: &AccessToken) -> Result<AccessToken, ApiError> {
        let mut slot = self.tokens.lock().await;
        let tokens = self.current(&mut slot).await?;
        match tokens.as_ref() {
            None => Err(ApiError::session_expired()),
            Some(current) if current.access_token != *stale => Ok(current.access_token.clone()),
            Some(_) => Ok(self.refresh_locked(tokens).await?.access_token),
        }
    }

    pub async fn access_expires_at(&self) -> Option<UnixMs> {
        let mut slot = self.tokens.lock().await;
        let tokens = self.current(&mut slot).await.ok()?;
        tokens.as_ref().map(|t| t.access_expires_at)
    }

    pub async fn clear(&self) {
        let mut slot = self.tokens.lock().await;
        *slot = None;
        if let Err(e) = self.keychain.clear(&self.origin).await {
            warn!(error = %e, "could not clear stored tokens");
        }
    }

    /// Refreshes with the mutex held. The new pair is persisted before it replaces
    /// the old one; 401/403 clears both (the only case that does).
    async fn refresh_locked(
        &self,
        tokens: &mut Option<SessionTokens>,
    ) -> Result<SessionTokens, ApiError> {
        let Some(current) = tokens.as_ref() else {
            return Err(ApiError::session_expired());
        };
        let body = RefreshRequest {
            refresh_token: current.refresh_token.clone(),
        };
        let result: Result<SessionTokens, ApiError> = json(
            self.http
                .post(self.origin.http_url(Operation::RefreshSession.path()))
                .json(&body),
        )
        .await;
        match result {
            Ok(fresh) => {
                self.keychain
                    .save(&self.origin, &fresh)
                    .await
                    .map_err(|e| ApiError::keychain(&e))?;
                info!(
                    access_expires_at = fresh.access_expires_at.0,
                    "tokens refreshed"
                );
                *tokens = Some(fresh.clone());
                Ok(fresh)
            }
            Err(e) if matches!(e.status, Some(401 | 403)) => {
                warn!(error = %e, "refresh refused: signed out of this Lobby");
                *tokens = None;
                if let Err(e) = self.keychain.clear(&self.origin).await {
                    warn!(error = %e, "could not clear stored tokens");
                }
                Err(ApiError::session_expired())
            }
            Err(e) => Err(e),
        }
    }

    async fn get_json<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &impl Serialize,
    ) -> Result<T, ApiError> {
        let url = self.origin.http_url(path);
        self.authed(|token| json(self.http.get(&url).query(query).bearer_auth(token.expose())))
            .await
    }

    async fn post_no_body(&self, path: &str) -> Result<(), ApiError> {
        let url = self.origin.http_url(path);
        self.authed(|token| empty(self.http.post(&url).bearer_auth(token.expose())))
            .await
    }

    async fn post_empty<B: Serialize>(&self, path: &str, body: &B) -> Result<(), ApiError> {
        let url = self.origin.http_url(path);
        self.authed(|token| empty(self.http.post(&url).bearer_auth(token.expose()).json(body)))
            .await
    }

    /// `send` with a fresh access token; a 401 means that token lapsed on its way, so it is
    /// refreshed and `send` runs once more. A second 401 ends the session.
    async fn authed<T, E, Fut>(&self, send: impl Fn(&AccessToken) -> Fut) -> Result<T, E>
    where
        E: TokenRefused,
        Fut: Future<Output = Result<T, E>>,
    {
        self.authed_with_lead(REFRESH_BEFORE_USE, send).await
    }

    async fn authed_with_lead<T, E, Fut>(
        &self,
        lead: Duration,
        send: impl Fn(&AccessToken) -> Fut,
    ) -> Result<T, E>
    where
        E: TokenRefused,
        Fut: Future<Output = Result<T, E>>,
    {
        let (token, _) = self.fresh_within(lead).await?;
        match send(&token).await {
            Err(e) if e.token_refused() => {
                let token = self.force_refresh(&token).await?;
                send(&token).await.map_err(|e| {
                    if e.token_refused() {
                        ApiError::session_expired().into()
                    } else {
                        e
                    }
                })
            }
            other => other,
        }
    }

    /// Opens the live SSE stream (`GET /api/v1/events`) with `token`, no body timeout.
    pub async fn open_events(
        &self,
        presence: Presence,
        last_event_id: Option<&SyncCursor>,
        token: &AccessToken,
    ) -> Result<reqwest::Response, (ApiError, bool)> {
        let presence_str = match presence {
            Presence::Idle => "idle",
            Presence::Dnd => "dnd",
            Presence::Online | Presence::Offline => "online",
        };
        let url = self.origin.http_url(Operation::StreamEvents.path());
        let mut req = self
            .http
            .get(&url)
            .query(&[("presence", presence_str)])
            .header(ACCEPT, "text/event-stream")
            .bearer_auth(token.expose());
        if let Some(sync) = last_event_id {
            req = req.header(
                "Last-Event-ID",
                format!("{}:{}", sync.instance_id, sync.cursor),
            );
        }
        let res = match tokio::time::timeout(EVENTS_OPEN_TIMEOUT, req.send()).await {
            Ok(Ok(res)) => res,
            Ok(Err(e)) => return Err((ApiError::from_reqwest(&e), is_no_network(&e))),
            Err(_) => {
                return Err((
                    ApiError::new(None, ApiKind::Timeout, "The request timed out"),
                    false,
                ));
            }
        };
        let status = res.status();
        if !status.is_success() {
            let body = read_body(res).await.map_err(|e| (e, false))?;
            return Err((ApiError::from_error_response(status, &body), false));
        }
        Ok(res)
    }

    /// Unified heartbeat + live re-auth (`POST /api/v1/connections/{connId}/heartbeat`).
    pub async fn heartbeat(
        &self,
        conn_id: &ConnId,
        lead: Duration,
    ) -> Result<AccessToken, ApiError> {
        let url = self
            .origin
            .http_url(&gen_paths::connection_heartbeat(conn_id));
        self.authed_with_lead(lead, |token| {
            let used = token.clone();
            let req = self.http.post(&url).bearer_auth(token.expose());
            async move {
                empty(req).await?;
                Ok(used)
            }
        })
        .await
    }

    pub async fn edit_message(&self, id: MessageId, content: String) -> Result<(), ApiError> {
        let url = self.origin.http_url(&gen_paths::edit_message(&id));
        let body = GenMessageEdit { content };
        self.authed(|token| {
            empty(
                self.http
                    .patch(&url)
                    .bearer_auth(token.expose())
                    .json(&body),
            )
        })
        .await
    }

    pub async fn delete_message(&self, id: MessageId) -> Result<(), ApiError> {
        let url = self.origin.http_url(&gen_paths::delete_message(&id));
        self.authed(|token| empty(self.http.delete(&url).bearer_auth(token.expose())))
            .await
    }

    pub async fn set_reaction(
        &self,
        id: MessageId,
        emoji: String,
        active: bool,
    ) -> Result<(), ApiError> {
        let url = self.origin.http_url(&gen_paths::set_reaction(&id));
        let body = GenReactionSet {
            active,
            emoji: ReactionEmoji::new(emoji),
        };
        self.authed(|token| empty(self.http.put(&url).bearer_auth(token.expose()).json(&body)))
            .await
    }

    pub async fn set_presence(&self, conn_id: &ConnId, presence: Presence) -> Result<(), ApiError> {
        let url = self.origin.http_url(&gen_paths::set_presence(conn_id));
        let body = GenPresenceSet { presence };
        self.authed(|token| empty(self.http.put(&url).bearer_auth(token.expose()).json(&body)))
            .await
    }

    pub async fn send_typing(&self, conn_id: &ConnId) -> Result<(), ApiError> {
        let url = self.origin.http_url(&gen_paths::send_typing(conn_id));
        self.authed(|token| empty(self.http.post(&url).bearer_auth(token.expose())))
            .await
    }

    pub async fn join_voice(
        &self,
        conn_id: &ConnId,
        flags: VoiceFlags,
    ) -> Result<VoiceJoined, ApiError> {
        let url = self.origin.http_url(&gen_paths::join_voice(conn_id));
        self.authed(|token| {
            json(
                self.http
                    .post(&url)
                    .bearer_auth(token.expose())
                    .json(&flags),
            )
        })
        .await
    }

    pub async fn set_voice_flags(
        &self,
        conn_id: &ConnId,
        flags: VoiceFlags,
    ) -> Result<VoiceFlags, ApiError> {
        let url = self.origin.http_url(&gen_paths::set_voice_flags(conn_id));
        self.authed(|token| {
            json(
                self.http
                    .patch(&url)
                    .bearer_auth(token.expose())
                    .json(&flags),
            )
        })
        .await
    }

    pub async fn leave_voice(&self, conn_id: &ConnId) -> Result<(), ApiError> {
        let url = self.origin.http_url(&gen_paths::leave_voice(conn_id));
        self.authed(|token| empty(self.http.delete(&url).bearer_auth(token.expose())))
            .await
    }

    pub async fn send_voice_answer(
        &self,
        conn_id: &ConnId,
        body: &RtcAnswer,
    ) -> Result<(), ApiError> {
        let url = self.origin.http_url(&gen_paths::send_voice_answer(conn_id));
        self.authed(|token| empty(self.http.post(&url).bearer_auth(token.expose()).json(body)))
            .await
    }

    pub async fn restart_voice(&self, conn_id: &ConnId, body: &RtcRestart) -> Result<(), ApiError> {
        let url = self.origin.http_url(&gen_paths::restart_voice(conn_id));
        self.authed(|token| empty(self.http.post(&url).bearer_auth(token.expose()).json(body)))
            .await
    }

    pub async fn start_screen_share(
        &self,
        conn_id: &ConnId,
        body: &ShareStart,
    ) -> Result<(), ApiError> {
        let url = self
            .origin
            .http_url(&gen_paths::start_screen_share(conn_id));
        self.authed(|token| empty(self.http.post(&url).bearer_auth(token.expose()).json(body)))
            .await
    }

    pub async fn update_screen_share(
        &self,
        conn_id: &ConnId,
        body: &GenShareUpdate,
    ) -> Result<(), ApiError> {
        let url = self
            .origin
            .http_url(&gen_paths::update_screen_share(conn_id));
        self.authed(|token| empty(self.http.patch(&url).bearer_auth(token.expose()).json(body)))
            .await
    }

    pub async fn stop_screen_share(&self, conn_id: &ConnId) -> Result<(), ApiError> {
        let url = self.origin.http_url(&gen_paths::stop_screen_share(conn_id));
        self.authed(|token| empty(self.http.delete(&url).bearer_auth(token.expose())))
            .await
    }

    pub async fn watch_screen_share(
        &self,
        conn_id: &ConnId,
        body: &ShareWatch,
    ) -> Result<(), ApiError> {
        let url = self
            .origin
            .http_url(&gen_paths::watch_screen_share(conn_id));
        self.authed(|token| empty(self.http.put(&url).bearer_auth(token.expose()).json(body)))
            .await
    }

    pub async fn unwatch_screen_share(&self, conn_id: &ConnId) -> Result<(), ApiError> {
        let url = self
            .origin
            .http_url(&gen_paths::unwatch_screen_share(conn_id));
        self.authed(|token| empty(self.http.delete(&url).bearer_auth(token.expose())))
            .await
    }

    pub async fn rename(&self, username: &Username) -> Result<User, ApiError> {
        let body = UsernameChange {
            username: username.clone(),
        };
        let url = self.origin.http_url(Operation::RenameMe.path());
        self.authed(|token| {
            json(
                self.http
                    .patch(&url)
                    .bearer_auth(token.expose())
                    .json(&body),
            )
        })
        .await
    }

    pub async fn vouch(&self, id: &AccessRequestId) -> Result<(), ApiError> {
        self.post_no_body(&gen_paths::vouch_access_request(id))
            .await
    }

    pub async fn decline(&self, id: &AccessRequestId) -> Result<(), ApiError> {
        self.post_no_body(&gen_paths::decline_access_request(id))
            .await
    }

    pub async fn remove_member(&self, user: &UserId) -> Result<(), ApiError> {
        self.post_no_body(&gen_paths::remove_member(user)).await
    }

    pub async fn transfer_ownership(&self, user: &UserId) -> Result<(), ApiError> {
        let body = OwnerTransfer {
            user_id: user.clone(),
        };
        self.post_empty(Operation::TransferOwnership.path(), &body)
            .await
    }

    /// The first half of Sign Out, local-first: takes a usable access token (at most
    /// [`SIGN_OUT_TIMEOUT`]), then clears this Lobby's tokens, in memory and in the store.
    pub async fn forget(&self) -> Option<AccessToken> {
        let token = tokio::time::timeout(SIGN_OUT_TIMEOUT, self.access_token())
            .await
            .ok()
            .and_then(Result::ok)
            .map(|(token, _)| token);
        self.clear().await;
        token
    }

    /// The second half: the Lobby is told with `token`, if it answers within
    /// [`SIGN_OUT_TIMEOUT`]. A Lobby that never hears of it keeps a session nobody holds a token
    /// for.
    pub async fn tell_signed_out(&self, token: Option<AccessToken>, everywhere: bool) {
        let Some(token) = token else {
            warn!("signed out here; no usable token to tell the Lobby");
            return;
        };
        let told = tokio::time::timeout(
            SIGN_OUT_TIMEOUT,
            empty(
                self.http
                    .post(self.origin.http_url(Operation::SignOut.path()))
                    .bearer_auth(token.expose())
                    .json(&SignOutRequest { everywhere }),
            ),
        )
        .await;
        match told {
            Ok(Ok(())) => info!(everywhere, "signed out"),
            Ok(Err(e)) => warn!(error = %e, "sign-out not confirmed by the Lobby; signed out here"),
            Err(_) => warn!("sign-out timed out; signed out here"),
        }
    }

    pub async fn messages(&self, page: Page, limit: u8) -> Result<MessagePage, ApiError> {
        let before = match page {
            Page::Before(id) => Some(id),
            Page::Latest => None,
        };
        let query = HistoryQuery {
            limit: Some(limit),
            before,
        };
        self.get_json(Operation::ListMessages.path(), &query).await
    }

    pub async fn search_messages(
        &self,
        q: &str,
        before: Option<MessageId>,
        limit: u8,
    ) -> Result<MessagePage, ApiError> {
        let query = SearchQuery {
            q: q.to_owned(),
            limit: Some(limit),
            before,
            author: None,
        };
        self.get_json(Operation::SearchMessages.path(), &query)
            .await
    }

    pub async fn get_message(&self, id: MessageId) -> Result<Message, ApiError> {
        let url = self.origin.http_url(&gen_paths::get_message(&id));
        self.authed(|token| json(self.http.get(&url).bearer_auth(token.expose())))
            .await
    }

    pub async fn send_message_rest(&self, body: &RestMessageSend) -> Result<Message, ApiError> {
        let url = self.origin.http_url(Operation::SendMessage.path());
        self.authed(|token| json(self.http.post(&url).bearer_auth(token.expose()).json(body)))
            .await
    }

    pub async fn put_push_subscription(
        &self,
        body: &PushSubscriptionRequest,
    ) -> Result<(), ApiError> {
        let url = self
            .origin
            .http_url(Operation::UpsertPushSubscription.path());
        self.authed(|token| empty(self.http.put(&url).bearer_auth(token.expose()).json(body)))
            .await
    }

    pub async fn delete_push_subscription(&self, device_id: &str) -> Result<(), ApiError> {
        let id = DeviceId::new(device_id);
        let url = self
            .origin
            .http_url(&gen_paths::delete_push_subscription(&id));
        self.authed(|token| empty(self.http.delete(&url).bearer_auth(token.expose())))
            .await
    }

    /// The raw bytes as the body, streamed in [`UPLOAD_CHUNK`]s with `progress` told the
    /// cumulative count. On 401 the token is refreshed
    /// once and the body replayed from its source (a file is opened again).
    pub async fn upload(
        &self,
        source: &DraftSource,
        progress: Progress,
    ) -> Result<Attachment, UploadError> {
        self.send_file(
            Method::POST,
            Operation::UploadAttachment.path(),
            source,
            progress,
        )
        .await
    }

    pub async fn set_avatar(&self, source: &DraftSource) -> Result<User, UploadError> {
        self.send_file(
            Method::PUT,
            Operation::SetAvatar.path(),
            source,
            Arc::new(|_| {}),
        )
        .await
    }

    /// Leave Lobby. Not retried after a 401: the Lobby ends this
    /// Member's sessions, so a second try is from someone who is gone.
    pub async fn leave(&self) -> Result<(), ApiError> {
        let url = self.origin.http_url(Operation::LeaveLobby.path());
        let (token, _) = self.access_token().await?;
        empty(self.http.delete(&url).bearer_auth(token.expose())).await
    }

    pub async fn set_icon(&self, source: &DraftSource) -> Result<LobbyInfo, UploadError> {
        self.send_file(
            Method::PUT,
            Operation::SetLobbyIcon.path(),
            source,
            Arc::new(|_| {}),
        )
        .await
    }

    pub async fn remove_icon(&self) -> Result<LobbyInfo, ApiError> {
        let url = self.origin.http_url(Operation::RemoveLobbyIcon.path());
        self.authed(|token| json(self.http.delete(&url).bearer_auth(token.expose())))
            .await
    }

    pub async fn remove_avatar(&self) -> Result<User, ApiError> {
        let url = self.origin.http_url(Operation::RemoveAvatar.path());
        self.authed(|token| json(self.http.delete(&url).bearer_auth(token.expose())))
            .await
    }

    pub async fn add_emote(&self, add: &EmoteAdd) -> Result<Emote, ApiError> {
        let url = self.origin.http_url(Operation::AddEmote.path());
        self.authed(|token| json(self.http.post(&url).bearer_auth(token.expose()).json(add)))
            .await
    }

    pub async fn remove_emote(&self, name: &EmoteName) -> Result<(), ApiError> {
        let url = self.origin.http_url(&gen_paths::remove_emote(name));
        self.authed(|token| empty(self.http.delete(&url).bearer_auth(token.expose())))
            .await
    }

    async fn send_file<T: DeserializeOwned>(
        &self,
        method: Method,
        route: &str,
        source: &DraftSource,
        progress: Progress,
    ) -> Result<T, UploadError> {
        let query = UploadQuery {
            name: Some(source.name()),
        };
        let url = self.origin.http_url(route);
        self.authed(|token| {
            self.send_file_once(&method, &url, &query, token.clone(), source, &progress)
        })
        .await
    }

    async fn send_file_once<T: DeserializeOwned>(
        &self,
        method: &Method,
        url: &str,
        query: &UploadQuery,
        token: AccessToken,
        source: &DraftSource,
        progress: &Progress,
    ) -> Result<T, UploadError> {
        let (body, len) = upload_body(source, progress.clone()).await?;
        let res = self
            .media_http
            .request(method.clone(), url)
            .query(query)
            .bearer_auth(token.expose())
            .header(CONTENT_TYPE, "application/octet-stream")
            .header(CONTENT_LENGTH, len)
            .body(body)
            .timeout(UPLOAD_REQUEST_TIMEOUT)
            .send()
            .await
            .map_err(|e| UploadError::Api(ApiError::from_reqwest(&e)))?;
        let status = res.status();
        let bytes = read_body(res).await?;
        if status == StatusCode::PAYLOAD_TOO_LARGE {
            return Err(UploadError::TooLarge);
        }
        if !status.is_success() {
            return Err(UploadError::Api(ApiError::from_error_response(
                status, &bytes,
            )));
        }
        serde_json::from_slice(&bytes)
            .map_err(|_| UploadError::Api(ApiError::unexpected(Some(status.as_u16()))))
    }
}

/// The upload's body and its length: the source read in [`UPLOAD_CHUNK`]s, each reported to
/// `progress`. A file's length is that of the handle just opened, not of the stat taken when it
/// was attached, and the body never runs past it, so the declared length holds if the file
/// changed in between.
async fn upload_body(
    source: &DraftSource,
    progress: Progress,
) -> Result<(reqwest::Body, u64), UploadError> {
    let (reader, len): (Pin<Box<dyn AsyncRead + Send>>, u64) = match source {
        DraftSource::File { path, .. } => {
            let opened = async {
                let file = tokio::fs::File::open(path).await?;
                let len = file.metadata().await?.len();
                Ok::<_, io::Error>((file, len))
            };
            let (file, len) = opened.await.map_err(|e| UploadError::Io(e.to_string()))?;
            (Box::pin(file.take(len)), len)
        }
        DraftSource::Bytes { bytes, .. } => {
            (Box::pin(io::Cursor::new(bytes.clone())), bytes.len() as u64)
        }
    };
    let stream = futures_util::stream::try_unfold(
        (reader, 0u64, progress),
        |(mut reader, sent, progress)| async move {
            let mut buf = vec![0u8; UPLOAD_CHUNK];
            let n = reader.read(&mut buf).await?;
            if n == 0 {
                return Ok::<_, io::Error>(None);
            }
            buf.truncate(n);
            let sent = sent + n as u64;
            progress(sent);
            Ok(Some((buf, (reader, sent, progress))))
        },
    );
    Ok((reqwest::Body::wrap_stream(stream), len))
}

/// History page direction for `GET /api/v1/messages`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Page {
    Before(MessageId),
    Latest,
}

#[cfg(test)]
mod tests {
    use lobby_protocol::RefreshToken;

    use super::*;
    use crate::{
        MemoryTokenStore, TokenStore as _,
        testing::{FakeBehavior, FakeLobby, LobbyInfoReply, Observed, RefreshReply},
    };

    fn expiring(tag: &str, access_in: Duration) -> SessionTokens {
        SessionTokens {
            access_token: AccessToken::new(format!("access-{tag}")),
            access_expires_at: UnixMs::now().saturating_add(access_in),
            refresh_token: RefreshToken::new(format!("refresh-{tag}")),
            refresh_expires_at: UnixMs::now().saturating_add(Duration::from_secs(86_400)),
        }
    }

    fn api_for(fake: &FakeLobby, store: &MemoryTokenStore) -> Arc<ApiClient> {
        crate::client::ensure_tls_provider();
        Arc::new(ApiClient::new(
            reqwest::Client::new(),
            reqwest::Client::new(),
            fake.origin(),
            Keychain::new(Arc::new(store.clone())),
        ))
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn ten_concurrent_callers_cause_one_refresh() {
        let mut fake = FakeLobby::start(FakeBehavior::default()).await;
        let store = MemoryTokenStore::new();
        store
            .save(&fake.origin(), &expiring("old", Duration::from_secs(10)))
            .unwrap();
        let api = api_for(&fake, &store);
        let calls = (0..10).map(|_| {
            let api = api.clone();
            tokio::spawn(async move { api.access_token().await })
        });
        let tokens: Vec<_> = futures_util::future::join_all(calls)
            .await
            .into_iter()
            .map(|r| r.unwrap().unwrap().0)
            .collect();
        assert!(
            tokens.iter().all(|t| *t == tokens[0]),
            "everyone sees the fresh pair"
        );
        assert_ne!(tokens[0].expose(), "access-old");
        assert_eq!(fake.next_observed().await, Observed::RefreshRequested);
        assert_eq!(
            fake.observed_now(),
            Vec::<Observed>::new(),
            "exactly one refresh"
        );
        assert_eq!(store.peek(&fake.origin()).unwrap().access_token, tokens[0]);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn only_401_or_403_from_refresh_clears_the_tokens() {
        for (reply, cleared) in [
            (RefreshReply::Status(503), false),
            (RefreshReply::Status(500), false),
            (RefreshReply::Status(401), true),
            (RefreshReply::Status(403), true),
        ] {
            let fake = FakeLobby::start(FakeBehavior {
                refresh: reply.clone(),
                ..FakeBehavior::default()
            })
            .await;
            let store = MemoryTokenStore::new();
            store
                .save(&fake.origin(), &expiring("old", Duration::from_secs(1)))
                .unwrap();
            let api = api_for(&fake, &store);
            let err = api.access_token().await.unwrap_err();
            assert_eq!(store.peek(&fake.origin()).is_none(), cleared, "{reply:?}");
            assert_eq!(
                err.kind == ApiKind::SessionExpired,
                cleared,
                "{reply:?}: {err:?}"
            );
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_response_over_the_size_limit_is_refused() {
        let behavior = FakeBehavior {
            lobby_info: LobbyInfoReply::Oversized,
            ..FakeBehavior::default()
        };
        let fake = FakeLobby::start(behavior).await;
        crate::client::ensure_tls_provider();
        let err = lobby_info(&reqwest::Client::new(), &fake.origin())
            .await
            .unwrap_err();
        assert_eq!(err.kind, ApiKind::Decode, "{err:?}");
        assert_eq!(err.status, Some(200));
    }
}
