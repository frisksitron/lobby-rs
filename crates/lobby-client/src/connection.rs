//! Live Lobby connection: SSE event stream (`GET /api/v1/events`), unified heartbeat + live
//! re-auth (`POST /api/v1/connections/{connId}/heartbeat`), and connection-scoped REST command
//! dispatch (serial coalescing queue + bypass lane).

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
    },
    time::Duration,
};

use futures_util::FutureExt as _;
use lobby_protocol::{
    AccessRequest, AccessRequestRemoved, AccessToken, ConnId, Email, Emote, EmoteName, LobbyInfo,
    Member, MemberRemoved, Message, MessageId, MessagePage, MessageSend, PROTOCOL_VERSION,
    Presence, ReadySync, RtcAnswer, RtcOffer, RtcRestart, SequencedEvent, ShareStart, ShareUpdate,
    ShareWatch, SyncCursor, TypingStart, UserId, VoiceEnded, VoiceFlags, VoiceJoined,
    VoiceSpeaking, WatchDropped,
};
use tokio::{
    runtime::Handle,
    sync::{Notify, mpsc, oneshot},
    time::{Instant, sleep, sleep_until},
};
use tokio_util::sync::CancellationToken;
use tracing::{Instrument as _, info, info_span, warn};

pub use self::redial::ReconnectPolicy;
use self::redial::{AfterClose, CloseOutcome, Ended, Hold, Redial, Refresh, Step, Stop, Woken};
use self::sse::{ClassifiedSse, SseItem, SseReader, ready_snapshot};
use crate::{
    ClientTask,
    api::{ApiClient, ApiError, ApiKind},
    netwatch::NetworkWatch,
    session::SessionEvent,
};

mod commands;
mod redial;
mod session;
mod sse;

/// Inbound events are awaited, never dropped: chat and control must not be lost.
pub(crate) const EVENT_QUEUE: usize = 256;
/// `send` fails with `QueueFull` beyond this, rather than buffer without bound.
const COMMAND_QUEUE: usize = 64;
/// How long to wait for the first `event: ready` after `GET /events` returns `200 OK`.
pub const DEFAULT_READY_TIMEOUT: Duration = Duration::from_secs(10);
/// Proactive token refresh happens this long before the access token expires, sent on the next
/// heartbeat to advance the SSE stream's auth deadline in place.
const REFRESH_LEAD: Duration = Duration::from_secs(120);
const REFRESH_RETRY: Duration = Duration::from_secs(15);
/// The stream is stale after this many heartbeats without any SSE frame (e.g. `event: pong`).
const STALE_HEARTBEATS: f64 = 2.5;
/// The stale deadline never drops below this, whatever the server's heartbeat.
const STALE_FLOOR: Duration = Duration::from_secs(1);
/// After an OS resume or network change: no SSE frame within this long of our heartbeat probe
/// means the stream is dead.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(3);
/// Budget on shutdown to flush a pending `DELETE /voice` before exiting.
const CLOSE_BUDGET: Duration = Duration::from_millis(150);

/// Local correlation id for a REST command sent through [`Connection`]; never put on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CmdId(pub u64);

/// Commands the Session dispatches through [`Connection`] over REST.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnCommand {
    MessageSend(MessageSend),
    MessageEdit {
        message_id: MessageId,
        content: String,
    },
    MessageDelete {
        message_id: MessageId,
    },
    ReactionSet {
        message_id: MessageId,
        emoji: String,
        active: bool,
    },
    /// Bypass: runs concurrently, never blocks behind the serial queue.
    Typing,
    /// Bypass: ordered by `(voiceSessionId, rev)`, never blocks behind the serial queue.
    RtcAnswer(RtcAnswer),
    /// Serial, coalescing to latest value.
    PresenceSet(Presence),
    /// Serial.
    VoiceJoin(VoiceFlags),
    /// Serial.
    VoiceLeave,
    /// Serial, coalescing to latest value.
    VoiceStateSet(VoiceFlags),
    /// Serial.
    RtcRestart(RtcRestart),
    /// Serial.
    ScreenShareStart(ShareStart),
    /// Serial, coalescing field-by-field (`audio`, `drawing`, `source`).
    ScreenShareUpdate(ShareUpdate),
    /// Serial.
    ScreenShareStop,
    /// Serial, coalescing to latest sharer.
    ScreenShareWatch(ShareWatch),
    /// Serial.
    ScreenShareUnwatch,
}

