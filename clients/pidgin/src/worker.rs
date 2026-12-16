//! Background Lobby Protocol v1 connection worker.
//!
//! Runs on its own OS thread per account connection so libpurple's GLib main loop never blocks.
//! Every UI update is emitted through a caller-provided callback (`UiSink`), which the libpurple
//! layer marshals onto the GLib main loop via `g_idle_add`.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    io::BufReader,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use crate::{
    format::{escape_html, markdown_to_html, render_message_html},
    protocol::{
        ChatEventKind, HttpError, JoinOutcome, JoinRequest, JoinStatus, JoinStatusRequest,
        LobbyInfo, MagicCodeRequest, MagicCodeRequested, MagicCodeVerify, Member, MessagePage,
        PROTOCOL_VERSION, PresenceSetRequest, ReadStep, ReadySync, RefreshRequest, SYNC_DELTA_MAX,
        SendMessageRequest, SessionTokens, SseEvent, SseParser, VerifyOutcome, map_ureq_err,
        next_nonce, normalize_origin, now_unix_ms, percent_encode_segment,
    },
    tokens::TokenStore,
};

const REFRESH_LEAD_MS: i64 = 90_000;
const SSE_POLL_TIMEOUT: Duration = Duration::from_millis(500);
const JOIN_POLL_INTERVAL: Duration = Duration::from_secs(5);
const MAX_RETRY_AFTER_MS: u64 = 60_000;
const MAX_PENDING_SENDS: usize = 32;
const MAX_SEEN_MSG_IDS: usize = 2_000;

#[derive(Debug, Clone)]
pub enum WorkerCmd {
    SubmitMagicCode(Option<String>),
    SubmitUsername(Option<String>),
    SendMessage(String),
    SetPresence(String),
    RejoinChat,
}

#[derive(Debug, Clone)]
pub enum DisconnectKind {
    AuthFailed,
    NameInUse,
    NetworkError,
    InvalidSettings,
}

#[derive(Debug, Clone)]
pub enum UiEvent {
    StatusText(String),
    PromptMagicCode {
        label: String,
        error: Option<String>,
    },
    PromptUsername {
        is_create: bool,
        error: Option<String>,
    },
    Connected {
        lobby_name: String,
        me_id: String,
        me_username: String,
        members: Vec<Member>,
    },
    ChatMessage {
        who: String,
        html: String,
        timestamp_secs: i64,
        is_self: bool,
        delayed: bool,
    },
    SystemNotice {
        html: String,
    },
    MemberUpsert(Member),
    MemberRemoved {
        user_id: String,
    },
    LobbyRenamed(String),
    Disconnect {
        kind: DisconnectKind,
        message: String,
    },
}

pub type UiSink = Arc<dyn Fn(UiEvent) + Send + Sync>;

pub struct AccountConfig {
    pub origin: String,
    pub email: String,
    pub initial_presence: String,
    pub token_store: TokenStore,
}

pub struct WorkerHandle {
    stop: Arc<AtomicBool>,
    cmd_tx: mpsc::Sender<WorkerCmd>,
    join: Option<JoinHandle<()>>,
}

impl WorkerHandle {
    pub fn spawn(cfg: AccountConfig, sink: UiSink) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let stop_bg = stop.clone();
        let join = thread::Builder::new()
            .name("lobby-pidgin-worker".to_owned())
            .spawn(move || run_worker(cfg, stop_bg, cmd_rx, sink))
            .expect("spawn lobby worker thread");
        Self {
            stop,
            cmd_tx,
            join: Some(join),
        }
    }

    pub fn send(&self, cmd: WorkerCmd) {
        let _ = self.cmd_tx.send(cmd);
    }

    pub fn shutdown(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.cmd_tx.send(WorkerCmd::SubmitMagicCode(None));
        let _ = self.cmd_tx.send(WorkerCmd::SubmitUsername(None));
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
    }

    /// Signals stop and waits up to `timeout` so Pidgin's GTK main loop never freezes on a hung
    /// socket; if the worker is still blocked in a syscall, it detaches and exits on timeout.
    pub fn shutdown_bounded(&mut self, timeout: Duration) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.cmd_tx.send(WorkerCmd::SubmitMagicCode(None));
        let _ = self.cmd_tx.send(WorkerCmd::SubmitUsername(None));
        if let Some(handle) = self.join.take() {
            let deadline = Instant::now() + timeout;
            while !handle.is_finished() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(15));
            }
            if handle.is_finished() {
                let _ = handle.join();
            }
        }
    }
}

impl Drop for WorkerHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Shared session state so token refresh is single-flight and atomic persist-before-use holds
/// across both SSE and command requests.
struct SessionAuth {
    origin: String,
    token_key: String,
    store: TokenStore,
    agent: ureq::Agent,
    tokens: Mutex<Option<SessionTokens>>,
}

