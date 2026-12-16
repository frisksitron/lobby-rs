//! End-to-end test of `lobby_pidgin::worker::WorkerHandle` against an in-process HTTP/1.1 + SSE
//! Lobby Protocol v1 server (zero external crates).

use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use lobby_pidgin::{
    protocol::now_unix_ms,
    tokens::TokenStore,
    worker::{AccountConfig, UiEvent, WorkerCmd, WorkerHandle},
};

struct MockServer {
    origin: String,
    stop: Arc<AtomicBool>,
    state: Arc<Mutex<ServerState>>,
    join: Option<thread::JoinHandle<()>>,
}

struct ServerState {
    sse_connections: usize,
    last_event_ids_seen: Vec<Option<String>>,
    heartbeats: usize,
    presence_updates: Vec<String>,
    sse_tx: Option<mpsc::Sender<String>>,
}

impl MockServer {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();

        let stop = Arc::new(AtomicBool::new(false));
        let state = Arc::new(Mutex::new(ServerState {
            sse_connections: 0,
            last_event_ids_seen: Vec::new(),
            heartbeats: 0,
            presence_updates: Vec::new(),
            sse_tx: None,
        }));

        let stop_bg = stop.clone();
        let state_bg = state.clone();
        let join = thread::spawn(move || {
            let mut handlers = Vec::new();
            while !stop_bg.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let st = state_bg.clone();
                        let sb = stop_bg.clone();
                        handlers.push(thread::spawn(move || handle_conn(stream, st, sb)));
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
            for h in handlers {
                let _ = h.join();
            }
        });

        Self {
            origin: format!("http://{addr}"),
            stop,
            state,
            join: Some(join),
        }
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Ok(mut st) = self.state.lock() {
            st.sse_tx = None;
        }
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

fn handle_conn(mut stream: TcpStream, state: Arc<Mutex<ServerState>>, stop: Arc<AtomicBool>) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut reader = BufReader::new(stream.try_clone().unwrap());

