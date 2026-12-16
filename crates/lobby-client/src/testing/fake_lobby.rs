use std::{
    collections::VecDeque,
    io,
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use lobby_protocol::{
    ErrorCode, LobbyInfo, LobbyInstanceId, Message, PROTOCOL_VERSION, Presence, RestMessageSend,
    RtcAnswer, RtcRestart, ShareStart, ShareWatch, VoiceFlags,
    generated::{Closed, ClosedReason, ShareUpdate},
};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::{TcpListener, TcpStream},
    sync::{mpsc, oneshot},
    task::JoinSet,
};
use tokio_util::task::AbortOnDropHandle;

use super::{
    WAIT, frames,
    http::{
        bearer_of, envelope, read_request, read_request_and_body, request_line, respond,
        respond_with,
    },
    tokens_for_tests,
};
use crate::{ConnCommand, HttpPolicy, LiveEvent, LobbyOrigin};

#[derive(Debug, Clone)]
pub enum LobbyInfoReply {
    Ok,
    Error {
        status: u16,
        code: ErrorCode,
    },
    /// The Lobby's info followed by blanks, one byte over what the client reads of a response:
    /// it parses as it is if the size is not checked.
    Oversized,
}

#[derive(Debug, Clone)]
pub enum RefreshReply {
    Ok,
    Status(u16),
}

#[derive(Debug, Clone)]
pub struct FakeBehavior {
    pub lobby_info: LobbyInfoReply,
    pub protocol_version: u32,
    pub capabilities: Option<Vec<String>>,
    /// If `false`, `GET /events` returns `200 OK` (`text/event-stream`) and stalls before `ready`.
    pub ready: bool,
    pub close_with: Option<ClosedReason>,
    /// If set, `GET /events` answers with this HTTP status (e.g. `400`, `401`, `503`).
    pub events_status: Option<u16>,
    pub refresh: RefreshReply,
    /// `ready.heartbeatMs`; the client's stale deadline is 2.5 of these.
    pub heartbeat_ms: u32,
    /// After `ready`, never answer heartbeats with `pong` or close the SSE stream.
    pub stall_after_ready: bool,
    pub refuse_ws: bool,
    /// Hold `POST /connections/{connId}/voice` until the test answers via `admit_voice` /
    /// `reply_voice_join`.
    pub hold_voice_join: bool,
    /// Hold `POST /api/v1/messages` until the test answers via `reply_message_send`.
    pub hold_message_send: bool,
    pub upload_max_bytes: Option<u64>,
    /// Each media response is held this long before its bytes go, so fetches overlap.
    pub media_delay: Duration,
    /// Who the Member `me` finds in `ready`, besides themselves.
    pub members: Vec<(String, Presence)>,
    pub me: String,
    /// What `GET /api/v1/messages` answers, newest page.
    pub history: Vec<Message>,
    /// When set, each history answer waits for a `notify_one` on it.
    pub history_gate: Option<Arc<tokio::sync::Notify>>,
}

impl Default for FakeBehavior {
    fn default() -> Self {
        Self {
            lobby_info: LobbyInfoReply::Ok,
            protocol_version: PROTOCOL_VERSION,
            capabilities: None,
            ready: true,
            close_with: None,
            events_status: None,
            refresh: RefreshReply::Ok,
            heartbeat_ms: 10_000,
            stall_after_ready: false,
            refuse_ws: false,
            hold_voice_join: false,
            hold_message_send: false,
            upload_max_bytes: None,
            media_delay: Duration::ZERO,
            members: Vec::new(),
            me: "fake".into(),
            history: Vec::new(),
            history_gate: None,
        }
    }
}

pub struct FakeLobby {
    addr: SocketAddr,
    observed: mpsc::UnboundedReceiver<Observed>,
    /// Observations a test has not asked for yet, set aside while `sent` reads commands.
    kept: VecDeque<Observed>,
    shared: Arc<Shared>,
    _accept: AbortOnDropHandle<()>,
}