impl SessionAuth {
    fn new(origin: String, email: &str, store: TokenStore) -> Self {
        let token_key = TokenStore::key(&origin, email);
        let cached = store.load(&token_key).ok().flatten();
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(8))
            .timeout_read(Duration::from_secs(12))
            .timeout_write(Duration::from_secs(8))
            .build();
        Self {
            origin,
            token_key,
            store,
            agent,
            tokens: Mutex::new(cached),
        }
    }

    fn set_tokens(&self, tokens: SessionTokens) -> Result<(), String> {
        let mut guard = self.tokens.lock().unwrap_or_else(|e| e.into_inner());
        self.store
            .save(&self.token_key, &tokens)
            .map_err(|e| format!("Could not persist Lobby tokens: {e}"))?;
        *guard = Some(tokens);
        Ok(())
    }

    fn clear_tokens(&self) {
        let mut guard = self.tokens.lock().unwrap_or_else(|e| e.into_inner());
        *guard = None;
        let _ = self.store.clear(&self.token_key);
    }

    fn has_tokens(&self) -> bool {
        self.tokens
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    /// Returns a usable access token, refreshing proactively within `REFRESH_LEAD_MS` of expiry.
    fn access_token(&self) -> Result<String, HttpError> {
        let mut guard = self.tokens.lock().unwrap_or_else(|e| e.into_inner());
        let Some(current) = guard.as_ref() else {
            return Err(HttpError::Status {
                status: 401,
                code: Some("AUTH_FAILED".into()),
                detail: None,
                message: "Not signed in".into(),
                retry_after_ms: None,
            });
        };
        if current.access_expires_at > now_unix_ms() + REFRESH_LEAD_MS {
            return Ok(current.access_token.clone());
        }
        let fresh = self.refresh_locked(&mut guard)?;
        Ok(fresh.access_token)
    }

    /// Refreshes after a 401 unless another caller already rotated past `stale`.
    fn force_refresh(&self, stale: &str) -> Result<String, HttpError> {
        let mut guard = self.tokens.lock().unwrap_or_else(|e| e.into_inner());
        match guard.as_ref() {
            None => Err(HttpError::Status {
                status: 401,
                code: Some("AUTH_FAILED".into()),
                detail: None,
                message: "Session expired".into(),
                retry_after_ms: None,
            }),
            Some(cur) if cur.access_token != stale => Ok(cur.access_token.clone()),
            Some(_) => Ok(self.refresh_locked(&mut guard)?.access_token),
        }
    }

    /// Forces a token refresh regardless of local clock (used on `event: closed { auth_expired }`).
    fn force_refresh_now(&self) -> Result<String, HttpError> {
        let mut guard = self.tokens.lock().unwrap_or_else(|e| e.into_inner());
        Ok(self.refresh_locked(&mut guard)?.access_token)
    }

    fn refresh_locked(&self, slot: &mut Option<SessionTokens>) -> Result<SessionTokens, HttpError> {
        let refresh_token = slot
            .as_ref()
            .map(|t| t.refresh_token.clone())
            .ok_or_else(|| HttpError::Status {
                status: 401,
                code: Some("AUTH_FAILED".into()),
                detail: None,
                message: "No refresh token".into(),
                retry_after_ms: None,
            })?;
        let url = format!("{}/api/v1/auth/refresh", self.origin);
        let resp = self
            .agent
            .post(&url)
            .send_json(RefreshRequest { refresh_token });
        match resp {
            Ok(r) => {
                let fresh: SessionTokens = r
                    .into_json()
                    .map_err(|e| HttpError::Decode(format!("Invalid refresh response: {e}")))?;
                // Persist before use: write atomically to disk before updating memory.
                self.store
                    .save(&self.token_key, &fresh)
                    .map_err(|e| HttpError::Transport(format!("Token save failed: {e}")))?;
                *slot = Some(fresh.clone());
                Ok(fresh)
            }
            Err(err) => {
                let mapped = map_ureq_err(err);
                if matches!(
                    mapped,
                    HttpError::Status {
                        status: 401 | 403,
                        ..
                    }
                ) {
                    *slot = None;
                    let _ = self.store.clear(&self.token_key);
                }
                Err(mapped)
            }
        }
    }

    fn authed_request<T, F>(&self, make: F) -> Result<T, HttpError>
    where
        F: Fn(&ureq::Agent, &str) -> Result<T, HttpError>,
    {
        let token = self.access_token()?;
        match make(&self.agent, &token) {
            Err(HttpError::Status { status: 401, .. }) => {
                let fresh = self.force_refresh(&token)?;
                make(&self.agent, &fresh)
            }
            other => other,
        }
    }
}