impl ConnCommand {
    fn is_bypass(&self) -> bool {
        matches!(self, Self::Typing | Self::RtcAnswer(_))
    }

    fn is_coalescing_setter(&self) -> bool {
        matches!(
            self,
            Self::PresenceSet(_)
                | Self::VoiceStateSet(_)
                | Self::ScreenShareUpdate(_)
                | Self::ScreenShareWatch(_)
        )
    }

    fn same_setter_kind(&self, other: &Self) -> bool {
        matches!(
            (self, other),
            (Self::PresenceSet(_), Self::PresenceSet(_))
                | (Self::VoiceStateSet(_), Self::VoiceStateSet(_))
                | (Self::ScreenShareUpdate(_), Self::ScreenShareUpdate(_))
                | (Self::ScreenShareWatch(_), Self::ScreenShareWatch(_))
        )
    }
}

/// Successful HTTP response payload for a [`ConnCommand`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandOk {
    Empty,
    Message(Box<Message>),
    VoiceJoined(VoiceJoined),
    VoiceFlags(VoiceFlags),
}

/// Session-visible snapshot carried by SSE `event: ready`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadySnapshot {
    pub conn_id: ConnId,
    pub me: UserId,
    pub email: Email,
    pub lobby: LobbyInfo,
    pub members: Vec<Member>,
    pub access_requests: Vec<AccessRequest>,
    pub emotes: Vec<Emote>,
    pub cursor: u64,
}

/// Live server-pushed events delivered over SSE (`GET /api/v1/events`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveEvent {
    /// Server sent `sync: { kind: "reset" }` and the client fetched the latest `MessagePage`.
    ReadyReset {
        ready: Box<ReadySnapshot>,
        page: MessagePage,
    },
    /// Server sent `sync: { kind: "delta", through }`; replayed `Chat` frames follow through
    /// `through`.
    ReadyDelta {
        ready: Box<ReadySnapshot>,
        through: u64,
    },
    Chat(SequencedEvent),
    MemberUpsert(Member),
    MemberRemoved(MemberRemoved),
    AccessRequestUpsert(AccessRequest),
    AccessRequestRemoved(AccessRequestRemoved),
    LobbyUpdate(Box<LobbyInfo>),
    EmoteUpsert(Emote),
    EmoteRemoved(EmoteName),
    TypingStart(TypingStart),
    VoiceSpeaking(VoiceSpeaking),
    RtcOffer(RtcOffer),
    VoiceEnded(VoiceEnded),
    WatchDropped(WatchDropped),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnEvent {
    Phase(Phase),
    Event(LiveEvent),
    CommandResult {
        id: CmdId,
        result: Result<CommandOk, ApiError>,
    },
    /// A queued coalescing state setter was superseded by a newer command of the same kind before
    /// it was sent.
    CommandSuperseded(CmdId),
    /// `GET /events` returned `200 OK` (`text/event-stream`), but no `event: ready` arrived in
    /// time (often an HTTPS-inspecting antivirus or proxy buffering SSE).
    StreamBuffered,
    Disconnected,
    /// This device is signed out of the Lobby. Always the connection's last event.
    SignedOut(SignedOutWhy),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignedOutWhy {
    Expired,
    /// The Lobby ended this session (`session_revoked`): a Sign Out, here or everywhere from
    /// another device.
    Revoked,
    Removed,
}

/// Durations, not instants: the actor runs on Tokio's clock and the UI on its own, so the UI
/// turns `retry_in` into a deadline when the event arrives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    Connecting {
        attempt: u32,
    },
    Connected,
    Reconnecting {
        attempt: u32,
        max: u32,
        retry_in: Duration,
    },
    Offline {
        retry_in: Duration,
    },
    Unavailable {
        attempts: u32,
    },
    ProtocolMismatch,
    NeedsAuth,
    SessionReplaced,
}

