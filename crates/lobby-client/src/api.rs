//! REST. Crate-private: the desktop reaches it only through `Client`, Entry and the `Session`,
//! which spawn on the client's runtime.
//!
//! `ApiClient`'s token mutex makes refresh single-flight: a refresh happens while it is held,
//! so concurrent callers wait and then see the fresh pair. A new pair is written to the
//! token store *before* it replaces the old one in memory or is used (persist before use), and
//! tokens are cleared only when the refresh endpoint says 401/403.

mod http;
#[cfg(test)]
mod tests;

use std::{future::Future, io, pin::Pin, sync::Arc, time::Duration};

use lobby_protocol::{
    AccessRequestId, AccessToken, Attachment, ConnId, DeviceId, Emote, EmoteAdd, EmoteName,
    HistoryQuery, JoinOutcome, JoinRequest, JoinStatus, JoinStatusRequest, LobbyInfo,
    MagicCodeRequest, MagicCodeRequested, MagicCodeVerify, Message, MessageEdit, MessageId,
    MessagePage, MessageSend, Operation, OwnerTransfer, Presence, PresenceSet,
    PushSubscriptionRequest, ReactionEmoji, ReactionSet, RefreshRequest, RtcAnswer, RtcRestart,
    SearchQuery, SessionTokens, ShareStart, ShareUpdate, ShareWatch, SignOutRequest, SyncCursor,
    UnixMs, UploadQuery, User, UserId, Username, UsernameChange, VerifyOutcome, VoiceFlags,
    VoiceJoined, paths as gen_paths,
};
use reqwest::{
    Method, StatusCode,
    header::{ACCEPT, CONTENT_LENGTH, CONTENT_TYPE},
};
use serde::{Serialize, de::DeserializeOwned};
use tokio::{
    io::{AsyncRead, AsyncReadExt as _},
    sync::Mutex,
};
use tracing::{info, warn};

pub use self::http::{ApiError, ApiKind, LobbyInfoError};
pub(crate) use self::http::{RESPONSE_MAX_BYTES, check_protocol, is_no_network, read_body};
use self::http::{TokenRefused, empty, json};
use crate::{
    LobbyOrigin,
    drafts::{DraftSource, UploadError},
    tokens::Keychain,
};

pub(crate) const EVENTS_OPEN_TIMEOUT: Duration = Duration::from_secs(15);
pub(crate) const UPLOAD_REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
const UPLOAD_CHUNK: usize = 64 * 1024;