enum Push {
    Raw(String),
    Close(ClosedReason),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Observed {
    LobbyInfoRequested,
    RefreshRequested,
    MessagesRequested {
        bearer: String,
    },
    Connected,
    StreamClosed,
    Command(ConnCommand),
    WsRefused,
    UploadRequested {
        name: String,
        bytes: usize,
        bearer: String,
    },
    MediaRequested(String),
}

type HeldReply = oneshot::Sender<(u16, Vec<u8>)>;

struct Shared {
    behavior: FakeBehavior,
    tx: mpsc::UnboundedSender<Observed>,
    issued: AtomicU64,
    conns: AtomicU64,
    refusing: AtomicBool,
    live: Mutex<Vec<mpsc::UnboundedSender<Push>>>,
    held_voice_joins: Mutex<VecDeque<HeldReply>>,
    held_message_sends: Mutex<VecDeque<HeldReply>>,
}

impl FakeLobby {
    pub const SERVER_VERSION: &'static str = "0.0.0-fake";
    pub const NAME: &'static str = "Fake Lobby";

    pub async fn start(behavior: FakeBehavior) -> FakeLobby {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind fake lobby");
        let addr = listener.local_addr().expect("fake lobby address");
        let (tx, observed) = mpsc::unbounded_channel();
        let shared = Arc::new(Shared {
            behavior,
            tx,
            issued: AtomicU64::new(0),
            conns: AtomicU64::new(0),
            refusing: AtomicBool::new(false),
            live: Mutex::new(Vec::new()),
            held_voice_joins: Mutex::new(VecDeque::new()),
            held_message_sends: Mutex::new(VecDeque::new()),
        });
        let serving = shared.clone();
        let accept = tokio::spawn(async move {
            let mut conns = JoinSet::new();
            while let Ok((stream, _)) = listener.accept().await {
                conns.spawn(serve(stream, serving.clone()));
            }
        });
        FakeLobby {
            addr,
            observed,
            kept: VecDeque::new(),
            shared,
            _accept: AbortOnDropHandle::new(accept),
        }
    }

    /// Pushes `ev` on the live SSE stream as if the Lobby had sent it.
    pub fn emit(&self, ev: LiveEvent) {
        if let Some((name, data)) = encode_live_sse(&ev) {
            self.emit_raw_sse(&format!("event: {name}\ndata: {data}\n\n"));
        }
    }

    /// Pushes raw SSE frame text (must end in `\n\n`) on every live SSE stream.
    pub fn emit_raw_sse(&self, raw: &str) {
        let mut live = self.shared.live.lock().expect("live streams");
        live.retain(|stream| stream.send(Push::Raw(raw.to_owned())).is_ok());
    }

    /// Closes the live SSE stream with `going_away`.
    pub fn drop_socket(&self) {
        self.drop_socket_with(ClosedReason::GoingAway);
    }

    pub fn drop_socket_with(&self, reason: ClosedReason) {
        for live in self.shared.live.lock().expect("live streams").drain(..) {
            let _ = live.send(Push::Close(reason));
        }
    }

    /// While on, `GET /api/v1/events` is answered with `503 Unavailable`.
    pub fn refuse_ws(&self, on: bool) {
        self.shared.refusing.store(on, Ordering::SeqCst);
    }

    /// Replies to the oldest held `POST /connections/{connId}/voice` with `200 VoiceJoined`.
    pub fn admit_voice(&self, vsid: u64) {
        let body = format!("{{\"voiceSessionId\":{vsid},\"muted\":false,\"deafened\":false}}")
            .into_bytes();
        self.reply_voice_join(200, body);
    }

    pub fn reply_voice_join(&self, status: u16, body: Vec<u8>) {
        let tx = self
            .shared
            .held_voice_joins
            .lock()
            .expect("held voice joins")
            .pop_front()
            .expect("a held POST /voice request");
        let _ = tx.send((status, body));
    }

    pub fn reply_message_send(&self, status: u16, body: Vec<u8>) {
        let tx = self
            .shared
            .held_message_sends
            .lock()
            .expect("held message sends")
            .pop_front()
            .expect("a held POST /messages request");
        let _ = tx.send((status, body));
    }