impl Phase {
    pub fn retry_in(&self) -> Option<Duration> {
        match self {
            Phase::Reconnecting { retry_in, .. } | Phase::Offline { retry_in } => Some(*retry_in),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConnError {
    #[error("not connected")]
    NotConnected,
    #[error("too many commands queued")]
    QueueFull,
}

#[derive(Debug)]
pub(crate) struct Command {
    pub(crate) socket: u64,
    pub(crate) id: CmdId,
    pub(crate) cmd: ConnCommand,
}

/// The active SSE connection's generation number, or [`NO_SOCKET`]. Each live stream gets a new
/// number, so a command accepted for one stream never runs on the next.
pub(crate) type SocketId = Arc<AtomicU64>;
pub(crate) const NO_SOCKET: u64 = 0;

#[derive(Default)]
pub(crate) struct Signals {
    pub(crate) retry: Notify,
    pub(crate) probe: Notify,
    pub(crate) presence: WantedPresence,
    /// The presence sent in the active SSE stream's query (`None` while disconnected).
    pub(crate) identified_presence: ReportedPresence,
    /// The Session's current chat sync cursor, sent as `Last-Event-ID` on `GET /api/v1/events`.
    pub(crate) sync: std::sync::Mutex<Option<SyncCursor>>,
    /// True from `ReadySync::Reset` until `ReadyReset` succeeds, blocking stale cursor restores.
    pub(crate) reset_pending: AtomicBool,
}

/// The presence reported when opening the active SSE stream (`None` while disconnected).
#[derive(Default)]
pub(crate) struct ReportedPresence(AtomicU8);

impl ReportedPresence {
    pub(crate) fn set(&self, presence: Presence) {
        let v = match presence {
            Presence::Idle => 2,
            Presence::Dnd => 3,
            Presence::Online | Presence::Offline => 1,
        };
        self.0.store(v, Ordering::SeqCst);
    }

    pub(crate) fn clear(&self) {
        self.0.store(0, Ordering::SeqCst);
    }

    pub(crate) fn get(&self) -> Option<Presence> {
        match self.0.load(Ordering::SeqCst) {
            1 => Some(Presence::Online),
            2 => Some(Presence::Idle),
            3 => Some(Presence::Dnd),
            _ => None,
        }
    }
}

/// What the Session wants others to see, passed as `?presence=` on every `GET /api/v1/events` so
/// a reconnect never shows the Member online for a moment first.
#[derive(Default)]
pub(crate) struct WantedPresence(AtomicU8);

impl WantedPresence {
    pub(crate) fn set(&self, presence: Presence) {
        let v = match presence {
            Presence::Idle => 1,
            Presence::Dnd => 2,
            Presence::Online | Presence::Offline => 0,
        };
        self.0.store(v, Ordering::SeqCst);
    }

    pub(crate) fn get(&self) -> Presence {
        match self.0.load(Ordering::SeqCst) {
            1 => Presence::Idle,
            2 => Presence::Dnd,
            _ => Presence::Online,
        }
    }
}

pub struct Connection {
    cmds: mpsc::Sender<Command>,
    socket: SocketId,
    cancel: CancellationToken,
    signals: Arc<Signals>,
    done: Option<oneshot::Receiver<()>>,
    rt: Option<Handle>,
    /// Calls [`Self::probe_now`] on every network change, so a Wi-Fi switch is not found out by
    /// the stale-heartbeat timer or a failed send. Bursts of changes coalesce in the signal.
    _network: Option<NetworkWatch>,
}

impl Connection {
    pub(crate) fn spawn(
        rt: &Handle,
        api: Arc<ApiClient>,
        policy: ReconnectPolicy,
        ready_timeout: Duration,
        events: mpsc::Sender<SessionEvent>,
        sync: Option<SyncCursor>,
        watch_network: bool,
    ) -> Connection {
        let (cmds_tx, cmds_rx) = mpsc::channel(COMMAND_QUEUE);
        let cancel = CancellationToken::new();
        let signals = Arc::new(Signals {
            sync: std::sync::Mutex::new(sync),
            ..Signals::default()
        });
        let network = watch_network
            .then(|| {
                let signals = signals.clone();
                NetworkWatch::start(move || signals.probe.notify_one())
            })
            .flatten();
        let socket = Arc::new(AtomicU64::new(NO_SOCKET));
        let (done_tx, done_rx) = oneshot::channel();
        let span = info_span!("conn", lobby = %api.origin());
        let actor = Actor {
            api,
            redial: Redial::new(policy),
            ready_timeout,
            events,
            cmds: cmds_rx,
            cancel: cancel.clone(),
            signals: signals.clone(),
            socket: socket.clone(),
            sockets: 0,
        };
        rt.spawn(
            async move {
                actor.run().await;
                drop(done_tx);
            }
            .instrument(span),
        );
        Connection {
            cmds: cmds_tx,
            socket,
            cancel,
            signals,
            done: Some(done_rx),
            rt: Some(rt.clone()),
            _network: network,
        }
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn detached(
        cmds: mpsc::Sender<Command>,
        socket: SocketId,
        cancel: CancellationToken,
        signals: Arc<Signals>,
    ) -> Connection {
        Connection {
            cmds,
            socket,
            cancel,
            signals,
            done: None,
            rt: None,
            _network: None,
        }
    }

    pub fn send(&self, id: CmdId, cmd: ConnCommand) -> Result<(), ConnError> {
        let socket = self.socket.load(Ordering::SeqCst);
        if socket == NO_SOCKET {
            return Err(ConnError::NotConnected);
        }
        let command = Command { socket, id, cmd };
        self.cmds.try_send(command).map_err(|e| match e {
            mpsc::error::TrySendError::Full(_) => ConnError::QueueFull,
            mpsc::error::TrySendError::Closed(_) => ConnError::NotConnected,
        })
    }

    pub fn retry_now(&self) {
        self.signals.retry.notify_one();
    }

    pub fn probe_now(&self) {
        self.signals.probe.notify_one();
    }

    pub fn set_wanted_presence(&self, presence: Presence) {
        self.signals.presence.set(presence);
    }

    pub(crate) fn identified_presence(&self) -> Option<Presence> {
        self.signals.identified_presence.get()
    }

    pub(crate) fn set_sync(&self, sync: Option<SyncCursor>) {
        if self.signals.reset_pending.load(Ordering::SeqCst) {
            return;
        }
        *self.signals.sync.lock().expect("sync cursor") = sync;
    }

    /// Cancels the actor and resolves once it has flushed any queued `DELETE /voice` (bounded at
    /// 150 ms) and exited.
    pub fn shutdown(mut self) -> ClientTask<()> {
        self.cancel.cancel();
        let done = self.done.take();
        match (self.rt.as_ref(), done) {
            (Some(rt), Some(done)) => ClientTask::spawn(rt, async move {
                let _ = done.await;
            }),
            _ => ClientTask::ready(()),
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

struct Actor {
    api: Arc<ApiClient>,
    redial: Redial,
    ready_timeout: Duration,
    events: mpsc::Sender<SessionEvent>,
    cmds: mpsc::Receiver<Command>,
    cancel: CancellationToken,
    signals: Arc<Signals>,
    socket: SocketId,
    sockets: u64,
}

struct Gone;

enum End {
    /// `token` is the one the Lobby refused, if `outcome` is `AuthRefused` or `AuthExpired`.
    Closed {
        outcome: CloseOutcome,
        token: AccessToken,
        up_for: Option<Duration>,
    },
    Other(Ended),
}

enum SessionEnd {
    Closed {
        outcome: CloseOutcome,
        token: AccessToken,
    },
    Dead,
    NeedsAuth,
}

enum Wake {
    RetryOnly,
    RetryOrResume,
}

impl Actor {
    async fn emit(&self, ev: ConnEvent) -> Result<(), Gone> {
        tokio::select! {
            biased;
            () = self.cancel.cancelled() => Err(Gone),
            sent = self.events.send(SessionEvent::Conn(ev)) => sent.map_err(|_| Gone),
        }
    }

    async fn run(mut self) {
        loop {
            let connecting = Phase::Connecting {
                attempt: self.redial.attempt(),
            };
            if self.emit(ConnEvent::Phase(connecting)).await.is_err() {
                return;
            }
            let Ok(end) = self.attempt().await else {
                return;
            };
            self.socket.store(NO_SOCKET, Ordering::SeqCst);
            self.signals.identified_presence.clear();
            while self.cmds.try_recv().is_ok() {}
            let Ok(step) = self.settle(end).await else {
                return;
            };
            match step {
                Step::Stop(stop) => {
                    let ev = match stop {
                        Stop::ProtocolMismatch => ConnEvent::Phase(Phase::ProtocolMismatch),
                        Stop::Expired => ConnEvent::SignedOut(SignedOutWhy::Expired),
                        Stop::Ended(why) => {
                            tokio::select! {
                                biased;
                                () = self.cancel.cancelled() => return,
                                () = self.api.clear() => {}
                            }
                            ConnEvent::SignedOut(why)
                        }
                    };
                    let _ = self.emit(ev).await;
                    return;
                }
                Step::Hold(hold) => {
                    let phase = match hold {
                        Hold::Replaced => Phase::SessionReplaced,
                        Hold::Refused { attempts } => {
                            warn!(
                                "the server refused /events twice as invalid: this client sends \
                                 something it refuses"
                            );
                            Phase::Unavailable { attempts }
                        }
                    };
                    if self.emit(ConnEvent::Phase(phase)).await.is_err() {
                        return;
                    }
                    if self.wait(None, Wake::RetryOnly).await.is_err() {
                        return;
                    }
                    self.redial.held();
                }
                Step::Now => {}
                Step::GiveUp(phase) => {
                    warn!(attempts = self.redial.attempt(), "giving up until Try now");
                    if self.emit(ConnEvent::Phase(phase)).await.is_err() {
                        return;
                    }
                    if self.wait(None, Wake::RetryOrResume).await.is_err() {
                        return;
                    }
                    self.redial.asked();
                }
                Step::Wait {
                    phase,
                    delay,
                    attempt,
                } => {
                    let offline = matches!(phase, Phase::Offline { .. });
                    info!(attempt, ?delay, offline, "reconnecting after a wait");
                    if self.emit(ConnEvent::Phase(phase)).await.is_err() {
                        return;
                    }
                    match self.wait(Some(delay), Wake::RetryOrResume).await {
                        Err(Gone) => return,
                        Ok(how) => self.redial.woke(how),
                    }
                }
            }
        }
    }

    async fn settle(&mut self, end: End) -> Result<Step, Gone> {
        match end {
            End::Closed {
                outcome,
                token,
                up_for,
            } => {
                self.emit(ConnEvent::Disconnected).await?;
                match self.redial.closed(outcome, up_for, rand::random()) {
                    AfterClose::Refresh => {
                        let outcome = self.refresh(&token).await?;
                        Ok(self.redial.refreshed(outcome, rand::random()))
                    }
                    AfterClose::Step(step) => Ok(step),
                }
            }
            End::Other(ended) => {
                match ended {
                    Ended::NeedsAuth | Ended::ProtocolMismatch => {}
                    Ended::Failed { .. } | Ended::Dead { .. } => {
                        self.emit(ConnEvent::Disconnected).await?;
                    }
                }
                Ok(self.redial.ended(ended, rand::random()))
            }
        }
    }

    async fn refresh(&self, refused: &AccessToken) -> Result<Refresh, Gone> {
        let refreshed = tokio::select! {
            biased;
            () = self.cancel.cancelled() => return Err(Gone),
            r = self.api.force_refresh(refused) => r,
        };
        Ok(match refreshed {
            Ok(_) => {
                info!("access token refused: refreshed, reconnecting");
                Refresh::Done
            }
            Err(e) if e.kind == ApiKind::SessionExpired => Refresh::SessionExpired,
            Err(e) => {
                warn!(error = %e, "refresh after auth refusal failed");
                Refresh::Failed
            }
        })
    }

    async fn wait(&self, delay: Option<Duration>, wake: Wake) -> Result<Woken, Gone> {
        let timer = async {
            match delay {
                Some(d) => sleep(d).await,
                None => std::future::pending().await,
            }
        };
        let resumed = async {
            match wake {
                Wake::RetryOrResume => self.signals.probe.notified().await,
                Wake::RetryOnly => std::future::pending().await,
            }
        };
        tokio::select! {
            biased;
            () = self.cancel.cancelled() => Err(Gone),
            () = self.signals.retry.notified() => {
                info!("retry requested");
                Ok(Woken::Asked)
            }
            () = resumed => {
                info!("the OS resumed or the network changed: retrying now");
                Ok(Woken::Asked)
            }
            () = timer => Ok(Woken::Timer),
        }
    }

    fn forget_stale_signals(&self) {
        let _ = self.signals.retry.notified().now_or_never();
        let _ = self.signals.probe.notified().now_or_never();
    }

    async fn attempt(&mut self) -> Result<End, Gone> {
        self.forget_stale_signals();
        let token_res = tokio::select! {
            biased;
            () = self.cancel.cancelled() => return Err(Gone),
            t = self.api.access_token() => t,
        };
        let (token, _) = match token_res {
            Ok(pair) => pair,
            Err(e) => {
                if matches!(
                    e.kind,
                    ApiKind::SessionExpired | ApiKind::KeychainUnavailable
                ) {
                    info!(error = %e, "no usable session");
                    return Ok(End::Other(Ended::NeedsAuth));
                }
                warn!(error = %e, "could not get an access token");
                return Ok(End::Other(Ended::Failed { no_network: false }));
            }
        };

        let presence = self.signals.presence.get();
        let sync = self.signals.sync.lock().expect("sync cursor").clone();
        self.signals.identified_presence.set(presence);

        let opened = tokio::select! {
            biased;
            () = self.cancel.cancelled() => return Err(Gone),
            res = self.api.open_events(presence, sync.as_ref(), &token) => res,
        };
        let res = match opened {
            Ok(res) => res,
            Err((e, no_network)) => {
                if e.status == Some(401) {
                    info!(error = %e, "/events returned 401");
                    return Ok(End::Closed {
                        outcome: CloseOutcome::AuthRefused,
                        token,
                        up_for: None,
                    });
                }
                if e.status == Some(400) {
                    warn!(error = %e, "/events returned 400");
                    return Ok(End::Closed {
                        outcome: CloseOutcome::ProtocolViolation,
                        token,
                        up_for: None,
                    });
                }
                warn!(error = %e, no_network, "opening /events failed");
                return Ok(End::Other(Ended::Failed { no_network }));
            }
        };

        let mut reader = SseReader::new(res);
        // Wait up to `ready_timeout` for the initial `event: ready`. If a proxy or antivirus
        // buffers the `200 OK` SSE response, surface an explicit Issue before retrying.
        let ready = match self.await_ready(&mut reader).await? {
            ReadyWait::Ready(r) => r,
            ReadyWait::Buffered => {
                warn!(timeout = ?self.ready_timeout, "/events returned 200 OK but no ready arrived");
                self.emit(ConnEvent::StreamBuffered).await?;
                return Ok(End::Other(Ended::Failed { no_network: false }));
            }
            ReadyWait::Closed(outcome) => {
                return Ok(End::Closed {
                    outcome,
                    token,
                    up_for: None,
                });
            }
            ReadyWait::Failed(why) => {
                warn!(%why, "reading initial ready failed");
                return Ok(End::Other(Ended::Failed { no_network: false }));
            }
        };

        if ready.protocol_version != PROTOCOL_VERSION {
            warn!(
                server = ready.protocol_version,
                client = PROTOCOL_VERSION,
                "protocol mismatch in ready"
            );
            return Ok(End::Other(Ended::ProtocolMismatch));
        }

        let heartbeat = Duration::from_millis(u64::from(ready.heartbeat_ms.max(50)));
        let stale_after = heartbeat.mul_f64(STALE_HEARTBEATS).max(STALE_FLOOR);
        let ready_sync = ready.sync;
        let conn_id = ready.conn_id.clone();
        let snapshot = ready_snapshot(*ready);

        self.sockets += 1;
        let socket = self.sockets;

        match ready_sync {
            ReadySync::Reset => {
                // Rule 3: never send a stale pre-reset cursor as Last-Event-ID while resetting.
                self.signals.reset_pending.store(true, Ordering::SeqCst);
                *self.signals.sync.lock().expect("sync cursor") = None;
                match self
                    .finish_reset(
                        &mut reader,
                        &conn_id,
                        snapshot,
                        socket,
                        heartbeat,
                        stale_after,
                    )
                    .await?
                {
                    ResetOutcome::Done => {}
                    ResetOutcome::Closed(outcome) => {
                        return Ok(End::Closed {
                            outcome,
                            token,
                            up_for: None,
                        });
                    }
                    ResetOutcome::NeedsAuth => return Ok(End::Other(Ended::NeedsAuth)),
                    ResetOutcome::Dead => {
                        return Ok(End::Other(Ended::Dead {
                            up_for: Duration::ZERO,
                        }));
                    }
                    ResetOutcome::Failed => {
                        return Ok(End::Other(Ended::Failed { no_network: false }));
                    }
                }
            }
            ReadySync::Delta { through } => {
                let sent_cursor = sync
                    .as_ref()
                    .filter(|c| c.instance_id == snapshot.lobby.instance_id)
                    .map_or(0, |c| c.cursor);
                match self
                    .finish_delta(
                        &mut reader,
                        &conn_id,
                        snapshot,
                        (sent_cursor, through.get()),
                        socket,
                        (heartbeat, stale_after),
                    )
                    .await?
                {
                    ResetOutcome::Done => {}
                    ResetOutcome::Closed(outcome) => {
                        return Ok(End::Closed {
                            outcome,
                            token,
                            up_for: None,
                        });
                    }
                    ResetOutcome::NeedsAuth => return Ok(End::Other(Ended::NeedsAuth)),
                    ResetOutcome::Dead => {
                        return Ok(End::Other(Ended::Dead {
                            up_for: Duration::ZERO,
                        }));
                    }
                    ResetOutcome::Failed => {
                        return Ok(End::Other(Ended::Failed { no_network: false }));
                    }
                }
            }
        }

        info!(conn_id = %conn_id, "sse connected");
        let identified = Instant::now();
        let ended = self
            .session(
                &mut reader,
                conn_id.clone(),
                token,
                socket,
                heartbeat,
                stale_after,
            )
            .await;
        let up_for = identified.elapsed();
        match ended {
            Ok(SessionEnd::Closed { outcome, token }) => Ok(End::Closed {
                outcome,
                token,
                up_for: Some(up_for),
            }),
            Ok(SessionEnd::Dead) => Ok(End::Other(Ended::Dead { up_for })),
            Ok(SessionEnd::NeedsAuth) => Ok(End::Other(Ended::NeedsAuth)),
            Err(Gone) => Err(Gone),
        }
    }

    async fn await_ready(&self, reader: &mut SseReader) -> Result<ReadyWait, Gone> {
        let deadline = Instant::now() + self.ready_timeout;
        loop {
            let item = tokio::select! {
                biased;
                () = self.cancel.cancelled() => return Err(Gone),
                () = sleep_until(deadline) => return Ok(ReadyWait::Buffered),
                next = reader.next() => next,
            };
            match item {
                Ok(Some(SseItem::Event(ev))) => match sse::classify(ev) {
                    ClassifiedSse::Ready(r) => return Ok(ReadyWait::Ready(r)),
                    ClassifiedSse::Closed(reason) => {
                        return Ok(ReadyWait::Closed(CloseOutcome::Reason(reason)));
                    }
                    ClassifiedSse::Pong | ClassifiedSse::Live(_) => {}
                },
                Ok(Some(SseItem::Ignored)) => {}
                Ok(None) => return Ok(ReadyWait::Closed(CloseOutcome::UnexpectedEof)),
                Err(e) => return Ok(ReadyWait::Failed(e.to_string())),
            }
        }
    }
}

enum ReadyWait {
    Ready(Box<lobby_protocol::Ready>),
    Buffered,
    Closed(CloseOutcome),
    Failed(String),
}

enum ResetOutcome {
    Done,
    Closed(CloseOutcome),
    NeedsAuth,
    Dead,
    Failed,
}