pub(crate) type Progress = Arc<dyn Fn(u64) + Send + Sync>;
/// A token this close to expiry could lapse on its way to the server.
pub(crate) const REFRESH_BEFORE_USE: Duration = Duration::from_secs(60);
/// Sign Out is local-first: the server gets this long, then the device signs out anyway.
pub(crate) const SIGN_OUT_TIMEOUT: Duration = Duration::from_secs(5);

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

    async fn authed_empty(&self, method: Method, path: &str) -> Result<(), ApiError> {
        let url = self.origin.http_url(path);
        self.authed(|token| {
            empty(
                self.http
                    .request(method.clone(), &url)
                    .bearer_auth(token.expose()),
            )
        })
        .await
    }

    async fn authed_send_empty(
        &self,
        method: Method,
        path: &str,
        body: &impl Serialize,
    ) -> Result<(), ApiError> {
        let url = self.origin.http_url(path);
        self.authed(|token| {
            empty(
                self.http
                    .request(method.clone(), &url)
                    .bearer_auth(token.expose())
                    .json(body),
            )
        })
        .await
    }

    async fn authed_json<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
    ) -> Result<T, ApiError> {
        let url = self.origin.http_url(path);
        self.authed(|token| {
            json(
                self.http
                    .request(method.clone(), &url)
                    .bearer_auth(token.expose()),
            )
        })
        .await
    }

    async fn authed_send_json<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: &impl Serialize,
    ) -> Result<T, ApiError> {
        let url = self.origin.http_url(path);
        self.authed(|token| {
            json(
                self.http
                    .request(method.clone(), &url)
                    .bearer_auth(token.expose())
                    .json(body),
            )
        })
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
        self.authed_send_empty(
            Method::PATCH,
            &gen_paths::edit_message(&id),
            &MessageEdit { content },
        )
        .await
    }

    pub async fn delete_message(&self, id: MessageId) -> Result<(), ApiError> {
        self.authed_empty(Method::DELETE, &gen_paths::delete_message(&id))
            .await
    }

    pub async fn set_reaction(
        &self,
        id: MessageId,
        emoji: String,
        active: bool,
    ) -> Result<(), ApiError> {
        let body = ReactionSet {
            active,
            emoji: ReactionEmoji::new(emoji),
        };
        self.authed_send_empty(Method::PUT, &gen_paths::set_reaction(&id), &body)
            .await
    }

    pub async fn set_presence(&self, conn_id: &ConnId, presence: Presence) -> Result<(), ApiError> {
        self.authed_send_empty(
            Method::PUT,
            &gen_paths::set_presence(conn_id),
            &PresenceSet { presence },
        )
        .await
    }

    pub async fn send_typing(&self, conn_id: &ConnId) -> Result<(), ApiError> {
        self.authed_empty(Method::POST, &gen_paths::send_typing(conn_id))
            .await
    }

    pub async fn join_voice(
        &self,
        conn_id: &ConnId,
        flags: VoiceFlags,
    ) -> Result<VoiceJoined, ApiError> {
        self.authed_send_json(Method::POST, &gen_paths::join_voice(conn_id), &flags)
            .await
    }

    pub async fn set_voice_flags(
        &self,
        conn_id: &ConnId,
        flags: VoiceFlags,
    ) -> Result<VoiceFlags, ApiError> {
        self.authed_send_json(Method::PATCH, &gen_paths::set_voice_flags(conn_id), &flags)
            .await
    }

    pub async fn leave_voice(&self, conn_id: &ConnId) -> Result<(), ApiError> {
        self.authed_empty(Method::DELETE, &gen_paths::leave_voice(conn_id))
            .await
    }

    pub async fn send_voice_answer(
        &self,
        conn_id: &ConnId,
        body: &RtcAnswer,
    ) -> Result<(), ApiError> {
        self.authed_send_empty(Method::POST, &gen_paths::send_voice_answer(conn_id), body)
            .await
    }

    pub async fn restart_voice(&self, conn_id: &ConnId, body: &RtcRestart) -> Result<(), ApiError> {
        self.authed_send_empty(Method::POST, &gen_paths::restart_voice(conn_id), body)
            .await
    }

    pub async fn start_screen_share(
        &self,
        conn_id: &ConnId,
        body: &ShareStart,
    ) -> Result<(), ApiError> {
        self.authed_send_empty(Method::POST, &gen_paths::start_screen_share(conn_id), body)
            .await
    }

    pub async fn update_screen_share(
        &self,
        conn_id: &ConnId,
        body: &ShareUpdate,
    ) -> Result<(), ApiError> {
        self.authed_send_empty(
            Method::PATCH,
            &gen_paths::update_screen_share(conn_id),
            body,
        )
        .await
    }

    pub async fn stop_screen_share(&self, conn_id: &ConnId) -> Result<(), ApiError> {
        self.authed_empty(Method::DELETE, &gen_paths::stop_screen_share(conn_id))
            .await
    }

    pub async fn watch_screen_share(
        &self,
        conn_id: &ConnId,
        body: &ShareWatch,
    ) -> Result<(), ApiError> {
        self.authed_send_empty(Method::PUT, &gen_paths::watch_screen_share(conn_id), body)
            .await
    }

    pub async fn unwatch_screen_share(&self, conn_id: &ConnId) -> Result<(), ApiError> {
        self.authed_empty(Method::DELETE, &gen_paths::unwatch_screen_share(conn_id))
            .await
    }

    pub async fn rename(&self, username: &Username) -> Result<User, ApiError> {
        let body = UsernameChange {
            username: username.clone(),
        };
        self.authed_send_json(Method::PATCH, Operation::RenameMe.path(), &body)
            .await
    }

    pub async fn vouch(&self, id: &AccessRequestId) -> Result<(), ApiError> {
        self.authed_empty(Method::POST, &gen_paths::vouch_access_request(id))
            .await
    }

    pub async fn decline(&self, id: &AccessRequestId) -> Result<(), ApiError> {
        self.authed_empty(Method::POST, &gen_paths::decline_access_request(id))
            .await
    }

    pub async fn remove_member(&self, user: &UserId) -> Result<(), ApiError> {
        self.authed_empty(Method::POST, &gen_paths::remove_member(user))
            .await
    }

    pub async fn transfer_ownership(&self, user: &UserId) -> Result<(), ApiError> {
        let body = OwnerTransfer {
            user_id: user.clone(),
        };
        self.authed_send_empty(Method::POST, Operation::TransferOwnership.path(), &body)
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
        self.authed_json(Method::GET, &gen_paths::get_message(&id))
            .await
    }

    pub async fn send_message_rest(&self, body: &MessageSend) -> Result<Message, ApiError> {
        self.authed_send_json(Method::POST, Operation::SendMessage.path(), body)
            .await
    }

    pub async fn put_push_subscription(
        &self,
        body: &PushSubscriptionRequest,
    ) -> Result<(), ApiError> {
        self.authed_send_empty(Method::PUT, Operation::UpsertPushSubscription.path(), body)
            .await
    }

    pub async fn delete_push_subscription(&self, device_id: &str) -> Result<(), ApiError> {
        let id = DeviceId::new(device_id);
        self.authed_empty(Method::DELETE, &gen_paths::delete_push_subscription(&id))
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
        self.authed_json(Method::DELETE, Operation::RemoveLobbyIcon.path())
            .await
    }

    pub async fn remove_avatar(&self) -> Result<User, ApiError> {
        self.authed_json(Method::DELETE, Operation::RemoveAvatar.path())
            .await
    }

    pub async fn add_emote(&self, add: &EmoteAdd) -> Result<Emote, ApiError> {
        self.authed_send_json(Method::POST, Operation::AddEmote.path(), add)
            .await
    }

    pub async fn remove_emote(&self, name: &EmoteName) -> Result<(), ApiError> {
        self.authed_empty(Method::DELETE, &gen_paths::remove_emote(name))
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
