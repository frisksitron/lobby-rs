//! Black-box HTTP + SSE client for conformance scenarios. Every JSON response and known SSE
//! event payload is validated against the OpenAPI 3.1 JSON Schema before decoding.

use std::{pin::Pin, sync::Arc, time::Duration};

use futures_util::{Stream, StreamExt as _};
use http::{HeaderMap, StatusCode, header};
use lobby_protocol::{
    AccessToken, ConnId, Email, ErrorEnvelope, JoinOutcome, JoinRequest, JoinTicket, LobbyInfo,
    MagicChallenge, MagicCode, MagicCodeRequest, MagicCodeRequested, MagicCodeVerify, Message,
    MessageEdit, MessageId, MessagePage, MessageSend, Nonce, Operation, Presence, PresenceSet,
    ReactionEmoji, ReactionSet, RefreshRequest, RefreshToken, SessionTokens, SseEvent, UserId,
    Username, VerifyOutcome, paths,
};
use reqwest::Method;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use url::Url;

use crate::schema::{SchemaViolation, Validator};

#[derive(Debug, thiserror::Error)]
pub enum ConformanceError {
    #[error("HTTP transport error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("invalid URL: {0}")]
    Url(#[from] url::ParseError),
    #[error("unexpected status {actual} on {op} (expected {expected}): {body}")]
    Status {
        op: &'static str,
        expected: String,
        actual: StatusCode,
        body: String,
    },
    #[error("invalid JSON on {op}: {source}\nbody: {body}")]
    Json {
        op: &'static str,
        body: String,
        #[source]
        source: serde_json::Error,
    },
    #[error("OpenAPI schema violation on {op} ({schema}): {violations:?}")]
    Schema {
        op: &'static str,
        schema: &'static str,
        violations: Vec<SchemaViolation>,
    },
    #[error("protocol assertion failed: {0}")]
    Assertion(String),
    #[error("SSE stream ended before expected event: {0}")]
    StreamEnded(&'static str),
    #[error("timed out waiting for SSE event: {0}")]
    Timeout(&'static str),
}

pub type Result<T> = std::result::Result<T, ConformanceError>;

#[derive(Clone)]
pub struct ConformanceClient {
    base: Url,
    http: reqwest::Client,
    validator: Arc<Validator>,
}

impl ConformanceClient {
    pub fn new(base_url: &str) -> Result<Self> {
        let base = Url::parse(base_url)?;
        let http = reqwest::Client::builder()
            .no_proxy()
            .build()
            .map_err(ConformanceError::Http)?;
        let validator = Arc::new(
            Validator::from_openapi_json(crate::OPENAPI_JSON)
                .map_err(ConformanceError::Assertion)?,
        );
        Ok(Self {
            base,
            http,
            validator,
        })
    }

    pub fn validator(&self) -> &Validator {
        &self.validator
    }

    pub fn raw_http(&self) -> &reqwest::Client {
        &self.http
    }

    fn url(&self, path: &str) -> Result<Url> {
        Ok(self.base.join(path)?)
    }

    fn validate_and_decode<T: DeserializeOwned>(
        &self,
        op: &'static str,
        schema: &'static str,
        body: &str,
    ) -> Result<T> {
        let value: Value = serde_json::from_str(body).map_err(|source| ConformanceError::Json {
            op,
            body: body.to_owned(),
            source,
        })?;
        self.validator
            .validate(schema, &value)
            .map_err(|violations| ConformanceError::Schema {
                op,
                schema,
                violations,
            })?;
        serde_json::from_value(value).map_err(|source| ConformanceError::Json {
            op,
            body: body.to_owned(),
            source,
        })
    }

    async fn get_validated<Res: DeserializeOwned>(
        &self,
        op: &'static str,
        url: Url,
        token: Option<&AccessToken>,
        schema: &'static str,
    ) -> Result<Res> {
        let mut req = self.http.get(url);
        if let Some(tok) = token {
            req = req.bearer_auth(tok.expose());
        }
        let resp = req.send().await?;
        let status = resp.status();
        let text = resp.text().await?;
        if status != StatusCode::OK {
            return Err(ConformanceError::Status {
                op,
                expected: "200".into(),
                actual: status,
                body: text,
            });
        }
        self.validate_and_decode(op, schema, &text)
    }

    async fn post_json<Req: Serialize, Res: DeserializeOwned>(
        &self,
        op: &'static str,
        path: &str,
        token: Option<&AccessToken>,
        body: &Req,
        expected: &[StatusCode],
        schema: &'static str,
    ) -> Result<(StatusCode, Res)> {
        let mut req = self.http.post(self.url(path)?).json(body);
        if let Some(tok) = token {
            req = req.bearer_auth(tok.expose());
        }
        let resp = req.send().await?;
        let status = resp.status();
        let text = resp.text().await?;
        if !expected.contains(&status) {
            return Err(ConformanceError::Status {
                op,
                expected: format!("{expected:?}"),
                actual: status,
                body: text,
            });
        }
        let decoded = self.validate_and_decode(op, schema, &text)?;
        Ok((status, decoded))
    }

    async fn no_content_or_error<Req: Serialize>(
        &self,
        op: &'static str,
        method: Method,
        path: &str,
        token: &AccessToken,
        body: Option<&Req>,
    ) -> Result<(StatusCode, Option<ErrorEnvelope>)> {
        let mut req = self
            .http
            .request(method, self.url(path)?)
            .bearer_auth(token.expose());
        if let Some(payload) = body {
            req = req.json(payload);
        }
        let resp = req.send().await?;
        let status = resp.status();
        let text = resp.text().await?;
        if status == StatusCode::NO_CONTENT {
            return Ok((status, None));
        }
        let err: ErrorEnvelope = self.validate_and_decode(op, "ErrorEnvelope", &text)?;
        Ok((status, Some(err)))
    }

    pub async fn get_lobby(&self) -> Result<LobbyInfo> {
        let url = self.url(Operation::GetLobby.path())?;
        self.get_validated("getLobby", url, None, "LobbyInfo").await
    }

    pub async fn request_magic_code(&self, email: Email) -> Result<MagicCodeRequested> {
        let (_, out) = self
            .post_json(
                "requestMagicCode",
                Operation::RequestMagicCode.path(),
                None,
                &MagicCodeRequest { email },
                &[StatusCode::OK],
                "MagicCodeRequested",
            )
            .await?;
        Ok(out)
    }

    pub async fn verify_magic_code(
        &self,
        challenge: MagicChallenge,
        code: MagicCode,
    ) -> Result<VerifyOutcome> {
        let (_, out) = self
            .post_json(
                "verifyMagicCode",
                Operation::VerifyMagicCode.path(),
                None,
                &MagicCodeVerify { challenge, code },
                &[StatusCode::OK],
                "VerifyOutcome",
            )
            .await?;
        Ok(out)
    }

    pub async fn join_lobby(&self, ticket: JoinTicket, username: Username) -> Result<JoinOutcome> {
        let (_, out) = self
            .post_json(
                "joinLobby",
                Operation::JoinLobby.path(),
                None,
                &JoinRequest { ticket, username },
                &[StatusCode::OK],
                "JoinOutcome",
            )
            .await?;
        Ok(out)
    }

    pub async fn refresh_session(&self, refresh_token: RefreshToken) -> Result<SessionTokens> {
        let (_, out) = self
            .post_json(
                "refreshSession",
                Operation::RefreshSession.path(),
                None,
                &RefreshRequest { refresh_token },
                &[StatusCode::OK],
                "SessionTokens",
            )
            .await?;
        Ok(out)
    }

    pub async fn heartbeat(
        &self,
        token: &AccessToken,
        conn_id: &ConnId,
    ) -> Result<(StatusCode, Option<ErrorEnvelope>)> {
        self.no_content_or_error::<()>(
            "connectionHeartbeat",
            Method::POST,
            &paths::connection_heartbeat(conn_id),
            token,
            None,
        )
        .await
    }

    pub async fn set_presence(
        &self,
        token: &AccessToken,
        conn_id: &ConnId,
        presence: Presence,
    ) -> Result<(StatusCode, Option<ErrorEnvelope>)> {
        self.no_content_or_error(
            "setPresence",
            Method::PUT,
            &paths::set_presence(conn_id),
            token,
            Some(&PresenceSet { presence }),
        )
        .await
    }

    pub async fn send_typing(
        &self,
        token: &AccessToken,
        conn_id: &ConnId,
    ) -> Result<(StatusCode, Option<ErrorEnvelope>)> {
        self.no_content_or_error::<()>(
            "sendTyping",
            Method::POST,
            &paths::send_typing(conn_id),
            token,
            None,
        )
        .await
    }

    pub async fn send_message(
        &self,
        token: &AccessToken,
        nonce: Nonce,
        content: String,
    ) -> Result<(StatusCode, Message)> {
        self.post_json(
            "sendMessage",
            Operation::SendMessage.path(),
            Some(token),
            &MessageSend {
                attachment_ids: Vec::new(),
                content,
                nonce: nonce
                    .as_str()
                    .parse()
                    .expect("conformance send nonce is 16-64 chars"),
                reply_to: None,
            },
            &[StatusCode::CREATED, StatusCode::OK],
            "Message",
        )
        .await
    }

    pub async fn list_messages(
        &self,
        token: &AccessToken,
        before: Option<MessageId>,
        limit: Option<u8>,
    ) -> Result<MessagePage> {
        let mut url = self.url(Operation::ListMessages.path())?;
        {
            let mut q = url.query_pairs_mut();
            if let Some(b) = before {
                q.append_pair("before", &b.to_string());
            }
            if let Some(l) = limit {
                q.append_pair("limit", &l.to_string());
            }
        }
        self.get_validated("listMessages", url, Some(token), "MessagePage")
            .await
    }

    pub async fn get_message(&self, token: &AccessToken, id: MessageId) -> Result<Message> {
        let url = self.url(&paths::get_message(&id))?;
        self.get_validated("getMessage", url, Some(token), "Message")
            .await
    }

    pub async fn edit_message(
        &self,
        token: &AccessToken,
        id: MessageId,
        content: String,
    ) -> Result<(StatusCode, Option<ErrorEnvelope>)> {
        self.no_content_or_error(
            "editMessage",
            Method::PATCH,
            &paths::edit_message(&id),
            token,
            Some(&MessageEdit { content }),
        )
        .await
    }

    pub async fn delete_message(
        &self,
        token: &AccessToken,
        id: MessageId,
    ) -> Result<(StatusCode, Option<ErrorEnvelope>)> {
        self.no_content_or_error::<()>(
            "deleteMessage",
            Method::DELETE,
            &paths::delete_message(&id),
            token,
            None,
        )
        .await
    }

    pub async fn set_reaction(
        &self,
        token: &AccessToken,
        id: MessageId,
        emoji: &str,
        active: bool,
    ) -> Result<(StatusCode, Option<ErrorEnvelope>)> {
        self.no_content_or_error(
            "setReaction",
            Method::PUT,
            &paths::set_reaction(&id),
            token,
            Some(&ReactionSet {
                active,
                emoji: ReactionEmoji::new(emoji),
            }),
        )
        .await
    }

    pub async fn search_messages(
        &self,
        token: &AccessToken,
        q: &str,
        author: Option<&UserId>,
    ) -> Result<MessagePage> {
        let mut url = self.url(Operation::SearchMessages.path())?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("q", q);
            if let Some(a) = author {
                pairs.append_pair("author", a.as_str());
            }
        }
        self.get_validated("searchMessages", url, Some(token), "MessagePage")
            .await
    }

    pub async fn open_events(
        &self,
        token: &AccessToken,
        presence: Option<Presence>,
        last_event_id: Option<&str>,
    ) -> Result<SseStream> {
        let mut url = self.url(Operation::StreamEvents.path())?;
        if let Some(p) = presence {
            let p_str = match p {
                Presence::Online => "online",
                Presence::Idle => "idle",
                Presence::Dnd => "dnd",
                Presence::Offline => "offline",
            };
            url.query_pairs_mut().append_pair("presence", p_str);
        }
        let mut req = self.http.get(url).bearer_auth(token.expose());
        if let Some(id) = last_event_id {
            req = req.header("Last-Event-ID", id);
        }
        let resp = req.send().await?;
        let status = resp.status();
        if status != StatusCode::OK {
            let text = resp.text().await?;
            return Err(ConformanceError::Status {
                op: "streamEvents",
                expected: "200".into(),
                actual: status,
                body: text,
            });
        }
        let content_type = resp
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if !content_type.starts_with("text/event-stream") {
            return Err(ConformanceError::Assertion(format!(
                "expected text/event-stream Content-Type, got {content_type:?}"
            )));
        }
        let headers = resp.headers().clone();
        let bytes = Box::pin(resp.bytes_stream());
        Ok(SseStream {
            headers,
            bytes,
            decoder: lobby_protocol::sse::SseDecoder::new(4 * 1024 * 1024),
            eof: false,
            validator: self.validator.clone(),
        })
    }
}

#[derive(Debug, Clone)]
pub struct ReceivedSse {
    pub event_name: String,
    pub id: Option<String>,
    pub event: Option<SseEvent>,
}

type ByteStream =
    Pin<Box<dyn Stream<Item = std::result::Result<bytes::Bytes, reqwest::Error>> + Send>>;

pub struct SseStream {
    headers: HeaderMap,
    bytes: ByteStream,
    decoder: lobby_protocol::sse::SseDecoder,
    eof: bool,
    validator: Arc<Validator>,
}

impl SseStream {
    pub fn headers(&self) -> &HeaderMap {
        &self.headers
    }

    pub async fn next_event(
        &mut self,
        timeout: Duration,
        label: &'static str,
    ) -> Result<ReceivedSse> {
        tokio::time::timeout(timeout, self.next_event_inner())
            .await
            .map_err(|_| ConformanceError::Timeout(label))?
            .ok_or(ConformanceError::StreamEnded(label))?
    }

    pub async fn expect_eof(&mut self, timeout: Duration) -> Result<()> {
        let res = tokio::time::timeout(timeout, self.next_event_inner())
            .await
            .map_err(|_| ConformanceError::Timeout("eof"))?;
        match res {
            None => Ok(()),
            Some(Ok(ev)) => Err(ConformanceError::Assertion(format!(
                "expected SSE EOF, got event `{}`",
                ev.event_name
            ))),
            Some(Err(e)) => Err(e),
        }
    }

    async fn next_event_inner(&mut self) -> Option<Result<ReceivedSse>> {
        loop {
            match self.decoder.next_item() {
                Ok(Some(lobby_protocol::sse::SseItem::Comment)) => continue,
                Ok(Some(lobby_protocol::sse::SseItem::Frame(frame))) => {
                    return Some(self.decode_frame(frame));
                }
                Ok(None) => {}
                Err(e) => return Some(Err(ConformanceError::Assertion(e.to_string()))),
            }
            if self.eof {
                self.decoder.finish_eof();
                return None;
            }
            match self.bytes.next().await {
                Some(Ok(chunk)) => {
                    if let Err(e) = self.decoder.push(&chunk) {
                        return Some(Err(ConformanceError::Assertion(e.to_string())));
                    }
                }
                Some(Err(e)) => return Some(Err(ConformanceError::Http(e))),
                None => self.eof = true,
            }
        }
    }

    fn decode_frame(&self, frame: lobby_protocol::sse::RawSseFrame) -> Result<ReceivedSse> {
        let parsed = SseEvent::decode(&frame.event, &frame.data).map_err(|e| {
            ConformanceError::Assertion(format!("failed decoding SSE `{}`: {e}", frame.event))
        })?;
        if parsed.is_some() {
            let json: Value =
                serde_json::from_str(&frame.data).map_err(|source| ConformanceError::Json {
                    op: "sse",
                    body: frame.data.clone(),
                    source,
                })?;
            self.validator
                .validate_sse_event(&frame.event, &json)
                .map_err(|violations| ConformanceError::Schema {
                    op: "sse",
                    schema: "SseEvents",
                    violations,
                })?;
        }
        Ok(ReceivedSse {
            event_name: frame.event,
            id: frame.id,
            event: parsed,
        })
    }
}