    /// The REST commands the client sent since the last call, oldest first.
    pub fn sent(&mut self) -> Vec<ConnCommand> {
        let mut cmds = Vec::new();
        let mut rest = VecDeque::new();
        while let Some(seen) = self
            .kept
            .pop_front()
            .or_else(|| self.observed.try_recv().ok())
        {
            match seen {
                Observed::Command(cmd) => cmds.push(cmd),
                other => rest.push_back(other),
            }
        }
        self.kept = rest;
        cmds
    }

    pub fn origin(&self) -> LobbyOrigin {
        LobbyOrigin::parse(&format!("http://{}", self.addr), HttpPolicy::LoopbackOnly)
            .expect("loopback origin")
    }

    pub async fn next_observed(&mut self) -> Observed {
        if let Some(kept) = self.kept.pop_front() {
            return kept;
        }
        tokio::time::timeout(WAIT, self.observed.recv())
            .await
            .expect("an observation within 5 s")
            .expect("fake lobby running")
    }

    pub fn observed_now(&mut self) -> Vec<Observed> {
        let mut out: Vec<Observed> = self.kept.drain(..).collect();
        while let Ok(o) = self.observed.try_recv() {
            out.push(o);
        }
        out
    }

    pub fn media_png() -> Vec<u8> {
        png(4, 3)
    }

    fn preview_png() -> Vec<u8> {
        png(2, 2)
    }

    pub fn lobby_info(protocol_version: u32) -> LobbyInfo {
        Self::lobby_info_with_caps(
            protocol_version,
            vec![
                "emotes_7tv".into(),
                "ink".into(),
                "push".into(),
                "screen_share".into(),
                "voice".into(),
            ],
        )
    }