fn run_worker(
    cfg: AccountConfig,
    stop: Arc<AtomicBool>,
    cmd_rx: mpsc::Receiver<WorkerCmd>,
    sink: UiSink,
) {
    let origin = match normalize_origin(&cfg.origin) {
        Ok(o) => o,
        Err(msg) => {
            sink(UiEvent::Disconnect {
                kind: DisconnectKind::InvalidSettings,
                message: msg,
            });
            return;
        }
    };
    let email = cfg.email.trim().to_owned();
    if !email.contains('@') {
        sink(UiEvent::Disconnect {
            kind: DisconnectKind::InvalidSettings,
            message: "Username must be your Lobby email address (e.g. alice@example.com)".into(),
        });
        return;
    }

    let auth = Arc::new(SessionAuth::new(origin.clone(), &email, cfg.token_store));

    // 1. Discover Lobby and verify protocolVersion == 1.
    sink(UiEvent::StatusText(format!("Connecting to {origin}…")));
    let info: LobbyInfo = match fetch_lobby_info(&auth.agent, &origin) {
        Ok(info) => info,
        Err(err) => {
            sink(UiEvent::Disconnect {
                kind: DisconnectKind::NetworkError,
                message: format!("Could not reach Lobby at {origin}: {err}"),
            });
            return;
        }
    };
    if info.protocol_version != PROTOCOL_VERSION {
        sink(UiEvent::Disconnect {
            kind: DisconnectKind::InvalidSettings,
            message: format!(
                "Unsupported Lobby protocol version {} (this plugin supports v{PROTOCOL_VERSION})",
                info.protocol_version
            ),
        });
        return;
    }

    // 2. Ensure we have valid session tokens (Magic Code sign-in if needed).
    if !auth.has_tokens()
        && let Err(disconn) = magic_code_sign_in(&auth, &email, &stop, &cmd_rx, &sink)
    {
        if !stop.load(Ordering::SeqCst) {
            sink(disconn);
        }
        return;
    }

    // 3. Connect and maintain the SSE stream with automatic reconnect + Last-Event-ID resume.
    let mut last_event_id: Option<String> = None;
    let mut last_instance_id = info.instance_id;
    let mut presence = cfg.initial_presence;
    let mut backoff_secs = 1u64;
    let mut known_members: HashMap<String, Member> = HashMap::new();
    let mut seen_msg_ids: HashSet<i64> = HashSet::new();
    let mut pending_sends: VecDeque<String> = VecDeque::new();
    let mut me_id = String::new();
    let mut lobby_name = info.name;

    while !stop.load(Ordering::SeqCst) {
        let sse_outcome = run_sse_session(
            &auth,
            &stop,
            &cmd_rx,
            &sink,
            &mut presence,
            &mut last_event_id,
            &mut last_instance_id,
            &mut known_members,
            &mut seen_msg_ids,
            &mut pending_sends,
            &mut me_id,
            &mut lobby_name,
            &mut backoff_secs,
        );

        match sse_outcome {
            SseOutcome::Stopped => return,
            SseOutcome::ReauthNeeded => {
                auth.clear_tokens();
                last_event_id = None;
                if let Err(disconn) = magic_code_sign_in(&auth, &email, &stop, &cmd_rx, &sink) {
                    if !stop.load(Ordering::SeqCst) {
                        sink(disconn);
                    }
                    return;
                }
                backoff_secs = 1;
            }
            SseOutcome::Fatal(kind, message) => {
                if !stop.load(Ordering::SeqCst) {
                    sink(UiEvent::Disconnect { kind, message });
                }
                return;
            }
            SseOutcome::Reconnect {
                immediate,
                retry_after_ms,
            } => {
                if stop.load(Ordering::SeqCst) {
                    return;
                }
                let wait = if let Some(ms) = retry_after_ms {
                    Duration::from_millis(ms.clamp(250, MAX_RETRY_AFTER_MS))
                } else if immediate {
                    backoff_secs = 1;
                    Duration::from_millis(250)
                } else {
                    let d = Duration::from_secs(backoff_secs);
                    backoff_secs = (backoff_secs * 2).min(30);
                    d
                };
                if !sleep_cancelable(wait, &stop, &cmd_rx, &mut presence, &mut pending_sends) {
                    return;
                }
            }
        }
    }
}

enum SseOutcome {
    Stopped,
    ReauthNeeded,
    Reconnect {
        immediate: bool,
        retry_after_ms: Option<u64>,
    },
    Fatal(DisconnectKind, String),
}

fn sleep_cancelable(
    dur: Duration,
    stop: &AtomicBool,
    cmd_rx: &mpsc::Receiver<WorkerCmd>,
    presence: &mut String,
    pending_sends: &mut VecDeque<String>,
) -> bool {
    let deadline = Instant::now() + dur;
    while Instant::now() < deadline {
        if stop.load(Ordering::SeqCst) {
            return false;
        }
        let rem = deadline.saturating_duration_since(Instant::now());
        match cmd_rx.recv_timeout(rem.min(Duration::from_millis(200))) {
            Ok(WorkerCmd::SetPresence(p)) => *presence = p,
            Ok(WorkerCmd::SendMessage(text)) => {
                if pending_sends.len() >= MAX_PENDING_SENDS {
                    pending_sends.pop_front();
                }
                pending_sends.push_back(text);
            }
            Ok(_) | Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return false,
        }
    }
    !stop.load(Ordering::SeqCst)
}

fn fetch_lobby_info(agent: &ureq::Agent, origin: &str) -> Result<LobbyInfo, HttpError> {
    let url = format!("{origin}/api/v1/lobby");
    let resp = agent.get(&url).call().map_err(map_ureq_err)?;
    resp.into_json()
        .map_err(|e| HttpError::Decode(format!("Invalid /api/v1/lobby response: {e}")))
}

