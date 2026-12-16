//! Black-box HTTP + SSE client for conformance scenarios. Every JSON response and known SSE
//! event payload is validated against the OpenAPI 3.1 JSON Schema before decoding.

use std::{pin::Pin, sync::Arc, time::Duration};

use futures_util::{Stream, StreamExt as _};
use http::{HeaderMap, StatusCode, header};
use lobby_protocol::{
    AccessToken, ConnId, Email, JoinTicket, MagicChallenge, MagicCode, MessageId, Nonce, Presence,
    RefreshToken, UserId, Username,
    generated::{
        ErrorEnvelope, JoinOutcome, JoinRequest, LobbyInfo, MagicCodeRequest, MagicCodeRequested,
        MagicCodeVerify, Message, MessageEdit, MessagePage, MessageSend, Operation, PresenceSet,
        ReactionEmoji, ReactionSet, RefreshRequest, SendNonce, SessionTokens, SseEvent,
        VerifyOutcome, paths,
    },
};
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

    pub async fn get_lobby(&self) -> Result<LobbyInfo> {
        let resp = self
            .http
            .get(self.url(Operation::GetLobby.path())?)
            .send()
            .await?;
        let status = resp.status();
        let text = resp.text().await?;
        if status != StatusCode::OK {
            return Err(ConformanceError::Status {
                op: "getLobby",
                expected: "200".into(),
                actual: status,
                body: text,
            });
        }
        self.validate_and_decode("getLobby", "LobbyInfo", &text)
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
        let path = paths::connection_heartbeat(conn_id);
        let resp = self
            .http
            .post(self.url(&path)?)
            .bearer_auth(token.expose())
            .send()
            .await?;
        let status = resp.status();
        let text = resp.text().await?;
        if status == StatusCode::NO_CONTENT {
            return Ok((status, None));
        }
        let err: ErrorEnvelope =
            self.validate_and_decode("connectionHeartbeat", "ErrorEnvelope", &text)?;
        Ok((status, Some(err)))
    }

    pub async fn set_presence(
        &self,
        token: &AccessToken,
        conn_id: &ConnId,
        presence: Presence,
    ) -> Result<(StatusCode, Option<ErrorEnvelope>)> {
        let path = paths::set_presence(conn_id);
        let resp = self
            .http
            .put(self.url(&path)?)
            .bearer_auth(token.expose())
            .json(&PresenceSet { presence })
            .send()
            .await?;
        let status = resp.status();
        let text = resp.text().await?;
        if status == StatusCode::NO_CONTENT {
            return Ok((status, None));
        }
        let err: ErrorEnvelope = self.validate_and_decode("setPresence", "ErrorEnvelope", &text)?;
        Ok((status, Some(err)))
    }

    pub async fn send_typing(
        &self,
        token: &AccessToken,
        conn_id: &ConnId,
    ) -> Result<(StatusCode, Option<ErrorEnvelope>)> {
        let path = paths::send_typing(conn_id);
        let resp = self
            .http
            .post(self.url(&path)?)
            .bearer_auth(token.expose())
            .send()
            .await?;
        let status = resp.status();
        let text = resp.text().await?;
        if status == StatusCode::NO_CONTENT {
            return Ok((status, None));
        }
        let err: ErrorEnvelope = self.validate_and_decode("sendTyping", "ErrorEnvelope", &text)?;
        Ok((status, Some(err)))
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
                nonce: SendNonce::new(nonce.as_str()),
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
        let resp = self
            .http
            .get(url)
            .bearer_auth(token.expose())
            .send()
            .await?;
        let status = resp.status();
        let text = resp.text().await?;
        if status != StatusCode::OK {
            return Err(ConformanceError::Status {
                op: "listMessages",
                expected: "200".into(),
                actual: status,
                body: text,
            });
        }
        self.validate_and_decode("listMessages", "MessagePage", &text)
    }

    pub async fn get_message(&self, token: &AccessToken, id: MessageId) -> Result<Message> {
        let path = paths::get_message(&id);
        let resp = self
            .http
            .get(self.url(&path)?)
            .bearer_auth(token.expose())
            .send()
            .await?;
        let status = resp.status();
        let text = resp.text().await?;
        if status != StatusCode::OK {
            return Err(ConformanceError::Status {
                op: "getMessage",
                expected: "200".into(),
                actual: status,
                body: text,
            });
        }
        self.validate_and_decode("getMessage", "Message", &text)
    }

    pub async fn edit_message(
        &self,
        token: &AccessToken,
        id: MessageId,
        content: String,
    ) -> Result<(StatusCode, Option<ErrorEnvelope>)> {
        let path = paths::edit_message(&id);
        let resp = self
            .http
            .patch(self.url(&path)?)
            .bearer_auth(token.expose())
            .json(&MessageEdit { content })
            .send()
            .await?;
        let status = resp.status();
        let text = resp.text().await?;
        if status == StatusCode::NO_CONTENT {
            return Ok((status, None));
        }
        let err: ErrorEnvelope = self.validate_and_decode("editMessage", "ErrorEnvelope", &text)?;
        Ok((status, Some(err)))
    }

    pub async fn delete_message(
        &self,
        token: &AccessToken,
        id: MessageId,
    ) -> Result<(StatusCode, Option<ErrorEnvelope>)> {
        let path = paths::delete_message(&id);
        let resp = self
            .http
            .delete(self.url(&path)?)
            .bearer_auth(token.expose())
            .send()
            .await?;
        let status = resp.status();
        let text = resp.text().await?;
        if status == StatusCode::NO_CONTENT {
            return Ok((status, None));
        }
        let err: ErrorEnvelope =
            self.validate_and_decode("deleteMessage", "ErrorEnvelope", &text)?;
        Ok((status, Some(err)))
    }

    pub async fn set_reaction(
        &self,
        token: &AccessToken,
        id: MessageId,
        emoji: &str,
        active: bool,
    ) -> Result<(StatusCode, Option<ErrorEnvelope>)> {
        let path = paths::set_reaction(&id);
        let resp = self
            .http
            .put(self.url(&path)?)
            .bearer_auth(token.expose())
            .json(&ReactionSet {
                active,
                emoji: ReactionEmoji::new(emoji),
            })
            .send()
            .await?;
        let status = resp.status();
        let text = resp.text().await?;
        if status == StatusCode::NO_CONTENT {
            return Ok((status, None));
        }
        let err: ErrorEnvelope = self.validate_and_decode("setReaction", "ErrorEnvelope", &text)?;
        Ok((status, Some(err)))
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
        let resp = self
            .http
            .get(url)
            .bearer_auth(token.expose())
            .send()
            .await?;
        let status = resp.status();
        let text = resp.text().await?;
        if status != StatusCode::OK {
            return Err(ConformanceError::Status {
                op: "searchMessages",
                expected: "200".into(),
                actual: status,
                body: text,
            });
        }
        self.validate_and_decode("searchMessages", "MessagePage", &text)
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
            buf: Vec::new(),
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
    buf: Vec<u8>,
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
            if let Some(frame) = self.take_frame() {
                return Some(self.parse_frame(&frame));
            }
            match self.bytes.next().await {
                Some(Ok(chunk)) => {
                    self.buf.extend_from_slice(&chunk);
                }
                Some(Err(e)) => return Some(Err(ConformanceError::Http(e))),
                None => return None,
            }
        }
    }

    fn take_frame(&mut self) -> Option<String> {
        let mut i = 0;
        while i + 1 < self.buf.len() {
            if self.buf[i] == b'\n' && self.buf[i + 1] == b'\n' {
                let raw = self.buf.drain(..i + 2).collect::<Vec<u8>>();
                return Some(String::from_utf8_lossy(&raw[..raw.len() - 2]).into_owned());
            }
            if i + 3 < self.buf.len()
                && self.buf[i] == b'\r'
                && self.buf[i + 1] == b'\n'
                && self.buf[i + 2] == b'\r'
                && self.buf[i + 3] == b'\n'
            {
                let raw = self.buf.drain(..i + 4).collect::<Vec<u8>>();
                return Some(String::from_utf8_lossy(&raw[..raw.len() - 4]).into_owned());
            }
            i += 1;
        }
        None
    }

    fn parse_frame(&self, raw: &str) -> Result<ReceivedSse> {
        let mut event_name = "message".to_owned();
        let mut id = None;
        let mut data_lines = Vec::new();
        for line in raw.lines() {
            if line.starts_with(':') || line.is_empty() {
                continue;
            }
            let (field, val) = match line.split_once(':') {
                Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
                None => (line, ""),
            };
            match field {
                "event" => event_name = val.to_owned(),
                "id" => id = Some(val.to_owned()),
                "data" => data_lines.push(val),
                _ => {}
            }
        }
        let data = data_lines.join("\n");
        let parsed = SseEvent::decode(&event_name, &data).map_err(|e| {
            ConformanceError::Assertion(format!("failed decoding SSE `{event_name}`: {e}"))
        })?;
        if parsed.is_some() {
            let json: Value =
                serde_json::from_str(&data).map_err(|source| ConformanceError::Json {
                    op: "sse",
                    body: data.clone(),
                    source,
                })?;
            self.validator
                .validate_sse_event(&event_name, &json)
                .map_err(|violations| ConformanceError::Schema {
                    op: "sse",
                    schema: "SseEvents",
                    violations,
                })?;
        }
        Ok(ReceivedSse {
            event_name,
            id,
            event: parsed,
        })
    }
}