    pub fn lobby_info_with_caps(protocol_version: u32, capabilities: Vec<String>) -> LobbyInfo {
        LobbyInfo {
            instance_id: "lby_0123456789abcdef01234567"
                .parse::<LobbyInstanceId>()
                .expect("valid id"),
            name: Self::NAME.into(),
            icon: None,
            upload_max_bytes: 10 * 1024 * 1024,
            magic_code_sends: 3,
            join_requests_enabled: true,
            set_up: true,
            owner: None,
            protocol_version,
            server_version: Self::SERVER_VERSION.into(),
            capabilities,
        }
    }
}

fn encode_live_sse(ev: &LiveEvent) -> Option<(&'static str, String)> {
    match ev {
        LiveEvent::Chat(c) => Some(("chat", serde_json::to_string(c).expect("serialize"))),
        LiveEvent::MemberUpsert(m) => Some((
            "member_upsert",
            serde_json::to_string(&serde_json::json!({ "member": m })).expect("serialize"),
        )),
        LiveEvent::MemberRemoved(r) => Some((
            "member_removed",
            serde_json::to_string(r).expect("serialize"),
        )),
        LiveEvent::AccessRequestUpsert(r) => Some((
            "access_request_upsert",
            serde_json::to_string(&serde_json::json!({ "request": r })).expect("serialize"),
        )),
        LiveEvent::AccessRequestRemoved(r) => Some((
            "access_request_removed",
            serde_json::to_string(r).expect("serialize"),
        )),
        LiveEvent::LobbyUpdate(l) => Some((
            "lobby_update",
            serde_json::to_string(&serde_json::json!({ "lobby": l })).expect("serialize"),
        )),
        LiveEvent::EmoteUpsert(e) => Some((
            "emote_upsert",
            serde_json::to_string(&serde_json::json!({ "emote": e })).expect("serialize"),
        )),
        LiveEvent::EmoteRemoved(name) => Some((
            "emote_removed",
            serde_json::to_string(&serde_json::json!({ "name": name })).expect("serialize"),
        )),
        LiveEvent::TypingStart(t) => {
            Some(("typing_start", serde_json::to_string(t).expect("serialize")))
        }
        LiveEvent::VoiceSpeaking(s) => Some((
            "voice_speaking",
            serde_json::to_string(s).expect("serialize"),
        )),
        LiveEvent::RtcOffer(o) => Some(("rtc_offer", serde_json::to_string(o).expect("serialize"))),
        LiveEvent::VoiceEnded(e) => {
            Some(("voice_ended", serde_json::to_string(e).expect("serialize")))
        }
        LiveEvent::WatchDropped(d) => Some((
            "watch_dropped",
            serde_json::to_string(d).expect("serialize"),
        )),
        LiveEvent::ReadyReset { .. } | LiveEvent::ReadyDelta { .. } => None,
    }
}

async fn serve(stream: TcpStream, shared: Arc<Shared>) {
    let Ok(line) = request_line(&stream).await else {
        return;
    };
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or_default();
    let target = parts.next().unwrap_or_default();
    let path = target.split('?').next().unwrap_or(target);

    if method == "GET" && path == "/api/v1/events" {
        if let Some(status) = shared.behavior.events_status {
            let mut stream = stream;
            let _ = read_request(&mut stream).await;
            let code = match status {
                400 => ErrorCode::InvalidRequest,
                401 => ErrorCode::AuthFailed,
                403 => ErrorCode::Forbidden,
                _ => ErrorCode::Unavailable,
            };
            let _ = respond(stream, status, &envelope(code, "scripted events error")).await;
            return;
        }
        if shared.behavior.refuse_ws || shared.refusing.load(Ordering::SeqCst) {
            let mut stream = stream;
            let _ = read_request(&mut stream).await;
            let _ = shared.tx.send(Observed::WsRefused);
            let _ = respond(stream, 503, &envelope(ErrorCode::Unavailable, "down")).await;
            return;
        }
        serve_events(stream, &shared).await;
        return;
    }

    match (method, path) {
        ("GET", "/api/v1/lobby") => {
            let _ = serve_lobby_info(stream, &shared).await;
        }
        ("POST", "/api/v1/auth/refresh") => {
            let _ = serve_refresh(stream, &shared).await;
        }
        ("GET", "/api/v1/messages") => {
            let _ = serve_messages(stream, &shared).await;
        }
        ("POST", "/api/v1/messages") => {
            let _ = serve_send_message(stream, &shared).await;
        }
        ("POST", "/api/v1/uploads") => {
            let _ = serve_upload(stream, &line, &shared).await;
        }
        ("GET", p) if p.starts_with("/media/") => {
            let _ = serve_media(stream, &line, &shared).await;
        }
        ("POST", p) if p.starts_with("/api/v1/connections/") && p.ends_with("/heartbeat") => {
            let _ = serve_heartbeat(stream, &shared).await;
        }
        ("PUT", p) if p.starts_with("/api/v1/connections/") && p.ends_with("/presence") => {
            let _ = serve_presence(stream, &shared).await;
        }
        ("POST", p) if p.starts_with("/api/v1/connections/") && p.ends_with("/typing") => {
            let _ = serve_simple_cmd(stream, &shared, ConnCommand::Typing).await;
        }
        ("POST", p) if p.starts_with("/api/v1/connections/") && p.ends_with("/voice") => {
            let _ = serve_voice_join(stream, &shared).await;
        }
        ("PATCH", p) if p.starts_with("/api/v1/connections/") && p.ends_with("/voice") => {
            let _ = serve_voice_flags(stream, &shared).await;
        }
        ("DELETE", p) if p.starts_with("/api/v1/connections/") && p.ends_with("/voice") => {
            let _ = serve_simple_cmd(stream, &shared, ConnCommand::VoiceLeave).await;
        }
        ("POST", p) if p.starts_with("/api/v1/connections/") && p.ends_with("/voice/answer") => {
            let _ = serve_voice_answer(stream, &shared).await;
        }
        ("POST", p) if p.starts_with("/api/v1/connections/") && p.ends_with("/voice/restart") => {
            let _ = serve_voice_restart(stream, &shared).await;
        }
        ("POST", p) if p.starts_with("/api/v1/connections/") && p.ends_with("/screen-share") => {
            let _ = serve_share_start(stream, &shared).await;
        }
        ("PATCH", p) if p.starts_with("/api/v1/connections/") && p.ends_with("/screen-share") => {
            let _ = serve_share_update(stream, &shared).await;
        }
        ("DELETE", p) if p.starts_with("/api/v1/connections/") && p.ends_with("/screen-share") => {
            let _ = serve_simple_cmd(stream, &shared, ConnCommand::ScreenShareStop).await;
        }
        ("PUT", p) if p.starts_with("/api/v1/connections/") && p.ends_with("/watch") => {
            let _ = serve_watch(stream, &shared).await;
        }
        ("DELETE", p) if p.starts_with("/api/v1/connections/") && p.ends_with("/watch") => {
            let _ = serve_simple_cmd(stream, &shared, ConnCommand::ScreenShareUnwatch).await;
        }
        _ => {
            let mut stream = stream;
            let _ = read_request(&mut stream).await;
            let _ = respond(
                stream,
                404,
                br#"{"error":{"code":"NOT_FOUND","message":"Not found"}}"#,
            )
            .await;
        }
    }
}

async fn serve_events(mut stream: TcpStream, shared: &Shared) {
    if read_request(&mut stream).await.is_err() {
        return;
    }
    let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n";
    if stream.write_all(head.as_bytes()).await.is_err() {
        return;
    }
    let behavior = &shared.behavior;
    let (push_tx, mut push) = mpsc::unbounded_channel();
    shared.live.lock().expect("live streams").push(push_tx);

    if !behavior.ready {
        // Keep the connection open without sending `ready` (AV/proxy buffering test).
        let _ = push.recv().await;
        let _ = shared.tx.send(Observed::StreamClosed);
        return;
    }

    let conn_num = shared.conns.fetch_add(1, Ordering::SeqCst) + 1;
    let others: Vec<(&str, Presence)> = behavior
        .members
        .iter()
        .map(|(name, presence)| (name.as_str(), *presence))
        .collect();
    let mut ready = frames::ready_snapshot(&behavior.me, &others);
    let caps = behavior.capabilities.clone().unwrap_or_else(|| {
        vec![
            "emotes_7tv".into(),
            "ink".into(),
            "push".into(),
            "screen_share".into(),
            "voice".into(),
        ]
    });
    ready.lobby = FakeLobby::lobby_info_with_caps(behavior.protocol_version, caps);
    let cursor = behavior.history.last().map_or(0, |m| m.id.get() as u64);
    let sync_json = if behavior.close_with.is_some() && behavior.history.is_empty() {
        serde_json::json!({ "kind": "delta", "through": cursor })
    } else {
        serde_json::json!({ "kind": "reset" })
    };
    let ready_json = serde_json::json!({
        "connId": format!("conn_{conn_num}"),
        "protocolVersion": behavior.protocol_version,
        "serverVersion": FakeLobby::SERVER_VERSION,
        "heartbeatMs": behavior.heartbeat_ms,
        "me": ready.me,
        "email": ready.email,
        "lobby": ready.lobby,
        "members": ready.members,
        "accessRequests": ready.access_requests,
        "emotes": ready.emotes,
        "cursor": cursor,
        "sync": sync_json
    });
    let frame = format!(
        "event: ready\nid: {}:{cursor}\ndata: {ready_json}\n\n",
        ready.lobby.instance_id
    );
    if stream.write_all(frame.as_bytes()).await.is_err() {
        return;
    }
    let _ = stream.flush().await;
    let _ = shared.tx.send(Observed::Connected);

    if behavior.stall_after_ready {
        std::future::pending::<()>().await;
    }
    if let Some(reason) = behavior.close_with {
        let data = serde_json::to_string(&Closed { reason }).expect("Closed serializes");
        let _ = stream
            .write_all(format!("event: closed\ndata: {data}\n\n").as_bytes())
            .await;
        let _ = stream.shutdown().await;
        let _ = shared.tx.send(Observed::StreamClosed);
        return;
    }

    let mut drain = [0u8; 64];
    loop {
        tokio::select! {
            item = push.recv() => match item {
                Some(Push::Raw(text)) => {
                    if stream.write_all(text.as_bytes()).await.is_err() {
                        break;
                    }
                    let _ = stream.flush().await;
                }
                Some(Push::Close(reason)) => {
                    let data = serde_json::to_string(&Closed { reason }).expect("Closed serializes");
                    let _ = stream
                        .write_all(format!("event: closed\ndata: {data}\n\n").as_bytes())
                        .await;
                    let _ = stream.shutdown().await;
                    break;
                }
                None => break,
            },
            read = stream.read(&mut drain) => match read {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            },
        }
    }
    let _ = shared.tx.send(Observed::StreamClosed);
}

async fn serve_heartbeat(mut stream: TcpStream, shared: &Shared) -> io::Result<()> {
    read_request(&mut stream).await?;
    if !shared.behavior.stall_after_ready {
        let mut live = shared.live.lock().expect("live streams");
        live.retain(|s| {
            s.send(Push::Raw("event: pong\ndata: {}\n\n".into()))
                .is_ok()
        });
    }
    respond_with(stream, 204, "application/json", "", b"").await
}

async fn serve_simple_cmd(
    mut stream: TcpStream,
    shared: &Shared,
    cmd: ConnCommand,
) -> io::Result<()> {
    read_request(&mut stream).await?;
    let _ = shared.tx.send(Observed::Command(cmd));
    respond_with(stream, 204, "application/json", "", b"").await
}

async fn serve_presence(mut stream: TcpStream, shared: &Shared) -> io::Result<()> {
    let (_, body) = read_request_and_body(&mut stream).await?;
    if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&body)
        && let Some(p) = v
            .get("presence")
            .and_then(|p| serde_json::from_value::<Presence>(p.clone()).ok())
    {
        let _ = shared
            .tx
            .send(Observed::Command(ConnCommand::PresenceSet(p)));
    }
    respond_with(stream, 204, "application/json", "", b"").await
}

