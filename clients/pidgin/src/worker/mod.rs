//! Background Lobby Protocol v1 connection worker.
//!
//! Runs on its own OS thread per account connection so libpurple's GLib main loop never blocks.
//! Every UI update is emitted through a caller-provided callback (`UiSink`), which the libpurple
//! layer marshals onto the GLib main loop via `g_idle_add_full`.

mod auth;
mod session;

use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use self::auth::{SessionAuth, fetch_lobby_info, magic_code_sign_in};
use crate::{
    protocol::{Member, PROTOCOL_VERSION, normalize_origin},
    tokens::TokenStore,
};

const MAX_RETRY_AFTER_MS: u64 = 60_000;
const MAX_PENDING_SENDS: usize = 32;
const MAX_SEEN_MSG_IDS: usize = 2_000;

/// Process-wide count of live worker and SSE reader threads so `cb_plugin_unload` never lets
/// libpurple unmap the shared library while a detached background thread is still executing.
static LIVE_THREADS: AtomicUsize = AtomicUsize::new(0);

pub fn active_worker_count() -> usize {
    LIVE_THREADS.load(Ordering::SeqCst)
}

pub(super) struct ThreadCounterGuard;

impl ThreadCounterGuard {
    pub(super) fn enter() -> Self {
        LIVE_THREADS.fetch_add(1, Ordering::SeqCst);
        Self
    }
}

impl Drop for ThreadCounterGuard {
    fn drop(&mut self) {
        LIVE_THREADS.fetch_sub(1, Ordering::SeqCst);
    }
}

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
            .spawn(move || {
                let _guard = ThreadCounterGuard::enter();
                run_worker(cfg, stop_bg, cmd_rx, sink);
            })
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

    fn signal_stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.cmd_tx.send(WorkerCmd::SubmitMagicCode(None));
        let _ = self.cmd_tx.send(WorkerCmd::SubmitUsername(None));
    }

    pub fn shutdown(&mut self) {
        self.signal_stop();
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
    }

    /// Signals stop and waits up to `timeout` so Pidgin's GTK main loop never freezes on a hung
    /// socket; if still blocked in a syscall, the thread detaches and `LIVE_THREADS` guards unload.
    pub fn shutdown_bounded(&mut self, timeout: Duration) {
        self.signal_stop();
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

pub(super) enum SseOutcome {
    Stopped,
    ReauthNeeded,
    Reconnect {
        immediate: bool,
        retry_after_ms: Option<u64>,
    },
    Fatal(DisconnectKind, String),
}

struct Worker {
    auth: Arc<SessionAuth>,
    stop: Arc<AtomicBool>,
    cmd_rx: mpsc::Receiver<WorkerCmd>,
    sink: UiSink,
    presence: String,
    last_event_id: Option<String>,
    last_cursor: u64,
    last_instance_id: String,
    known_members: HashMap<String, Member>,
    seen_msg_ids: HashSet<i64>,
    pending_sends: VecDeque<String>,
    me_id: String,
    me_username: String,
    lobby_name: String,
    backoff_secs: u64,
}

impl Worker {
    fn sleep_cancelable(&mut self, dur: Duration, queue_sends: bool) -> bool {
        let deadline = Instant::now() + dur;
        while Instant::now() < deadline {
            if self.stop.load(Ordering::SeqCst) {
                return false;
            }
            let rem = deadline.saturating_duration_since(Instant::now());
            match self
                .cmd_rx
                .recv_timeout(rem.min(Duration::from_millis(200)))
            {
                Ok(WorkerCmd::SetPresence(p)) => self.presence = p,
                Ok(WorkerCmd::SendMessage(text)) if queue_sends => {
                    if self.pending_sends.len() >= MAX_PENDING_SENDS {
                        self.pending_sends.pop_front();
                    }
                    self.pending_sends.push_back(text);
                }
                Ok(_) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return false,
            }
        }
        !self.stop.load(Ordering::SeqCst)
    }

    pub(super) fn record_seen_msg(&mut self, id: i64) -> bool {
        if self.seen_msg_ids.len() >= MAX_SEEN_MSG_IDS {
            // Keep the newest half by numeric MessageId so memory stays bounded.
            let mut ids: Vec<i64> = self.seen_msg_ids.iter().copied().collect();
            ids.sort_unstable();
            let cutoff = ids[ids.len() / 2];
            self.seen_msg_ids.retain(|&m| m >= cutoff);
        }
        self.seen_msg_ids.insert(id)
    }
}

pub(super) fn wait_for_cmd<T>(
    stop: &AtomicBool,
    cmd_rx: &mpsc::Receiver<WorkerCmd>,
    mut extract: impl FnMut(WorkerCmd) -> Option<Option<T>>,
) -> Option<T> {
    while !stop.load(Ordering::SeqCst) {
        match cmd_rx.recv_timeout(Duration::from_millis(200)) {
            Ok(cmd) => {
                if let Some(answer) = extract(cmd) {
                    return answer;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return None,
        }
    }
    None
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
    let info = match fetch_lobby_info(&auth.agent, &origin) {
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
    let mut worker = Worker {
        auth,
        stop,
        cmd_rx,
        sink,
        presence: cfg.initial_presence,
        last_event_id: None,
        last_cursor: 0,
        last_instance_id: info.instance_id,
        known_members: HashMap::new(),
        seen_msg_ids: HashSet::new(),
        pending_sends: VecDeque::new(),
        me_id: String::new(),
        me_username: String::new(),
        lobby_name: info.name,
        backoff_secs: 1,
    };

    while !worker.stop.load(Ordering::SeqCst) {
        match worker.run_sse_session() {
            SseOutcome::Stopped => return,
            SseOutcome::ReauthNeeded => {
                worker.auth.clear_tokens();
                worker.last_event_id = None;
                worker.last_cursor = 0;
                if let Err(disconn) = magic_code_sign_in(
                    &worker.auth,
                    &email,
                    &worker.stop,
                    &worker.cmd_rx,
                    &worker.sink,
                ) {
                    if !worker.stop.load(Ordering::SeqCst) {
                        (worker.sink)(disconn);
                    }
                    return;
                }
                worker.backoff_secs = 1;
            }
            SseOutcome::Fatal(kind, message) => {
                if !worker.stop.load(Ordering::SeqCst) {
                    (worker.sink)(UiEvent::Disconnect { kind, message });
                }
                return;
            }
            SseOutcome::Reconnect {
                immediate,
                retry_after_ms,
            } => {
                if worker.stop.load(Ordering::SeqCst) {
                    return;
                }
                let wait = if let Some(ms) = retry_after_ms {
                    Duration::from_millis(ms.clamp(250, MAX_RETRY_AFTER_MS))
                } else if immediate {
                    worker.backoff_secs = 1;
                    Duration::from_millis(250)
                } else {
                    let d = Duration::from_secs(worker.backoff_secs);
                    worker.backoff_secs = (worker.backoff_secs * 2).min(30);
                    d
                };
                if !worker.sleep_cancelable(wait, true) {
                    return;
                }
            }
        }
    }
}
