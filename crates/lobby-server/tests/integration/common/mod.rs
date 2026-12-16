pub mod admission;

use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    time::Duration,
};

use bytes::Bytes;
use http_body_util::{BodyExt as _, Empty};
use hyper::{Request, body::Incoming};
use hyper_util::rt::TokioIo;
use lobby_server::testing::TestServer;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::TcpStream,
};

pub const WAIT: Duration = Duration::from_secs(15);

pub fn files_under(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if dir == root && e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => panic!("cannot read {}: {e}", dir.display()),
        };
        for e in entries {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
            } else {
                out.push(p);
            }
        }
    }
    out
}

/// Every file under the blob root, once the deletes the server started are done.
pub async fn blob_files(env: &TestServer) -> Vec<PathBuf> {
    env.server.files_settled().await;
    files_under(&env.config.storage.blob_root)
}

pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl HttpResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn json(&self) -> Value {
        serde_json::from_str(&self.body)
            .unwrap_or_else(|e| panic!("body is not JSON ({e}): {:?}", self.body))
    }
}

pub struct RawResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl RawResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|e| panic!("body is not JSON ({e}): {:?}", self.body))
    }
}

pub async fn http_bytes(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> RawResponse {
    let (mut reader, mut writer) = TcpStream::connect(addr).await.unwrap().into_split();
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n");
    // A test may declare its own length (a large one with no body, for an early 413) or frame
    // the body itself (chunked).
    if !headers.iter().any(|(k, _)| {
        k.eq_ignore_ascii_case("content-length") || k.eq_ignore_ascii_case("transfer-encoding")
    }) {
        req.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    let mut wire = req.into_bytes();
    wire.extend_from_slice(body);
    // Read while writing: the server may answer before it has read a whole body (a 413).
    let response = tokio::spawn(async move {
        let mut raw = Vec::new();
        let _ = reader.read_to_end(&mut raw).await;
        raw
    });
    let _ = writer.write_all(&wire).await;
    let raw = tokio::time::timeout(WAIT, response)
        .await
        .unwrap_or_else(|_| panic!("response within {WAIT:?}"))
        .unwrap();
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("http response");
    let head = String::from_utf8(raw[..split].to_vec()).unwrap();
    let body = raw[split + 4..].to_vec();
    let mut lines = head.lines();
    let status = lines
        .next()
        .unwrap()
        .split(' ')
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    let headers = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
        .collect();
    RawResponse {
        status,
        headers,
        body,
    }
}

pub async fn http(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> HttpResponse {
    let raw = http_bytes(addr, method, path, headers, body.as_bytes()).await;
    HttpResponse {
        status: raw.status,
        headers: raw.headers,
        body: String::from_utf8(raw.body).unwrap(),
    }
}

pub async fn get(addr: SocketAddr, path: &str) -> HttpResponse {
    http(addr, "GET", path, &[], "").await
}

pub fn assert_envelope(res: &HttpResponse, status: u16, code: &str) {
    assert_eq!(res.status, status, "{}", res.body);
    assert!(
        res.header("content-type")
            .is_some_and(|v| v.starts_with("application/json")),
        "{:?}",
        res.headers
    );
    let body = res.json();
    assert_eq!(body["error"]["code"], code, "{body}");
    assert!(body["error"]["message"].is_string(), "{body}");
}

/// Live SSE test connection backed by hyper HTTP/1.1. Dropping it closes the TCP stream.
pub struct SseClient {
    pub conn_id: String,
    body: Incoming,
    buf: String,
    _driver: tokio::task::JoinHandle<()>,
}

impl Drop for SseClient {
    fn drop(&mut self) {
        self._driver.abort();
    }
}

#[derive(Debug, Clone)]
pub struct SseMessage {
    pub event: String,
    pub data: Value,
}

impl SseClient {
    async fn read_event(&mut self) -> Option<SseMessage> {
        loop {
            if let Some(split) = self.buf.find("\n\n").or_else(|| self.buf.find("\r\n\r\n")) {
                let sep = if self.buf[split..].starts_with("\r\n\r\n") {
                    4
                } else {
                    2
                };
                let block = self.buf[..split].to_owned();
                self.buf.drain(..split + sep);
                let mut event = String::new();
                let mut data_lines = Vec::new();
                for line in block.lines() {
                    let line = line.trim_end_matches('\r');
                    if line.is_empty() || line.starts_with(':') {
                        continue;
                    }
                    if let Some(rest) = line.strip_prefix("event:") {
                        event = rest.trim().to_owned();
                    } else if let Some(rest) = line.strip_prefix("data:") {
                        data_lines.push(rest.strip_prefix(' ').unwrap_or(rest));
                    }
                }
                if event.is_empty() && data_lines.is_empty() {
                    continue;
                }
                let raw_data = data_lines.join("\n");
                let data: Value = serde_json::from_str(&raw_data)
                    .unwrap_or_else(|e| panic!("SSE {event} data is not JSON ({e}): {raw_data:?}"));
                return Some(SseMessage { event, data });
            }
            match self.body.frame().await {
                Some(Ok(frame)) => {
                    if let Some(bytes) = frame.data_ref() {
                        self.buf.push_str(&String::from_utf8_lossy(bytes));
                    }
                }
                Some(Err(_)) | None => return None,
            }
        }
    }
}

pub async fn connect_sse(addr: SocketAddr, token: &str) -> (SseClient, Value) {
    connect_sse_with(addr, token, "online", None).await
}

pub async fn connect_sse_with(
    addr: SocketAddr,
    token: &str,
    presence: &str,
    last_event_id: Option<&str>,
) -> (SseClient, Value) {
    let stream = TcpStream::connect(addr).await.unwrap();
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .unwrap();
    let driver = tokio::spawn(async move {
        let _ = conn.await;
    });
    let mut builder = Request::builder()
        .method("GET")
        .uri(format!("/api/v1/events?presence={presence}"))
        .header("host", addr.to_string())
        .header("authorization", format!("Bearer {token}"))
        .header("accept", "text/event-stream");
    if let Some(id) = last_event_id {
        builder = builder.header("last-event-id", id);
    }
    let req = builder.body(Empty::<Bytes>::new()).unwrap();
    let resp = tokio::time::timeout(WAIT, sender.send_request(req))
        .await
        .unwrap_or_else(|_| panic!("SSE open within {WAIT:?}"))
        .unwrap();
    assert_eq!(resp.status(), 200, "SSE open failed: {}", resp.status());
    let mut client = SseClient {
        conn_id: String::new(),
        body: resp.into_body(),
        buf: String::new(),
        _driver: driver,
    };
    let first = next_sse(&mut client).await;
    assert_eq!(first.event, "ready", "expected ready, got {first:?}");
    client.conn_id = first.data["connId"].as_str().unwrap().to_owned();
    (client, first.data)
}

pub async fn next_sse(sse: &mut SseClient) -> SseMessage {
    tokio::time::timeout(WAIT, sse.read_event())
        .await
        .unwrap_or_else(|_| panic!("SSE event within {WAIT:?}"))
        .expect("SSE stream open")
}

pub async fn next_of(sse: &mut SseClient, event: &str) -> Value {
    loop {
        let msg = next_sse(sse).await;
        if msg.event == event {
            return msg.data;
        }
    }
}

pub async fn expect_closed(sse: &mut SseClient) -> String {
    loop {
        let msg = next_sse(sse).await;
        if msg.event == "closed" {
            return msg.data["reason"].as_str().unwrap().to_owned();
        }
    }
}

pub async fn expect_quiet(sse: &mut SseClient, wait: Duration) {
    let deadline = tokio::time::Instant::now() + wait;
    match tokio::time::timeout_at(deadline, sse.read_event()).await {
        Err(_) => {}
        Ok(other) => panic!("expected no SSE event, got {other:?}"),
    }
}

pub async fn next_chat_event(sse: &mut SseClient, kind: &str) -> Value {
    loop {
        let msg = next_sse(sse).await;
        if msg.event == "chat" && msg.data["event"]["kind"] == kind {
            return msg.data;
        }
    }
}

pub async fn post_json(addr: SocketAddr, path: &str, body: &Value) -> HttpResponse {
    http(
        addr,
        "POST",
        path,
        &[("Content-Type", "application/json")],
        &body.to_string(),
    )
    .await
}

pub async fn req_auth_json(
    addr: SocketAddr,
    method: &str,
    path: &str,
    token: &str,
    body: &Value,
) -> HttpResponse {
    let bearer = format!("Bearer {token}");
    http(
        addr,
        method,
        path,
        &[
            ("Content-Type", "application/json"),
            ("Authorization", bearer.as_str()),
        ],
        &body.to_string(),
    )
    .await
}

pub async fn req_auth_empty(
    addr: SocketAddr,
    method: &str,
    path: &str,
    token: &str,
) -> HttpResponse {
    let bearer = format!("Bearer {token}");
    http(
        addr,
        method,
        path,
        &[("Authorization", bearer.as_str())],
        "",
    )
    .await
}

pub async fn get_auth(addr: SocketAddr, path: &str, token: &str) -> HttpResponse {
    req_auth_empty(addr, "GET", path, token).await
}

/// The `SignedIn` of a Magic Code sign in, as the wire carries it.
pub async fn sign_in(env: &TestServer, name: &str) -> Value {
    serde_json::to_value(env.sign_in(name).await).unwrap()
}

pub fn access(signed_in: &Value) -> String {
    signed_in["tokens"]["accessToken"]
        .as_str()
        .expect("accessToken")
        .to_owned()
}

pub fn refresh_token(tokens: &Value) -> String {
    tokens["refreshToken"]
        .as_str()
        .expect("refreshToken")
        .to_owned()
}

pub async fn refresh(addr: SocketAddr, refresh: &str) -> HttpResponse {
    post_json(
        addr,
        "/api/v1/auth/refresh",
        &json!({"refreshToken": refresh}),
    )
    .await
}

pub fn nonce() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(1);
    format!(
        "{:016x}{:016x}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    )
}

pub async fn send_message_http(
    addr: SocketAddr,
    token: &str,
    nonce: &str,
    content: &str,
    attachment_ids: &[String],
) -> HttpResponse {
    req_auth_json(
        addr,
        "POST",
        "/api/v1/messages",
        token,
        &json!({"nonce": nonce, "content": content, "attachmentIds": attachment_ids}),
    )
    .await
}

pub async fn send_and_confirm(addr: SocketAddr, token: &str, content: &str) -> Value {
    let res = send_message_http(addr, token, &nonce(), content, &[]).await;
    assert_eq!(res.status, 201, "send refused: {}", res.body);
    res.json()
}