    let mut request_line = String::new();
    if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
        return;
    }
    let parts: Vec<&str> = request_line.split_whitespace().collect();
    if parts.len() < 2 {
        return;
    }
    let method = parts[0];
    let target = parts[1];

    let mut headers = HashMap::new();
    let mut content_length = 0usize;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            break;
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().to_owned();
            if key == "content-length" {
                content_length = val.parse().unwrap_or(0);
            }
            headers.insert(key, val);
        }
    }

    let mut body_bytes = vec![0u8; content_length];
    if content_length > 0 {
        let _ = reader.read_exact(&mut body_bytes);
    }

    let path = target.split('?').next().unwrap_or(target);
    let exp = now_unix_ms() + 3_600_000;

    match (method, path) {
        ("GET", "/api/v1/lobby") => {
            write_json(
                &mut stream,
                200,
                r#"{"protocolVersion":1,"instanceId":"inst-1","name":"Test Lobby","memberCount":1,"capabilities":["core"]}"#,
            );
        }
        ("POST", "/api/v1/auth/magic-code") => {
            write_json(
                &mut stream,
                200,
                r#"{"challenge":"ch-1","label":"ABC","expiresAt":9999999999999}"#,
            );
        }
        ("POST", "/api/v1/auth/magic-code/verify") => {
            write_json(
                &mut stream,
                200,
                r#"{"next":"create_lobby","ticket":"tk-1"}"#,
            );
        }
        ("POST", "/api/v1/auth/join") => {
            let refresh_exp = exp + 86_400_000;
            let payload = format!(
                r#"{{"next":"session","session":{{"user":{{"id":"u1","username":"alice"}},"tokens":{{"accessToken":"acc-1","accessExpiresAt":{exp},"refreshToken":"ref-1","refreshExpiresAt":{refresh_exp}}}}}}}"#
            );
            write_json(&mut stream, 200, &payload);
        }
        ("GET", "/api/v1/messages") => {
            let now = now_unix_ms();
            let payload = format!(
                r#"{{"messages":[{{"id":1,"author":{{"id":"u1","username":"alice"}},"content":"earlier history","attachments":[],"nonce":"n1","createdAt":{now},"editedAt":null,"replyTo":null}}],"hasMore":false,"cursor":1}}"#
            );
            write_json(&mut stream, 200, &payload);
        }
        ("POST", "/api/v1/messages") => {
            let req: serde_json::Value = serde_json::from_slice(&body_bytes).unwrap();
            let content = req["content"].as_str().unwrap_or("").to_owned();
            let nonce = req["nonce"].as_str().unwrap_or("n2").to_owned();
            let now = now_unix_ms();
            let msg_json = serde_json::json!({
                "id": 2,
                "author": { "id": "u1", "username": "alice" },
                "content": content,
                "attachments": [],
                "nonce": nonce,
                "createdAt": now,
                "editedAt": null,
                "replyTo": null
            });
            write_json(&mut stream, 201, &msg_json.to_string());

            let chat_ev = serde_json::json!({
                "cursor": 2,
                "event": { "kind": "created", "message": msg_json }
            });
            let frame = format!("id: inst-1:2\nevent: chat\ndata: {chat_ev}\n\n");
            if let Ok(st) = state.lock()
                && let Some(tx) = &st.sse_tx
            {
                let _ = tx.send(frame);
            }
        }
        ("PUT", "/api/v1/connections/c1/presence") => {
            let req: serde_json::Value = serde_json::from_slice(&body_bytes).unwrap();
            let p = req["presence"].as_str().unwrap_or("").to_owned();
            state.lock().unwrap().presence_updates.push(p);
            write_empty(&mut stream, 204);
        }
        ("POST", "/api/v1/connections/c1/heartbeat") => {
            let mut st = state.lock().unwrap();
            st.heartbeats += 1;
            if let Some(tx) = &st.sse_tx {
                let _ = tx.send("event: pong\ndata: {}\n\n".to_owned());
            }
            drop(st);
            write_empty(&mut stream, 204);
        }
        ("GET", "/api/v1/events") => {
            let last_id = headers.get("last-event-id").cloned();
            let (tx, rx) = mpsc::channel::<String>();
            let conn_num = {
                let mut st = state.lock().unwrap();
                st.sse_connections += 1;
                st.last_event_ids_seen.push(last_id.clone());
                st.sse_tx = Some(tx);
                st.sse_connections
            };

            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n"
            );

            let sync_json = if conn_num == 1 {
                r#"{"kind":"reset"}"#.to_owned()
            } else {
                r#"{"kind":"delta","through":3}"#.to_owned()
            };
            let ready = format!(
                r#"{{"protocolVersion":1,"connId":"c1","cursor":1,"me":"u1","lobby":{{"protocolVersion":1,"instanceId":"inst-1","name":"Test Lobby","owner":"u1","capabilities":["core"]}},"members":[{{"id":"u1","username":"alice","presence":"online"}}],"sync":{sync_json},"heartbeatMs":600}}"#
            );
            let _ = write!(stream, "event: ready\ndata: {ready}\n\n");
            let _ = stream.flush();

            if conn_num == 2 {
                let now = now_unix_ms();
                let replayed = serde_json::json!({
                    "cursor": 3,
                    "event": {
                        "kind": "created",
                        "message": {
                            "id": 3,
                            "author": { "id": "u2", "username": "bob" },
                            "content": "missed while offline",
                            "attachments": [],
                            "nonce": "n3",
                            "createdAt": now,
                            "editedAt": null,
                            "replyTo": null
                        }
                    }
                });
                let _ = write!(stream, "id: inst-1:3\nevent: chat\ndata: {replayed}\n\n");
                let _ = stream.flush();
            }

            while !stop.load(Ordering::SeqCst) {
                match rx.recv_timeout(Duration::from_millis(50)) {
                    Ok(frame) => {
                        if frame == "__DROP__" {
                            break;
                        }
                        if stream.write_all(frame.as_bytes()).is_err() {
                            break;
                        }
                        let _ = stream.flush();
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        }
        _ => {
            write_json(
                &mut stream,
                404,
                r#"{"code":"NOT_FOUND","message":"unknown route"}"#,
            );
        }
    }
}

fn write_json(stream: &mut TcpStream, status: u16, body: &str) {
    let reason = match status {
        200 => "OK",
        201 => "Created",
        404 => "Not Found",
        _ => "Error",
    };
    let _ = write!(
        stream,
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.flush();
}

fn write_empty(stream: &mut TcpStream, status: u16) {
    let _ = write!(
        stream,
        "HTTP/1.1 {status} No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    let _ = stream.flush();
}

fn recv_matching<F>(rx: &mpsc::Receiver<UiEvent>, timeout: Duration, mut pred: F) -> UiEvent
where
    F: FnMut(&UiEvent) -> bool,
{
    let deadline = Instant::now() + timeout;
    let mut seen = Vec::new();
    while Instant::now() < deadline {
        let rem = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(rem.min(Duration::from_millis(100))) {
            Ok(ev) => {
                if pred(&ev) {
                    return ev;
                }
                seen.push(ev);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                panic!("UI sink channel closed early; seen={seen:?}");
            }
        }
    }
    panic!("Timed out waiting for UI event; seen={seen:?}");
}

#[test]
fn full_magic_code_chat_heartbeat_and_delta_resume_flow() {
    static NEXT: AtomicUsize = AtomicUsize::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let token_path =
        std::env::temp_dir().join(format!("lobby-pidgin-e2e-{}-{id}.json", std::process::id()));
    let _ = std::fs::remove_file(&token_path);

    let server = MockServer::start();
    let (ev_tx, ev_rx) = mpsc::channel();
    let mut worker = WorkerHandle::spawn(
        AccountConfig {
            origin: server.origin.clone(),
            email: "alice@example.com".into(),
            initial_presence: "online".into(),
            token_store: TokenStore::new(token_path.clone()),
        },
        Arc::new(move |ev| {
            let _ = ev_tx.send(ev);
        }),
    );

    // 1. Magic Code prompt + submit.
    let prompt = recv_matching(&ev_rx, Duration::from_secs(5), |e| {
        matches!(e, UiEvent::PromptMagicCode { .. })
    });
    assert!(matches!(prompt, UiEvent::PromptMagicCode { label, .. } if label == "ABC"));
    worker.send(WorkerCmd::SubmitMagicCode(Some("1234-5678".into())));

    // 2. Create Lobby username prompt + submit.
    let u_prompt = recv_matching(&ev_rx, Duration::from_secs(5), |e| {
        matches!(e, UiEvent::PromptUsername { .. })
    });
    assert!(matches!(
        u_prompt,
        UiEvent::PromptUsername {
            is_create: true,
            ..
        }
    ));
    worker.send(WorkerCmd::SubmitUsername(Some("alice".into())));

    // 3. Connected + history backfill from Reset.
    let connected = recv_matching(&ev_rx, Duration::from_secs(5), |e| {
        matches!(e, UiEvent::Connected { .. })
    });
    assert!(matches!(
        connected,
        UiEvent::Connected { lobby_name, me_username, .. }
            if lobby_name == "Test Lobby" && me_username == "alice"
    ));

    let hist = recv_matching(&ev_rx, Duration::from_secs(5), |e| {
        matches!(e, UiEvent::ChatMessage { delayed: true, .. })
    });
    assert!(matches!(
        hist,
        UiEvent::ChatMessage { html, .. } if html.contains("earlier history")
    ));

    // Tokens were persisted atomically to disk.
    let saved = TokenStore::new(token_path.clone())
        .load(&TokenStore::key(&server.origin, "alice@example.com"))
        .unwrap();
    assert!(saved.is_some());

    // 4. Send message and receive Markdown-rendered echo.
    worker.send(WorkerCmd::SendMessage("hello **world**".into()));
    let echoed = recv_matching(&ev_rx, Duration::from_secs(5), |e| {
        matches!(e, UiEvent::ChatMessage { delayed: false, .. })
    });
    assert!(matches!(
        echoed,
        UiEvent::ChatMessage { who, html, is_self: true, .. }
            if who == "alice" && html == "hello <b>world</b>"
    ));

    // 5. Presence update + heartbeat round-trip.
    worker.send(WorkerCmd::SetPresence("idle".into()));
    let hb_deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < hb_deadline {
        let st = server.state.lock().unwrap();
        if st.heartbeats >= 1 && st.presence_updates.iter().any(|p| p == "idle") {
            break;
        }
        drop(st);
        thread::sleep(Duration::from_millis(50));
    }
    {
        let st = server.state.lock().unwrap();
        assert!(st.heartbeats >= 1, "expected at least one heartbeat");
        assert!(
            st.presence_updates.iter().any(|p| p == "idle"),
            "expected idle presence update"
        );
    }

    // 6. Drop first SSE stream → reconnect must send Last-Event-ID: inst-1:2 and receive Delta msg.
    if let Some(tx) = server.state.lock().unwrap().sse_tx.clone() {
        let _ = tx.send("__DROP__".into());
    }
    let delta_msg = recv_matching(
        &ev_rx,
        Duration::from_secs(5),
        |e| matches!(e, UiEvent::ChatMessage { who, .. } if who == "bob"),
    );
    assert!(matches!(
        delta_msg,
        UiEvent::ChatMessage { html, delayed: true, .. } if html.contains("missed while offline")
    ));
    {
        let st = server.state.lock().unwrap();
        assert_eq!(st.last_event_ids_seen.len(), 2);
        assert_eq!(st.last_event_ids_seen[0], None);
        assert_eq!(st.last_event_ids_seen[1].as_deref(), Some("inst-1:2"));
    }

    // 7. Clean shutdown joins background thread without hanging.
    worker.shutdown();
    let _ = std::fs::remove_file(&token_path);
}

/// Live end-to-end interoperability test against a real `lobby-server` binary.
/// Run with: `PIDGIN_LOBBY_SERVER_BIN=target/debug/lobby-server.exe cargo test --manifest-path clients/pidgin/Cargo.toml --test e2e_worker -- --ignored --nocapture`
#[test]
#[ignore = "requires PIDGIN_LOBBY_SERVER_BIN pointing at a compiled lobby-server binary"]
fn real_lobby_server_interop() {
    use std::process::{Command, Stdio};

    let bin = std::env::var("PIDGIN_LOBBY_SERVER_BIN")
        .expect("set PIDGIN_LOBBY_SERVER_BIN to path of lobby-server executable");

    let http_port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let sfu_port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let tmp_dir = std::env::temp_dir().join(format!("lobby-pidgin-real-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    let cfg_path = tmp_dir.join("lobby.toml");
    let db_path = tmp_dir.join("lobby.redb");
    let blob_root = tmp_dir.join("blobs");
    let cfg_toml = format!(
        r#"
[lobby]
name = "Pidgin Interop"

[auth]
bootstrap_email = "alice@example.com"

[database]
path = {db_path:?}

[storage]
blob_root = {blob_root:?}

[http]
bind = "127.0.0.1:{http_port}"

[sfu]
udp_bind = "127.0.0.1:{sfu_port}"
tcp_bind = "127.0.0.1:{sfu_port}"
advertise_ips = ["127.0.0.1"]

[smtp]
log_codes = true
"#
    );
    std::fs::write(&cfg_path, cfg_toml).unwrap();

    let mut child = Command::new(&bin)
        .arg("--config")
        .arg(&cfg_path)
        .env("LOBBY_LOG_FORMAT", "json")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn lobby-server");

    let (code_tx, code_rx) = mpsc::channel::<String>();
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let spawn_log_reader = |stream: Box<dyn Read + Send>, tx: mpsc::Sender<String>| {
        thread::spawn(move || {
            let reader = BufReader::new(stream);
            for line in reader.lines().map_while(Result::ok) {
                eprintln!("[lobby-server] {line}");
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&line)
                    && let Some(code) = v["fields"]["code"].as_str()
                {
                    let _ = tx.send(code.to_owned());
                }
            }
        });
    };
    spawn_log_reader(Box::new(stdout), code_tx.clone());
    spawn_log_reader(Box::new(stderr), code_tx);

    let origin = format!("http://127.0.0.1:{http_port}");
    // Wait for real lobby-server to answer GET /api/v1/lobby.
    let wait_deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if TcpStream::connect(format!("127.0.0.1:{http_port}")).is_ok() {
            break;
        }
        assert!(
            Instant::now() < wait_deadline,
            "lobby-server did not start in time"
        );
        thread::sleep(Duration::from_millis(50));
    }

    let token_path = tmp_dir.join("lobby-tokens.json");
    let (ev_tx, ev_rx) = mpsc::channel();
    let mut worker = WorkerHandle::spawn(
        AccountConfig {
            origin: origin.clone(),
            email: "alice@example.com".into(),
            initial_presence: "online".into(),
            token_store: TokenStore::new(token_path.clone()),
        },
        Arc::new(move |ev| {
            let _ = ev_tx.send(ev);
        }),
    );

    let _ = recv_matching(&ev_rx, Duration::from_secs(10), |e| {
        matches!(e, UiEvent::PromptMagicCode { .. })
    });
    let real_code = code_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("expected lobby-server to log 8-digit Magic Code");
    worker.send(WorkerCmd::SubmitMagicCode(Some(real_code)));

    let _ = recv_matching(&ev_rx, Duration::from_secs(10), |e| {
        matches!(
            e,
            UiEvent::PromptUsername {
                is_create: true,
                ..
            }
        )
    });
    worker.send(WorkerCmd::SubmitUsername(Some("alice".into())));

    let connected = recv_matching(&ev_rx, Duration::from_secs(10), |e| {
        matches!(e, UiEvent::Connected { .. })
    });
    assert!(matches!(
        connected,
        UiEvent::Connected { lobby_name, me_username, .. }
            if lobby_name == "Pidgin Interop" && me_username == "alice"
    ));

    worker.send(WorkerCmd::SendMessage("hello from **Pidgin**".into()));
    let echoed = recv_matching(&ev_rx, Duration::from_secs(10), |e| {
        matches!(e, UiEvent::ChatMessage { delayed: false, .. })
    });
    assert!(matches!(
        echoed,
        UiEvent::ChatMessage { who, html, is_self: true, .. }
            if who == "alice" && html == "hello from <b>Pidgin</b>"
    ));

    worker.send(WorkerCmd::SetPresence("idle".into()));
    let _ = recv_matching(
        &ev_rx,
        Duration::from_secs(10),
        |e| matches!(e, UiEvent::MemberUpsert(m) if m.username == "alice" && m.presence == "idle"),
    );

    worker.shutdown();

    // Reconnect using persisted tokens alone (no Magic Code prompt) and verify history backfill.
    let (ev_tx2, ev_rx2) = mpsc::channel();
    let mut worker2 = WorkerHandle::spawn(
        AccountConfig {
            origin,
            email: "alice@example.com".into(),
            initial_presence: "online".into(),
            token_store: TokenStore::new(token_path),
        },
        Arc::new(move |ev| {
            let _ = ev_tx2.send(ev);
        }),
    );

    let _ = recv_matching(&ev_rx2, Duration::from_secs(10), |e| {
        matches!(e, UiEvent::Connected { .. })
    });
    let hist = recv_matching(&ev_rx2, Duration::from_secs(10), |e| {
        matches!(e, UiEvent::ChatMessage { delayed: true, .. })
    });
    assert!(matches!(
        hist,
        UiEvent::ChatMessage { html, .. } if html == "hello from <b>Pidgin</b>"
    ));

    worker2.shutdown();
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&tmp_dir);
}