fn magic_code_sign_in(
    auth: &SessionAuth,
    email: &str,
    stop: &AtomicBool,
    cmd_rx: &mpsc::Receiver<WorkerCmd>,
    sink: &UiSink,
) -> Result<(), UiEvent> {
    sink(UiEvent::StatusText("Requesting Magic Code…".into()));
    let req_url = format!("{}/api/v1/auth/magic-code", auth.origin);
    let requested: MagicCodeRequested = auth
        .agent
        .post(&req_url)
        .send_json(MagicCodeRequest {
            email: email.to_owned(),
        })
        .map_err(map_ureq_err)
        .and_then(|r| {
            r.into_json()
                .map_err(|e| HttpError::Decode(format!("Invalid magic-code response: {e}")))
        })
        .map_err(|e| UiEvent::Disconnect {
            kind: DisconnectKind::NetworkError,
            message: format!("Could not request Magic Code: {e}"),
        })?;

    sink(UiEvent::StatusText(format!(
        "Check your email for code {}…",
        requested.label
    )));

    let mut retry_error: Option<String> = None;
    let outcome = loop {
        sink(UiEvent::PromptMagicCode {
            label: requested.label.clone(),
            error: retry_error.take(),
        });
        let Some(code) = wait_for_code(stop, cmd_rx) else {
            return Err(UiEvent::Disconnect {
                kind: DisconnectKind::AuthFailed,
                message: "Sign-in cancelled".into(),
            });
        };
        // Strip spaces and dashes so pasted codes like "1234-5678" or "1234 5678" work cleanly.
        let cleaned_code: String = code
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '-')
            .collect();
        let verify_url = format!("{}/api/v1/auth/magic-code/verify", auth.origin);
        let resp = auth.agent.post(&verify_url).send_json(MagicCodeVerify {
            challenge: requested.challenge.clone(),
            code: cleaned_code,
        });
        match resp {
            Ok(r) => {
                let parsed: VerifyOutcome = r.into_json().map_err(|e| UiEvent::Disconnect {
                    kind: DisconnectKind::NetworkError,
                    message: format!("Invalid verify response: {e}"),
                })?;
                break parsed;
            }
            Err(err) => {
                let mapped = map_ureq_err(err);
                match mapped {
                    HttpError::Status {
                        status: 400 | 401,
                        ref detail,
                        ref message,
                        ..
                    } if detail.as_deref() != Some("TOO_MANY_ATTEMPTS") => {
                        sink(UiEvent::StatusText(format!("{message} — try again")));
                        retry_error = Some(message.clone());
                        continue;
                    }
                    HttpError::Status {
                        status: 429,
                        retry_after_ms,
                        ref message,
                        ..
                    } => {
                        let secs = retry_after_ms.unwrap_or(5_000).div_ceil(1000).max(1);
                        retry_error = Some(format!("{message} (wait {secs}s and try again)"));
                        continue;
                    }
                    other => {
                        return Err(UiEvent::Disconnect {
                            kind: DisconnectKind::AuthFailed,
                            message: format!("Magic Code verification failed: {other}"),
                        });
                    }
                }
            }
        }
    };

    match outcome {
        VerifyOutcome::Session { session } => {
            auth.set_tokens(session.tokens)
                .map_err(|message| UiEvent::Disconnect {
                    kind: DisconnectKind::NetworkError,
                    message,
                })
        }
        VerifyOutcome::CreateLobby { ticket } => {
            complete_join(auth, ticket, true, stop, cmd_rx, sink)
        }
        VerifyOutcome::AskToJoin { ticket } => {
            complete_join(auth, ticket, false, stop, cmd_rx, sink)
        }
        VerifyOutcome::PendingApproval { wait_token } => {
            poll_join_status(auth, &wait_token, stop, cmd_rx, sink)
        }
    }
}

fn complete_join(
    auth: &SessionAuth,
    ticket: String,
    is_create: bool,
    stop: &AtomicBool,
    cmd_rx: &mpsc::Receiver<WorkerCmd>,
    sink: &UiSink,
) -> Result<(), UiEvent> {
    let join_url = format!("{}/api/v1/auth/join", auth.origin);
    let mut retry_error: Option<String> = None;
    loop {
        sink(UiEvent::PromptUsername {
            is_create,
            error: retry_error.take(),
        });
        let Some(username) = wait_for_username(stop, cmd_rx) else {
            return Err(UiEvent::Disconnect {
                kind: DisconnectKind::AuthFailed,
                message: "Join cancelled".into(),
            });
        };
        let resp = auth.agent.post(&join_url).send_json(JoinRequest {
            ticket: ticket.clone(),
            username: username.trim().to_owned(),
        });
        match resp {
            Ok(r) => {
                let outcome: JoinOutcome = r.into_json().map_err(|e| UiEvent::Disconnect {
                    kind: DisconnectKind::NetworkError,
                    message: format!("Invalid join response: {e}"),
                })?;
                return match outcome {
                    JoinOutcome::Session { session } => {
                        auth.set_tokens(session.tokens)
                            .map_err(|message| UiEvent::Disconnect {
                                kind: DisconnectKind::NetworkError,
                                message,
                            })
                    }
                    JoinOutcome::PendingApproval { wait_token } => {
                        poll_join_status(auth, &wait_token, stop, cmd_rx, sink)
                    }
                };
            }
            Err(err) => {
                let mapped = map_ureq_err(err);
                if let HttpError::Status {
                    status: 400 | 409,
                    ref message,
                    ..
                } = mapped
                {
                    sink(UiEvent::StatusText(format!(
                        "{message} — pick another name"
                    )));
                    retry_error = Some(message.clone());
                    continue;
                }
                return Err(UiEvent::Disconnect {
                    kind: DisconnectKind::AuthFailed,
                    message: format!("Could not join Lobby: {mapped}"),
                });
            }
        }
    }
}

