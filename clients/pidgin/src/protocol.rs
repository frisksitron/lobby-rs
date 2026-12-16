//! Standalone Lobby Protocol v1 wire types, HTTP helpers, and incremental SSE parser.
//!
//! Built strictly from `spec/generated/openapi.json` and `spec/PROTOCOL.md` with zero dependency
//! on `lobby-protocol` or `lobby-client`.

use std::{
    io::{self, BufRead},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: u32 = 1;
pub const SYNC_DELTA_MAX: usize = 500;

pub fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Generates a 32-hex-char random-looking nonce (valid 16..=64 ASCII `[A-Za-z0-9_-]`).
pub fn next_nonce() -> String {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let pid = u64::from(std::process::id());
    // Mix via splitmix64 so consecutive calls produce distinct high-entropy hex nonces.
    let mut a = nanos ^ (pid.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    let mut b = seq.wrapping_add(0xBF58_476D_1CE4_E5B9);
    a = (a ^ (a >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    a = (a ^ (a >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    a ^= a >> 31;
    b = (b ^ (b >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    b = (b ^ (b >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    b ^= b >> 31;
    format!("{a:016x}{b:016x}")
}

/// Canonicalizes a Lobby URL into `scheme://host[:port]` (defaulting bare hosts to `https://`).
pub fn normalize_origin(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err("Lobby Server URL is required".to_owned());
    }
    let with_scheme = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_owned()
    } else {
        format!("https://{trimmed}")
    };
    let rest = with_scheme
        .strip_prefix("https://")
        .or_else(|| with_scheme.strip_prefix("http://"))
        .ok_or_else(|| "Lobby Server URL must use http:// or https://".to_owned())?;
    let host_part = rest.split('/').next().unwrap_or("");
    if host_part.is_empty() || host_part.contains(char::is_whitespace) {
        return Err("Lobby Server URL has an invalid host".to_owned());
    }
    let scheme = if with_scheme.starts_with("http://") {
        "http"
    } else {
        "https"
    };
    Ok(format!("{scheme}://{host_part}"))
}

pub fn percent_encode_segment(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for b in raw.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ErrorEnvelope {
    pub error: ErrorBody,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ErrorBody {
    pub code: String,
    pub message: String,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub retry_after_ms: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LobbyInfo {
    pub instance_id: String,
    pub name: String,
    pub protocol_version: u32,
    #[serde(default)]
    pub server_version: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MagicCodeRequest {
    pub email: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MagicCodeRequested {
    pub challenge: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MagicCodeVerify {
    pub challenge: String,
    pub code: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionTokens {
    pub access_token: String,
    pub access_expires_at: i64,
    pub refresh_token: String,
    pub refresh_expires_at: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct User {
    pub id: String,
    pub username: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignedIn {
    pub user: User,
    pub tokens: SessionTokens,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "next", rename_all = "snake_case")]
pub enum VerifyOutcome {
    Session {
        session: SignedIn,
    },
    CreateLobby {
        ticket: String,
    },
    AskToJoin {
        ticket: String,
    },
    #[serde(rename_all = "camelCase")]
    PendingApproval {
        wait_token: String,
    },
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JoinRequest {
    pub ticket: String,
    pub username: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "next", rename_all = "snake_case")]
pub enum JoinOutcome {
    Session {
        session: SignedIn,
    },
    #[serde(rename_all = "camelCase")]
    PendingApproval {
        wait_token: String,
    },
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JoinStatusRequest {
    pub wait_token: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "next", rename_all = "snake_case")]
pub enum JoinStatus {
    PendingApproval,
    Session { session: SignedIn },
    Declined,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RefreshRequest {
    pub refresh_token: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SendMessageRequest {
    pub nonce: String,
    pub content: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachment_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PresenceSetRequest {
    pub presence: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    pub id: String,
    pub username: String,
    pub presence: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthorRef {
    pub id: String,
    pub username: String,
    #[serde(default)]
    pub deactivated: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    pub id: String,
    pub name: String,
    pub mime_type: String,
    pub size: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplyRef {
    pub id: i64,
    #[serde(default)]
    pub author: Option<AuthorRef>,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub deleted: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub id: i64,
    pub author: AuthorRef,
    pub content: String,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
    pub nonce: String,
    pub created_at: i64,
    #[serde(default)]
    pub edited_at: Option<i64>,
    #[serde(default)]
    pub reply_to: Option<ReplyRef>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessagePage {
    pub messages: Vec<Message>,
    pub has_more: bool,
    pub cursor: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ReadySync {
    Reset,
    Delta { through: u64 },
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadyEvent {
    pub conn_id: String,
    pub protocol_version: u32,
    pub heartbeat_ms: u32,
    pub me: String,
    pub lobby: LobbyInfo,
    pub members: Vec<Member>,
    pub cursor: u64,
    pub sync: ReadySync,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemberUpsertEvent {
    pub member: Member,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemberRemovedEvent {
    pub user_id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LobbyUpdateEvent {
    pub lobby: LobbyInfo,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClosedEvent {
    pub reason: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SequencedChatEvent {
    pub cursor: u64,
    pub event: ChatEventKind,
}

#[derive(Debug, Clone)]
pub enum ChatEventKind {
    Created {
        message: Box<Message>,
    },
    Edited {
        message_id: i64,
        content: String,
        edited_at: i64,
    },
    Deleted {
        message_id: i64,
    },
    ReactionSet {
        message_id: i64,
        user_id: String,
        emoji: String,
        active: bool,
    },
    Unknown,
}

impl<'de> Deserialize<'de> for ChatEventKind {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = serde_json::Value::deserialize(deserializer)?;
        let kind = raw
            .get("kind")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        match kind {
            "created" => {
                #[derive(Deserialize)]
                struct F {
                    message: Box<Message>,
                }
                let f: F = serde_json::from_value(raw).map_err(serde::de::Error::custom)?;
                Ok(Self::Created { message: f.message })
            }
            "edited" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct F {
                    message_id: i64,
                    content: String,
                    edited_at: i64,
                }
                let f: F = serde_json::from_value(raw).map_err(serde::de::Error::custom)?;
                Ok(Self::Edited {
                    message_id: f.message_id,
                    content: f.content,
                    edited_at: f.edited_at,
                })
            }
            "deleted" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct F {
                    message_id: i64,
                }
                let f: F = serde_json::from_value(raw).map_err(serde::de::Error::custom)?;
                Ok(Self::Deleted {
                    message_id: f.message_id,
                })
            }
            "reaction_set" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct F {
                    message_id: i64,
                    user_id: String,
                    emoji: String,
                    active: bool,
                }
                let f: F = serde_json::from_value(raw).map_err(serde::de::Error::custom)?;
                Ok(Self::ReactionSet {
                    message_id: f.message_id,
                    user_id: f.user_id,
                    emoji: f.emoji,
                    active: f.active,
                })
            }
            // Forward compatibility: unknown chat event kinds still let us advance cursor.
            _ => Ok(Self::Unknown),
        }
    }
}

#[derive(Debug, Clone)]
pub enum SseEvent {
    Ready(Box<ReadyEvent>),
    Pong,
    Chat(SequencedChatEvent),
    MemberUpsert(MemberUpsertEvent),
    MemberRemoved(MemberRemovedEvent),
    LobbyUpdate(LobbyUpdateEvent),
    Closed(ClosedEvent),
    Unknown,
}

#[derive(Debug, Clone)]
pub struct RawSseFrame {
    pub event: String,
    pub id: Option<String>,
    pub data: String,
}

impl SseEvent {
    pub fn decode(frame: &RawSseFrame) -> Result<Self, serde_json::Error> {
        match frame.event.as_str() {
            "ready" => Ok(Self::Ready(Box::new(serde_json::from_str(&frame.data)?))),
            "pong" => Ok(Self::Pong),
            "chat" => Ok(Self::Chat(serde_json::from_str(&frame.data)?)),
            "member_upsert" => Ok(Self::MemberUpsert(serde_json::from_str(&frame.data)?)),
            "member_removed" => Ok(Self::MemberRemoved(serde_json::from_str(&frame.data)?)),
            "lobby_update" => Ok(Self::LobbyUpdate(serde_json::from_str(&frame.data)?)),
            "closed" => Ok(Self::Closed(serde_json::from_str(&frame.data)?)),
            _ => Ok(Self::Unknown),
        }
    }
}

/// Incremental SSE block reader. Buffers raw bytes per line so multi-byte UTF-8 sequences split
/// across a `WouldBlock`/`TimedOut` boundary decode cleanly once `\n` arrives.
#[derive(Default)]
pub struct SseParser {
    event: String,
    id: Option<String>,
    data_lines: Vec<String>,
    pending_line: Vec<u8>,
}

pub enum ReadStep {
    Frame(RawSseFrame),
    TimedOut,
    Eof,
}

impl SseParser {
    pub fn read_next<R: BufRead>(&mut self, reader: &mut R) -> io::Result<ReadStep> {
        loop {
            match reader.read_until(b'\n', &mut self.pending_line) {
                Ok(0) => {
                    // Discard any incomplete trailing frame at EOF (no terminating blank line).
                    self.pending_line.clear();
                    self.event.clear();
                    self.id = None;
                    self.data_lines.clear();
                    return Ok(ReadStep::Eof);
                }
                Ok(_) => {
                    if !self.pending_line.ends_with(b"\n") {
                        // Partial line without newline at EOF.
                        self.pending_line.clear();
                        self.event.clear();
                        self.id = None;
                        self.data_lines.clear();
                        return Ok(ReadStep::Eof);
                    }
                    let raw = std::mem::take(&mut self.pending_line);
                    let line = String::from_utf8_lossy(&raw);
                    let trimmed = line.trim_end_matches(['\r', '\n']);
                    if trimmed.is_empty() {
                        if let Some(frame) = self.flush_block() {
                            return Ok(ReadStep::Frame(frame));
                        }
                        continue;
                    }
                    if trimmed.starts_with(':') {
                        continue;
                    }
                    let (field, val) = match trimmed.split_once(':') {
                        Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
                        None => (trimmed, ""),
                    };
                    match field {
                        "event" => self.event = val.to_owned(),
                        "id" => self.id = Some(val.to_owned()),
                        "data" => self.data_lines.push(val.to_owned()),
                        _ => {}
                    }
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    return Ok(ReadStep::TimedOut);
                }
                Err(e) => return Err(e),
            }
        }
    }

    fn flush_block(&mut self) -> Option<RawSseFrame> {
        if self.event.is_empty() && self.data_lines.is_empty() {
            self.id = None;
            return None;
        }
        let event = if self.event.is_empty() {
            "message".to_owned()
        } else {
            std::mem::take(&mut self.event)
        };
        let id = self.id.take();
        let data = std::mem::take(&mut self.data_lines).join("\n");
        Some(RawSseFrame { event, id, data })
    }
}

#[derive(Debug)]
pub enum HttpError {
    Status {
        status: u16,
        code: Option<String>,
        detail: Option<String>,
        message: String,
        retry_after_ms: Option<u64>,
    },
    Transport(String),
    Decode(String),
}

impl std::fmt::Display for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Status {
                status,
                code: Some(code),
                message,
                ..
            } => write!(f, "HTTP {status} ({code}): {message}"),
            Self::Status {
                status, message, ..
            } => write!(f, "HTTP {status}: {message}"),
            Self::Transport(msg) | Self::Decode(msg) => f.write_str(msg),
        }
    }
}

pub fn map_ureq_err(err: ureq::Error) -> HttpError {
    match err {
        ureq::Error::Status(status, resp) => {
            let body = resp.into_string().unwrap_or_default();
            if let Ok(env) = serde_json::from_str::<ErrorEnvelope>(&body) {
                HttpError::Status {
                    status,
                    code: Some(env.error.code),
                    detail: env.error.detail,
                    message: env.error.message,
                    retry_after_ms: env.error.retry_after_ms,
                }
            } else {
                HttpError::Status {
                    status,
                    code: None,
                    detail: None,
                    message: if body.is_empty() {
                        format!("HTTP {status}")
                    } else {
                        body
                    },
                    retry_after_ms: None,
                }
            }
        }
        ureq::Error::Transport(t) => HttpError::Transport(t.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn normalize_origin_handles_bare_host_and_schemes() {
        assert_eq!(
            normalize_origin("chat.example.com/").unwrap(),
            "https://chat.example.com"
        );
        assert_eq!(
            normalize_origin("http://127.0.0.1:8080/api/v1").unwrap(),
            "http://127.0.0.1:8080"
        );
        assert!(normalize_origin("   ").is_err());
    }

    #[test]
    fn sse_parser_reads_known_and_ignores_unknown_events_and_chat_kinds() {
        let wire = concat!(
            ": keepalive\n",
            "event: future_event\n",
            "data: {\"foo\":1}\n\n",
            "event: chat\n",
            "id: lby_0123456789abcdef01234567:42\n",
            "data: {\"cursor\":42,\"event\":{\"kind\":\"futureKind\",\"extra\":true}}\n\n",
            "event: pong\n",
            "data: {}\n\n",
        );
        let mut cursor = Cursor::new(wire.as_bytes());
        let mut parser = SseParser::default();

        let ReadStep::Frame(f1) = parser.read_next(&mut cursor).unwrap() else {
            panic!("expected frame 1");
        };
        assert!(matches!(SseEvent::decode(&f1).unwrap(), SseEvent::Unknown));

        let ReadStep::Frame(f2) = parser.read_next(&mut cursor).unwrap() else {
            panic!("expected frame 2");
        };
        assert_eq!(f2.id.as_deref(), Some("lby_0123456789abcdef01234567:42"));
        match SseEvent::decode(&f2).unwrap() {
            SseEvent::Chat(ev) => {
                assert_eq!(ev.cursor, 42);
                assert!(matches!(ev.event, ChatEventKind::Unknown));
            }
            other => panic!("expected Chat(Unknown), got {other:?}"),
        }

        let ReadStep::Frame(f3) = parser.read_next(&mut cursor).unwrap() else {
            panic!("expected frame 3");
        };
        assert!(matches!(SseEvent::decode(&f3).unwrap(), SseEvent::Pong));
        assert!(matches!(
            parser.read_next(&mut cursor).unwrap(),
            ReadStep::Eof
        ));
    }

    #[test]
    fn sse_parser_handles_split_utf8_across_timeouts_and_reaction_set() {
        struct SplitReader<'a> {
            chunks: &'a [&'a [u8]],
            idx: usize,
            timeout_next: bool,
        }
        impl io::Read for SplitReader<'_> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if self.timeout_next {
                    self.timeout_next = false;
                    return Err(io::Error::new(io::ErrorKind::TimedOut, "timeout"));
                }
                if self.idx >= self.chunks.len() {
                    return Ok(0);
                }
                let chunk = self.chunks[self.idx];
                self.idx += 1;
                self.timeout_next = true;
                let n = chunk.len().min(buf.len());
                buf[..n].copy_from_slice(&chunk[..n]);
                Ok(n)
            }
        }

        // Split a 4-byte emoji (😀 = F0 9F 98 80) across two chunks with a timeout between them.
        let frame = "event: chat\nid: inst:7\ndata: {\"cursor\":7,\"event\":{\"kind\":\"reaction_set\",\"messageId\":1,\"userId\":\"u1\",\"emoji\":\"😀\",\"active\":true}}\n\n";
        let raw = frame.as_bytes();
        let split_at = raw.iter().position(|&b| b == 0xF0).unwrap() + 2;
        let chunks = [&raw[..split_at], &raw[split_at..]];
        let mut reader = io::BufReader::new(SplitReader {
            chunks: &chunks,
            idx: 0,
            timeout_next: false,
        });
        let mut parser = SseParser::default();
        let frame = loop {
            match parser.read_next(&mut reader).unwrap() {
                ReadStep::TimedOut => continue,
                ReadStep::Frame(f) => break f,
                ReadStep::Eof => panic!("unexpected EOF"),
            }
        };
        match SseEvent::decode(&frame).unwrap() {
            SseEvent::Chat(seq) => match seq.event {
                ChatEventKind::ReactionSet {
                    emoji,
                    active: true,
                    ..
                } => assert_eq!(emoji, "😀"),
                other => panic!("unexpected chat kind: {other:?}"),
            },
            other => panic!("unexpected sse event: {other:?}"),
        }
    }
}