async fn serve_voice_join(mut stream: TcpStream, shared: &Shared) -> io::Result<()> {
    let (_, body) = read_request_and_body(&mut stream).await?;
    let flags: VoiceFlags = serde_json::from_slice(&body).unwrap_or(VoiceFlags {
        muted: false,
        deafened: false,
    });
    if shared.behavior.hold_voice_join {
        let (tx, rx) = oneshot::channel();
        shared
            .held_voice_joins
            .lock()
            .expect("held voice joins")
            .push_back(tx);
        let _ = shared
            .tx
            .send(Observed::Command(ConnCommand::VoiceJoin(flags)));
        match rx.await {
            Ok((status, reply)) => respond(stream, status, &reply).await,
            Err(_) => Ok(()),
        }
    } else {
        let _ = shared
            .tx
            .send(Observed::Command(ConnCommand::VoiceJoin(flags)));
        let reply = serde_json::json!({
            "voiceSessionId": 3,
            "muted": flags.muted,
            "deafened": flags.deafened,
        });
        let bytes = serde_json::to_vec(&reply).expect("serialize");
        respond(stream, 200, &bytes).await
    }
}

async fn serve_voice_flags(mut stream: TcpStream, shared: &Shared) -> io::Result<()> {
    let (_, body) = read_request_and_body(&mut stream).await?;
    let flags: VoiceFlags = serde_json::from_slice(&body).unwrap_or(VoiceFlags {
        muted: false,
        deafened: false,
    });
    let _ = shared
        .tx
        .send(Observed::Command(ConnCommand::VoiceStateSet(flags)));
    let bytes = serde_json::to_vec(&flags).expect("serialize");
    respond(stream, 200, &bytes).await
}