fn poll_join_status(
    auth: &SessionAuth,
    wait_token: &str,
    stop: &AtomicBool,
    cmd_rx: &mpsc::Receiver<WorkerCmd>,
    sink: &UiSink,
) -> Result<(), UiEvent> {
    sink(UiEvent::StatusText(
        "Waiting for a Member to Vouch for you…".into(),
    ));
    let url = format!("{}/api/v1/auth/join/status", auth.origin);
    let mut dummy_presence = String::new();
    let mut dummy_sends = VecDeque::new();
    while !stop.load(Ordering::SeqCst) {
        let mut wait = JOIN_POLL_INTERVAL;
        let resp = auth.agent.post(&url).send_json(JoinStatusRequest {
            wait_token: wait_token.to_owned(),
        });
        match resp {
            Ok(r) => {
                let status: JoinStatus = r.into_json().map_err(|e| UiEvent::Disconnect {
                    kind: DisconnectKind::NetworkError,
                    message: format!("Invalid join status response: {e}"),
                })?;
                match status {
                    JoinStatus::PendingApproval => {}
                    JoinStatus::Session { session } => {
                        return auth.set_tokens(session.tokens).map_err(|message| {
                            UiEvent::Disconnect {
                                kind: DisconnectKind::NetworkError,
                                message,
                            }
                        });
                    }
                    JoinStatus::Declined => {
                        return Err(UiEvent::Disconnect {
                            kind: DisconnectKind::AuthFailed,
                            message: "Your Ask to Join request was declined".into(),
                        });
                    }
                }
            }
            Err(err) => {
                let mapped = map_ureq_err(err);
                if matches!(
                    mapped,
                    HttpError::Status {
                        status: 401 | 403,
                        ..
                    }
                ) {
                    return Err(UiEvent::Disconnect {
                        kind: DisconnectKind::AuthFailed,
                        message: format!("Join request expired: {mapped}"),
                    });
                }
                if let HttpError::Status {
                    status: 429,
                    retry_after_ms: Some(ms),
                    ..
                } = mapped
                {
                    wait = Duration::from_millis(ms.clamp(1_000, MAX_RETRY_AFTER_MS));
                }
            }
        }
        if !sleep_cancelable(wait, stop, cmd_rx, &mut dummy_presence, &mut dummy_sends) {
            return Err(UiEvent::Disconnect {
                kind: DisconnectKind::AuthFailed,
                message: "Cancelled while waiting for Vouch".into(),
            });
        }
    }
    Err(UiEvent::Disconnect {
        kind: DisconnectKind::AuthFailed,
        message: "Cancelled".into(),
    })
}

fn wait_for_code(stop: &AtomicBool, cmd_rx: &mpsc::Receiver<WorkerCmd>) -> Option<String> {
    while !stop.load(Ordering::SeqCst) {
        match cmd_rx.recv_timeout(Duration::from_millis(200)) {
            Ok(WorkerCmd::SubmitMagicCode(code)) => return code,
            Ok(_) | Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return None,
        }
    }
    None
}