async fn serve_voice_answer(mut stream: TcpStream, shared: &Shared) -> io::Result<()> {
    let (_, body) = read_request_and_body(&mut stream).await?;
    if let Ok(ans) = serde_json::from_slice::<RtcAnswer>(&body) {
        let _ = shared
            .tx
            .send(Observed::Command(ConnCommand::RtcAnswer(ans)));
    }
    respond_with(stream, 204, "application/json", "", b"").await
}

async fn serve_voice_restart(mut stream: TcpStream, shared: &Shared) -> io::Result<()> {
    let (_, body) = read_request_and_body(&mut stream).await?;
    if let Ok(r) = serde_json::from_slice::<RtcRestart>(&body) {
        let _ = shared
            .tx
            .send(Observed::Command(ConnCommand::RtcRestart(r)));
    }
    respond_with(stream, 204, "application/json", "", b"").await
}

async fn serve_share_start(mut stream: TcpStream, shared: &Shared) -> io::Result<()> {
    let (_, body) = read_request_and_body(&mut stream).await?;
    if let Ok(s) = serde_json::from_slice::<ShareStart>(&body) {
        let _ = shared
            .tx
            .send(Observed::Command(ConnCommand::ScreenShareStart(s)));
    }
    respond_with(stream, 204, "application/json", "", b"").await
}