fn wait_for_username(stop: &AtomicBool, cmd_rx: &mpsc::Receiver<WorkerCmd>) -> Option<String> {
    while !stop.load(Ordering::SeqCst) {
        match cmd_rx.recv_timeout(Duration::from_millis(200)) {
            Ok(WorkerCmd::SubmitUsername(name)) => return name,
            Ok(_) | Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return None,
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn run_sse_session(
    auth: &Arc<SessionAuth>,
    stop: &Arc<AtomicBool>,
    cmd_rx: &mpsc::Receiver<WorkerCmd>,
    sink: &UiSink,
    presence: &mut String,
    last_event_id: &mut Option<String>,
    last_instance_id: &mut String,
    known_members: &mut HashMap<String, Member>,
    seen_msg_ids: &mut HashSet<i64>,
    pending_sends: &mut VecDeque<String>,
    me_id: &mut String,
    lobby_name: &mut String,
    backoff_secs: &mut u64,
) -> SseOutcome {
    let sse_agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(SSE_POLL_TIMEOUT)
        .timeout_write(Duration::from_secs(10))
        .build();

    let events_url = format!("{}/api/v1/events?presence={}", auth.origin, presence);
    let last_id_clone = last_event_id.clone();
    let resp = match auth.authed_request(|_, token| {
        let mut req = sse_agent
            .get(&events_url)
            .set("Authorization", &format!("Bearer {token}"))
            .set("Accept", "text/event-stream");
        if let Some(id) = &last_id_clone {
            req = req.set("Last-Event-ID", id);
        }
        req.call().map_err(map_ureq_err)
    }) {
        Ok(r) => r,
        Err(HttpError::Status {
            status: 401 | 403, ..
        }) => return SseOutcome::ReauthNeeded,
        Err(HttpError::Status {
            status: 429,
            retry_after_ms,
            ..
        }) => {
            return SseOutcome::Reconnect {
                immediate: false,
                retry_after_ms,
            };
        }
        Err(_) => {
            return SseOutcome::Reconnect {
                immediate: false,
                retry_after_ms: None,
            };
        }
    };

    let mut reader = BufReader::new(resp.into_reader());
    let mut parser = SseParser::default();

    // Wait up to 15 s for the opening `event: ready` frame.
    let ready_deadline = Instant::now() + Duration::from_secs(15);
    let ready = loop {
        if stop.load(Ordering::SeqCst) {
            return SseOutcome::Stopped;
        }
        if Instant::now() >= ready_deadline {
            return SseOutcome::Reconnect {
                immediate: false,
                retry_after_ms: None,
            };
        }
        match parser.read_next(&mut reader) {
            Ok(ReadStep::Frame(frame)) => match SseEvent::decode(&frame) {
                Ok(SseEvent::Ready(r)) => break r,
                Ok(SseEvent::Closed(c)) => return handle_closed(&c.reason, auth),
                Ok(_) => continue,
                Err(_) => {
                    return SseOutcome::Reconnect {
                        immediate: false,
                        retry_after_ms: None,
                    };
                }
            },
            Ok(ReadStep::TimedOut) => continue,
            Ok(ReadStep::Eof) | Err(_) => {
                return SseOutcome::Reconnect {
                    immediate: false,
                    retry_after_ms: None,
                };
            }
        }
    };

    if ready.protocol_version != PROTOCOL_VERSION {
        return SseOutcome::Fatal(
            DisconnectKind::InvalidSettings,
            format!(
                "Server switched to unsupported protocol v{}",
                ready.protocol_version
            ),
        );
    }

    *backoff_secs = 1;

    let conn_id = ready.conn_id.clone();
    let instance_id = ready.lobby.instance_id.clone();
    if *last_instance_id != instance_id {
        *last_instance_id = instance_id.clone();
        *last_event_id = None;
        seen_msg_ids.clear();
    }
    let hb_interval = Duration::from_millis(u64::from(ready.heartbeat_ms.max(500)));
    let hb_timeout = hb_interval.saturating_mul(5) / 2;

    *me_id = ready.me.clone();
    *lobby_name = ready.lobby.name.clone();
    known_members.clear();
    let mut me_username = String::new();
    for m in &ready.members {
        known_members.insert(m.id.clone(), m.clone());
        if m.id == *me_id {
            me_username = m.username.clone();
        }
    }

    sink(UiEvent::Connected {
        lobby_name: lobby_name.clone(),
        me_id: me_id.clone(),
        me_username: me_username.clone(),
        members: ready.members.clone(),
    });

    let delta_through = match ready.sync {
        ReadySync::Reset => {
            *last_event_id = None;
            match fetch_history_page(auth) {
                Ok(page) => {
                    for msg in &page.messages {
                        if record_seen_msg(seen_msg_ids, msg.id) {
                            sink(UiEvent::ChatMessage {
                                who: msg.author.username.clone(),
                                html: render_message_html(&auth.origin, msg),
                                timestamp_secs: msg.created_at / 1000,
                                is_self: msg.author.id == *me_id,
                                delayed: true,
                            });
                        }
                    }
                    *last_event_id = Some(format!("{instance_id}:{}", page.cursor));
                    page.cursor
                }
                Err(HttpError::Status {
                    status: 401 | 403, ..
                }) => return SseOutcome::ReauthNeeded,
                Err(HttpError::Status {
                    status: 429,
                    retry_after_ms,
                    ..
                }) => {
                    return SseOutcome::Reconnect {
                        immediate: false,
                        retry_after_ms,
                    };
                }
                Err(_) => {
                    return SseOutcome::Reconnect {
                        immediate: false,
                        retry_after_ms: None,
                    };
                }
            }
        }
        ReadySync::Delta { through } => through,
    };

    let mut last_hb_sent = Instant::now();
    let mut last_pong = Instant::now();
    let mut reset_live_buf_count = 0usize;

    loop {
        if stop.load(Ordering::SeqCst) {
            return SseOutcome::Stopped;
        }

        // Flush any messages typed while reconnecting.
        while let Some(content) = pending_sends.pop_front() {
            if let Some(outcome) =
                send_chat_message(auth, content, stop, cmd_rx, presence, pending_sends, sink)
            {
                return outcome;
            }
        }

        // Drain any pending outgoing UI commands non-blockingly.
        while let Ok(cmd) = cmd_rx.try_recv() {
            match cmd {
                WorkerCmd::SendMessage(content) => {
                    if let Some(outcome) = send_chat_message(
                        auth,
                        content,
                        stop,
                        cmd_rx,
                        presence,
                        pending_sends,
                        sink,
                    ) {
                        return outcome;
                    }
                }
                WorkerCmd::SetPresence(new_presence) => {
                    *presence = new_presence.clone();
                    let url = format!(
                        "{}/api/v1/connections/{}/presence",
                        auth.origin,
                        percent_encode_segment(&conn_id)
                    );
                    let res = auth.authed_request(|agent, token| {
                        agent
                            .put(&url)
                            .set("Authorization", &format!("Bearer {token}"))
                            .send_json(PresenceSetRequest {
                                presence: new_presence.clone(),
                            })
                            .map(|_| ())
                            .map_err(map_ureq_err)
                    });
                    match res {
                        Ok(()) => {}
                        Err(HttpError::Status { status: 410, .. }) => {
                            return SseOutcome::Reconnect {
                                immediate: true,
                                retry_after_ms: None,
                            };
                        }
                        Err(HttpError::Status {
                            status: 401 | 403, ..
                        }) => return SseOutcome::ReauthNeeded,
                        Err(_) => {}
                    }
                }
                WorkerCmd::RejoinChat => {
                    let members: Vec<Member> = known_members.values().cloned().collect();
                    sink(UiEvent::Connected {
                        lobby_name: lobby_name.clone(),
                        me_id: me_id.clone(),
                        me_username: me_username.clone(),
                        members,
                    });
                }
                WorkerCmd::SubmitMagicCode(_) | WorkerCmd::SubmitUsername(_) => {}
            }
        }

        // Unified heartbeat + live re-auth.
        if last_hb_sent.elapsed() >= hb_interval {
            last_hb_sent = Instant::now();
            let hb_url = format!(
                "{}/api/v1/connections/{}/heartbeat",
                auth.origin,
                percent_encode_segment(&conn_id)
            );
            match auth.authed_request(|agent, token| {
                agent
                    .post(&hb_url)
                    .set("Authorization", &format!("Bearer {token}"))
                    .call()
                    .map(|_| ())
                    .map_err(map_ureq_err)
            }) {
                Ok(()) => {}
                Err(HttpError::Status { status: 410, .. }) => {
                    return SseOutcome::Reconnect {
                        immediate: true,
                        retry_after_ms: None,
                    };
                }
                Err(HttpError::Status {
                    status: 401 | 403, ..
                }) => {
                    return SseOutcome::ReauthNeeded;
                }
                Err(_) => {}
            }
        }

        if last_pong.elapsed() > hb_timeout {
            return SseOutcome::Reconnect {
                immediate: false,
                retry_after_ms: None,
            };
        }

        match parser.read_next(&mut reader) {
            Ok(ReadStep::TimedOut) => continue,
            Ok(ReadStep::Eof) | Err(_) => {
                return SseOutcome::Reconnect {
                    immediate: false,
                    retry_after_ms: None,
                };
            }
            Ok(ReadStep::Frame(frame)) => {
                let Ok(ev) = SseEvent::decode(&frame) else {
                    continue;
                };
                if let Some(id) = &frame.id
                    && frame.event == "chat"
                {
                    *last_event_id = Some(id.clone());
                }
                match ev {
                    SseEvent::Pong => {
                        last_pong = Instant::now();
                    }
                    SseEvent::Chat(seq) => {
                        if matches!(ready.sync, ReadySync::Reset) && seq.cursor <= delta_through {
                            continue;
                        }
                        if reset_live_buf_count < SYNC_DELTA_MAX {
                            reset_live_buf_count += 1;
                        }
                        let delayed = matches!(ready.sync, ReadySync::Delta { .. })
                            && seq.cursor <= delta_through;
                        match seq.event {
                            ChatEventKind::Created { message } => {
                                if record_seen_msg(seen_msg_ids, message.id) {
                                    sink(UiEvent::ChatMessage {
                                        who: message.author.username.clone(),
                                        html: render_message_html(&auth.origin, &message),
                                        timestamp_secs: message.created_at / 1000,
                                        is_self: message.author.id == *me_id,
                                        delayed,
                                    });
                                }
                            }
                            ChatEventKind::Edited {
                                message_id,
                                content,
                                ..
                            } => {
                                sink(UiEvent::SystemNotice {
                                    html: format!(
                                        "Message #{message_id} edited: {}",
                                        markdown_to_html(&content)
                                    ),
                                });
                            }
                            ChatEventKind::Deleted { message_id } => {
                                sink(UiEvent::SystemNotice {
                                    html: format!("Message #{message_id} was deleted."),
                                });
                            }
                            ChatEventKind::ReactionSet {
                                message_id,
                                user_id,
                                emoji,
                                active,
                            } => {
                                let who = known_members
                                    .get(&user_id)
                                    .map(|m| m.username.clone())
                                    .unwrap_or(user_id);
                                let verb = if active {
                                    "reacted"
                                } else {
                                    "removed reaction"
                                };
                                sink(UiEvent::SystemNotice {
                                    html: format!(
                                        "{} {verb} {} on #{message_id}",
                                        escape_html(&who),
                                        escape_html(&emoji)
                                    ),
                                });
                            }
                            ChatEventKind::Unknown => {}
                        }
                    }
                    SseEvent::MemberUpsert(u) => {
                        if u.member.id == *me_id {
                            me_username = u.member.username.clone();
                        }
                        known_members.insert(u.member.id.clone(), u.member.clone());
                        sink(UiEvent::MemberUpsert(u.member));
                    }
                    SseEvent::MemberRemoved(r) => {
                        known_members.remove(&r.user_id);
                        sink(UiEvent::MemberRemoved { user_id: r.user_id });
                    }
                    SseEvent::LobbyUpdate(u) => {
                        *lobby_name = u.lobby.name.clone();
                        sink(UiEvent::LobbyRenamed(u.lobby.name));
                    }
                    SseEvent::Closed(c) => return handle_closed(&c.reason, auth),
                    SseEvent::Ready(_) | SseEvent::Unknown => {}
                }
            }
        }
    }
}

fn record_seen_msg(seen: &mut HashSet<i64>, id: i64) -> bool {
    if seen.len() >= MAX_SEEN_MSG_IDS {
        // Keep the newest half by numeric MessageId so memory stays bounded.
        let mut ids: Vec<i64> = seen.iter().copied().collect();
        ids.sort_unstable();
        let cutoff = ids[ids.len() / 2];
        seen.retain(|&m| m >= cutoff);
    }
    seen.insert(id)
}

fn send_chat_message(
    auth: &SessionAuth,
    content: String,
    stop: &AtomicBool,
    cmd_rx: &mpsc::Receiver<WorkerCmd>,
    presence: &mut String,
    pending_sends: &mut VecDeque<String>,
    sink: &UiSink,
) -> Option<SseOutcome> {
    let body = SendMessageRequest {
        nonce: next_nonce(),
        content,
        attachment_ids: Vec::new(),
    };
    let url = format!("{}/api/v1/messages", auth.origin);
    let mut attempt = 0;
    loop {
        let res = auth.authed_request(|agent, token| {
            agent
                .post(&url)
                .set("Authorization", &format!("Bearer {token}"))
                .send_json(&body)
                .map(|_| ())
                .map_err(map_ureq_err)
        });
        match res {
            Ok(()) => return None,
            Err(HttpError::Status {
                status: 401 | 403, ..
            }) => return Some(SseOutcome::ReauthNeeded),
            Err(HttpError::Status {
                status: 429,
                retry_after_ms,
                ..
            }) if attempt == 0 => {
                attempt += 1;
                let wait =
                    Duration::from_millis(retry_after_ms.unwrap_or(1_500).clamp(250, 15_000));
                if !sleep_cancelable(wait, stop, cmd_rx, presence, pending_sends) {
                    return Some(SseOutcome::Stopped);
                }
            }
            Err(err) => {
                sink(UiEvent::SystemNotice {
                    html: format!("Failed to send message: {}", escape_html(&err.to_string())),
                });
                return None;
            }
        }
    }
}

fn fetch_history_page(auth: &SessionAuth) -> Result<MessagePage, HttpError> {
    let url = format!("{}/api/v1/messages?limit=50", auth.origin);
    auth.authed_request(|agent, token| {
        let resp = agent
            .get(&url)
            .set("Authorization", &format!("Bearer {token}"))
            .call()
            .map_err(map_ureq_err)?;
        resp.into_json()
            .map_err(|e| HttpError::Decode(format!("Invalid /api/v1/messages response: {e}")))
    })
}

fn handle_closed(reason: &str, auth: &SessionAuth) -> SseOutcome {
    match reason {
        "session_revoked" => {
            auth.clear_tokens();
            SseOutcome::Fatal(
                DisconnectKind::AuthFailed,
                "Your Lobby session was signed out.".into(),
            )
        }
        "removed" => {
            auth.clear_tokens();
            SseOutcome::Fatal(
                DisconnectKind::AuthFailed,
                "You are no longer a Member of this Lobby.".into(),
            )
        }
        "replaced" => SseOutcome::Fatal(
            DisconnectKind::NameInUse,
            "This session was replaced by another connection.".into(),
        ),
        "auth_expired" => match auth.force_refresh_now() {
            Ok(_) => SseOutcome::Reconnect {
                immediate: true,
                retry_after_ms: None,
            },
            Err(HttpError::Status {
                status: 401 | 403, ..
            }) => SseOutcome::ReauthNeeded,
            Err(_) => SseOutcome::Reconnect {
                immediate: false,
                retry_after_ms: None,
            },
        },
        "slow_consumer" | "heartbeat_timeout" => SseOutcome::Reconnect {
            immediate: true,
            retry_after_ms: None,
        },
        _ => SseOutcome::Reconnect {
            immediate: false,
            retry_after_ms: None,
        },
    }
}