async fn serve_share_update(mut stream: TcpStream, shared: &Shared) -> io::Result<()> {
    let (_, body) = read_request_and_body(&mut stream).await?;
    if let Ok(u) = serde_json::from_slice::<ShareUpdate>(&body) {
        let _ = shared
            .tx
            .send(Observed::Command(ConnCommand::ScreenShareUpdate(u)));
    }
    respond_with(stream, 204, "application/json", "", b"").await
}

async fn serve_watch(mut stream: TcpStream, shared: &Shared) -> io::Result<()> {
    let (_, body) = read_request_and_body(&mut stream).await?;
    if let Ok(w) = serde_json::from_slice::<ShareWatch>(&body) {
        let _ = shared
            .tx
            .send(Observed::Command(ConnCommand::ScreenShareWatch(w)));
    }
    respond_with(stream, 204, "application/json", "", b"").await
}

async fn serve_send_message(mut stream: TcpStream, shared: &Shared) -> io::Result<()> {
    let (_, body) = read_request_and_body(&mut stream).await?;
    let send: RestMessageSend = serde_json::from_slice(&body).expect("RestMessageSend");
    if shared.behavior.hold_message_send {
        let (tx, rx) = oneshot::channel();
        shared
            .held_message_sends
            .lock()
            .expect("held message sends")
            .push_back(tx);
        let _ = shared
            .tx
            .send(Observed::Command(ConnCommand::MessageSend(send)));
        match rx.await {
            Ok((status, reply)) => respond(stream, status, &reply).await,
            Err(_) => Ok(()),
        }
    } else {
        let content = send.content.clone();
        let nonce = send.nonce.clone();
        let _ = shared
            .tx
            .send(Observed::Command(ConnCommand::MessageSend(send)));
        let id = (shared.issued.fetch_add(1, Ordering::SeqCst) + 1) as i64;
        let LiveEvent::Chat(ev) =
            frames::message(id, &shared.behavior.me, &content, nonce.as_str())
        else {
            unreachable!()
        };
        let lobby_protocol::ChatEvent::Created { message } = ev.event else {
            unreachable!()
        };
        let bytes = serde_json::to_vec(&*message).expect("Message serializes");
        respond(stream, 201, &bytes).await
    }
}

async fn serve_lobby_info(mut stream: TcpStream, shared: &Shared) -> io::Result<()> {
    read_request(&mut stream).await?;
    let _ = shared.tx.send(Observed::LobbyInfoRequested);
    match &shared.behavior.lobby_info {
        LobbyInfoReply::Ok => {
            let caps = shared.behavior.capabilities.clone().unwrap_or_else(|| {
                vec![
                    "emotes_7tv".into(),
                    "ink".into(),
                    "push".into(),
                    "screen_share".into(),
                    "voice".into(),
                ]
            });
            let body = serde_json::to_vec(&FakeLobby::lobby_info_with_caps(
                shared.behavior.protocol_version,
                caps,
            ))
            .expect("LobbyInfo serializes");
            respond(stream, 200, &body).await
        }
        LobbyInfoReply::Error { status, code } => {
            respond(stream, *status, &envelope(*code, "scripted failure")).await
        }
        LobbyInfoReply::Oversized => {
            let mut body =
                serde_json::to_vec(&FakeLobby::lobby_info(shared.behavior.protocol_version))
                    .expect("LobbyInfo serializes");
            body.resize(crate::api::RESPONSE_MAX_BYTES + 1, b' ');
            respond(stream, 200, &body).await
        }
    }
}

async fn serve_refresh(mut stream: TcpStream, shared: &Shared) -> io::Result<()> {
    read_request(&mut stream).await?;
    let _ = shared.tx.send(Observed::RefreshRequested);
    match shared.behavior.refresh {
        RefreshReply::Ok => {
            let n = shared.issued.fetch_add(1, Ordering::SeqCst);
            let body = serde_json::to_vec(&tokens_for_tests(&format!("fresh{n}")))
                .expect("tokens serialize");
            respond(stream, 200, &body).await
        }
        RefreshReply::Status(status) => {
            let code = match status {
                401 => ErrorCode::AuthFailed,
                403 => ErrorCode::Forbidden,
                _ => ErrorCode::InternalError,
            };
            respond(stream, status, &envelope(code, "scripted refresh failure")).await
        }
    }
}

async fn serve_messages(mut stream: TcpStream, shared: &Shared) -> io::Result<()> {
    let head = read_request(&mut stream).await?;
    let bearer = bearer_of(&head);
    let _ = shared.tx.send(Observed::MessagesRequested { bearer });
    if let Some(gate) = &shared.behavior.history_gate {
        gate.notified().await;
    }
    let page = lobby_protocol::MessagePage {
        cursor: shared
            .behavior
            .history
            .last()
            .map_or(0, |m| m.id.get() as u64),
        messages: shared.behavior.history.clone(),
        has_more: false,
    };
    let body = serde_json::to_vec(&page).expect("a page serializes");
    respond(stream, 200, &body).await
}

async fn serve_upload(mut stream: TcpStream, line: &str, shared: &Shared) -> io::Result<()> {
    let (head, body) = read_request_and_body(&mut stream).await?;
    let name = line
        .split_once("?name=")
        .and_then(|(_, rest)| rest.split_whitespace().next())
        .map(|raw| {
            url::form_urlencoded::parse(raw.as_bytes())
                .map(|(k, v)| format!("{k}{v}"))
                .collect::<String>()
        })
        .unwrap_or_default();
    let _ = shared.tx.send(Observed::UploadRequested {
        name: name.clone(),
        bytes: body.len(),
        bearer: bearer_of(&head),
    });
    if shared
        .behavior
        .upload_max_bytes
        .is_some_and(|max| body.len() as u64 > max)
    {
        return respond(
            stream,
            413,
            &envelope(ErrorCode::PayloadTooLarge, "too large"),
        )
        .await;
    }
    let is_png = body.starts_with(b"\x89PNG");
    let attachment = lobby_protocol::Attachment {
        id: lobby_protocol::BlobId::random(),
        name,
        mime_type: if is_png {
            "image/png"
        } else {
            "application/octet-stream"
        }
        .into(),
        size: body.len() as u64,
        preview: is_png.then_some(lobby_protocol::Preview {
            width: 2,
            height: 2,
        }),
    };
    let body = serde_json::to_vec(&attachment).expect("attachment serializes");
    respond(stream, 201, &body).await
}

async fn serve_media(mut stream: TcpStream, line: &str, shared: &Shared) -> io::Result<()> {
    read_request(&mut stream).await?;
    let path = line
        .split_whitespace()
        .nth(1)
        .unwrap_or_default()
        .to_owned();
    let _ = shared.tx.send(Observed::MediaRequested(path.clone()));
    tokio::time::sleep(shared.behavior.media_delay).await;
    let bytes = if path.ends_with("/preview") {
        FakeLobby::preview_png()
    } else {
        FakeLobby::media_png()
    };
    respond_with(stream, 200, "image/png", "", &bytes).await
}

fn png(width: u32, height: u32) -> Vec<u8> {
    let img = image::RgbaImage::from_pixel(width, height, image::Rgba([200, 30, 30, 255]));
    let mut out = io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut out, image::ImageFormat::Png)
        .expect("png encodes");
    out.into_inner()
}
