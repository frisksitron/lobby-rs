//! Live Lobby connection: SSE event stream (`GET /api/v1/events`), unified heartbeat + live
//! re-auth (`POST /api/v1/connections/{connId}/heartbeat`), and connection-scoped REST command
//! dispatch (serial coalescing queue + bypass lane).

use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
    },
    time::Duration,
};

use futures_util::{FutureExt as _, future::BoxFuture};
use lobby_protocol::{
    AccessRequest, AccessRequestRemoved, AccessToken, ConnId, Email, Emote, EmoteName, ErrorCode,
    LobbyInfo, Member, MemberRemoved, Message, MessageId, MessagePage, PROTOCOL_VERSION, Presence,
    RestMessageSend, RtcAnswer, RtcOffer, RtcRestart, SequencedEvent, ShareStart, ShareWatch,
    SyncCursor, TypingStart, UserId, VoiceEnded, VoiceFlags, VoiceSpeaking, WatchDropped,
    generated::{ReadySync, ShareUpdate, VoiceJoined},
    limits,
};
use tokio::{
    runtime::Handle,
    sync::{Notify, mpsc, oneshot},
    time::{Instant, sleep, sleep_until, timeout},
};
use tokio_util::sync::CancellationToken;
use tracing::{Instrument as _, debug, info, info_span, warn};

pub use self::redial::ReconnectPolicy;
use self::redial::{AfterClose, CloseOutcome, Ended, Hold, Redial, Refresh, Step, Stop, Woken};
use self::sse::{ClassifiedSse, SseItem, SseReadError, SseReader, convert_ready};
use crate::{
    ClientTask,
    api::{ApiClient, ApiError, ApiKind, Page},
    netwatch::NetworkWatch,
    session::SessionEvent,
};

mod redial;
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
    MessageSend(RestMessageSend),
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

struct QueuedSerial {
    id: CmdId,
    cmd: ConnCommand,
    retried: bool,
}

type SerialResult = (CmdId, ConnCommand, bool, Result<CommandOk, ApiError>);
type SerialFuture = BoxFuture<'static, SerialResult>;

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
        let snapshot = convert_ready(*ready);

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
                self.signals.reset_pending.store(false, Ordering::SeqCst);
                self.socket.store(socket, Ordering::SeqCst);
                self.emit(ConnEvent::Event(LiveEvent::ReadyDelta {
                    ready: Box::new(snapshot),
                    through: through.get(),
                }))
                .await?;
                self.emit(ConnEvent::Phase(Phase::Connected)).await?;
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
            Err(Gone) => {
                self.flush_voice_leave(&conn_id, socket).await;
                Err(Gone)
            }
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

    /// Normative `reset` sequence: fetch `GET /api/v1/messages` concurrently while reading SSE and
    /// buffering incoming live events (capping buffered `chat` events at `SYNC_DELTA_MAX = 500`),
    /// then emit `ReadyReset` + `Phase::Connected` + buffered events with `cursor > page.cursor`.
    async fn finish_reset(
        &mut self,
        reader: &mut SseReader,
        conn_id: &ConnId,
        ready: ReadySnapshot,
        socket: u64,
        heartbeat_interval: Duration,
        stale_after: Duration,
    ) -> Result<ResetOutcome, Gone> {
        let api = self.api.clone();
        let mut fetch =
            Box::pin(async move { api.messages(Page::Latest, limits::HISTORY_DEFAULT).await });
        let mut buffered: Vec<LiveEvent> = Vec::new();
        let mut chat_buffered: usize = 0;
        let max_total_buffered = limits::SYNC_DELTA_MAX * 4;
        let deadline = Instant::now() + stale_after.max(Duration::from_secs(30));
        let mut next_hb = Instant::now() + heartbeat_interval;
        let mut hb_flight: Option<BoxFuture<'static, Result<AccessToken, ApiError>>> = None;

        let page = loop {
            tokio::select! {
                biased;
                () = self.cancel.cancelled() => return Err(Gone),
                page_res = &mut fetch => match page_res {
                    Ok(page) => break page,
                    Err(e) if e.kind == ApiKind::SessionExpired => {
                        return Ok(ResetOutcome::NeedsAuth);
                    }
                    Err(e) => {
                        warn!(error = %e, "GET /messages failed during reset sync");
                        return Ok(ResetOutcome::Failed);
                    }
                },
                () = sleep_until(next_hb), if hb_flight.is_none() => {
                    let api = self.api.clone();
                    let cid = conn_id.clone();
                    hb_flight = Some(Box::pin(async move { api.heartbeat(&cid, REFRESH_LEAD).await }));
                }
                hb_res = async { hb_flight.as_mut().expect("guarded").await }, if hb_flight.is_some() => {
                    hb_flight = None;
                    match hb_res {
                        Ok(_) => next_hb = Instant::now() + heartbeat_interval,
                        Err(e) if e.kind == ApiKind::SessionExpired => {
                            return Ok(ResetOutcome::NeedsAuth);
                        }
                        Err(e) if e.kind == ApiKind::Server(ErrorCode::ConnectionClosed) => {
                            return Ok(ResetOutcome::Closed(CloseOutcome::UnexpectedEof));
                        }
                        Err(_) => next_hb = Instant::now() + heartbeat_interval.min(REFRESH_RETRY),
                    }
                }
                next = reader.next() => match next {
                    Ok(Some(SseItem::Event(ev))) => match sse::classify(ev) {
                        ClassifiedSse::Live(live) => {
                            if matches!(live, LiveEvent::Chat(_)) {
                                chat_buffered += 1;
                                if chat_buffered > limits::SYNC_DELTA_MAX {
                                    warn!(
                                        chat_buffered,
                                        "reset sync chat buffer exceeded cap; reconnecting"
                                    );
                                    return Ok(ResetOutcome::Dead);
                                }
                            }
                            if buffered.len() >= max_total_buffered {
                                warn!("reset sync total buffer exceeded cap; reconnecting");
                                return Ok(ResetOutcome::Dead);
                            }
                            buffered.push(live);
                        }
                        ClassifiedSse::Closed(reason) => {
                            return Ok(ResetOutcome::Closed(CloseOutcome::Reason(reason)));
                        }
                        ClassifiedSse::Pong | ClassifiedSse::Ready(_) => {}
                    },
                    Ok(Some(SseItem::Ignored)) => {}
                    Ok(None) => return Ok(ResetOutcome::Closed(CloseOutcome::UnexpectedEof)),
                    Err(e) => {
                        warn!(error = %e, "SSE stream error during reset sync");
                        return Ok(ResetOutcome::Closed(CloseOutcome::UnexpectedEof));
                    }
                },
                () = sleep_until(deadline) => {
                    warn!("reset sync timed out");
                    return Ok(ResetOutcome::Dead);
                }
            }
        };

        let page_cursor = page.cursor;
        *self.signals.sync.lock().expect("sync cursor") = Some(SyncCursor {
            instance_id: ready.lobby.instance_id.clone(),
            cursor: page_cursor,
        });
        self.signals.reset_pending.store(false, Ordering::SeqCst);
        self.socket.store(socket, Ordering::SeqCst);
        self.emit(ConnEvent::Event(LiveEvent::ReadyReset {
            ready: Box::new(ready),
            page,
        }))
        .await?;
        self.emit(ConnEvent::Phase(Phase::Connected)).await?;
        for live in buffered {
            if let LiveEvent::Chat(ref ev) = live
                && ev.cursor <= page_cursor
            {
                continue;
            }
            self.emit(ConnEvent::Event(live)).await?;
        }
        Ok(ResetOutcome::Done)
    }

    async fn flush_voice_leave(&mut self, conn_id: &ConnId, socket: u64) {
        let mut wants_leave = false;
        while let Ok(cmd) = self.cmds.try_recv() {
            if cmd.socket == socket && matches!(cmd.cmd, ConnCommand::VoiceLeave) {
                wants_leave = true;
            }
        }
        if !wants_leave {
            return;
        }
        let sent = timeout(CLOSE_BUDGET, self.api.leave_voice(conn_id)).await;
        match sent {
            Ok(Ok(())) => debug!("queued DELETE /voice sent before shutdown"),
            _ => debug!("queued DELETE /voice did not finish before shutdown"),
        }
    }

    async fn session(
        &mut self,
        reader: &mut SseReader,
        conn_id: ConnId,
        mut current_token: AccessToken,
        socket: u64,
        heartbeat_interval: Duration,
        stale_after: Duration,
    ) -> Result<SessionEnd, Gone> {
        let session_cancel = self.cancel.child_token();
        let conn_closed = Arc::new(Notify::new());
        let mut last_frame = Instant::now();
        let mut probe_deadline: Option<Instant> = None;
        let mut probe_queued = false;
        let mut next_hb = self.next_heartbeat_at(heartbeat_interval).await;
        let mut hb_flight: Option<BoxFuture<'static, Result<AccessToken, ApiError>>> = None;

        let mut pending_serial: VecDeque<QueuedSerial> = VecDeque::new();
        let mut serial_flight: Option<SerialFuture> = None;

        let end = loop {
            let probing = async {
                match probe_deadline {
                    Some(at) => sleep_until(at).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                biased;
                () = self.cancel.cancelled() => {
                    // Preserve any pending VoiceLeave so `flush_voice_leave` sees it.
                    let had_leave = pending_serial
                        .iter()
                        .any(|q| matches!(q.cmd, ConnCommand::VoiceLeave));
                    session_cancel.cancel();
                    if had_leave {
                        let _ = timeout(CLOSE_BUDGET, self.api.leave_voice(&conn_id)).await;
                    }
                    return Err(Gone);
                }
                () = conn_closed.notified() => {
                    info!("a REST command received 410 ConnectionClosed; reconnecting");
                    break SessionEnd::Closed {
                        outcome: CloseOutcome::UnexpectedEof,
                        token: current_token,
                    };
                }
                next = reader.next() => {
                    last_frame = Instant::now();
                    if probe_deadline.take().is_some() {
                        debug!("the resume probe was answered");
                    }
                    match next {
                        Ok(Some(SseItem::Event(ev))) => match sse::classify(ev) {
                            ClassifiedSse::Live(live) => {
                                if self.emit(ConnEvent::Event(live)).await.is_err() {
                                    session_cancel.cancel();
                                    return Err(Gone);
                                }
                            }
                            ClassifiedSse::Pong => {}
                            ClassifiedSse::Closed(reason) => {
                                info!(?reason, "server closed the SSE stream");
                                break SessionEnd::Closed {
                                    outcome: CloseOutcome::Reason(reason),
                                    token: current_token,
                                };
                            }
                            ClassifiedSse::Ready(_) => {
                                debug!("unexpected duplicate ready ignored");
                            }
                        },
                        Ok(Some(SseItem::Ignored)) => {}
                        Ok(None) => {
                            break SessionEnd::Closed {
                                outcome: CloseOutcome::UnexpectedEof,
                                token: current_token,
                            };
                        }
                        Err(SseReadError::Oversized) => {
                            warn!("SSE event exceeded size limit");
                            break SessionEnd::Closed {
                                outcome: CloseOutcome::UnexpectedEof,
                                token: current_token,
                            };
                        }
                        Err(SseReadError::Transport(e)) => {
                            warn!(error = %e, "SSE stream lost");
                            break SessionEnd::Closed {
                                outcome: CloseOutcome::UnexpectedEof,
                                token: current_token,
                            };
                        }
                    }
                }
                cmd = self.cmds.recv() => {
                    let Some(cmd) = cmd else {
                        session_cancel.cancel();
                        return Err(Gone);
                    };
                    if cmd.socket != socket {
                        debug!(socket = cmd.socket, "dropped command queued for earlier stream");
                        continue;
                    }
                    if cmd.cmd.is_bypass() {
                        spawn_bypass(
                            self.api.clone(),
                            conn_id.clone(),
                            cmd.id,
                            cmd.cmd,
                            self.events.clone(),
                            conn_closed.clone(),
                            session_cancel.clone(),
                        );
                    } else {
                        if let Some(superseded) = enqueue_coalesced(&mut pending_serial, cmd.id, cmd.cmd)
                            && self.emit(ConnEvent::CommandSuperseded(superseded)).await.is_err()
                        {
                            session_cancel.cancel();
                            return Err(Gone);
                        }
                        if serial_flight.is_none()
                            && let Some(next_cmd) = pending_serial.pop_front()
                        {
                            serial_flight = Some(start_serial(
                                self.api.clone(),
                                conn_id.clone(),
                                next_cmd,
                            ));
                        }
                    }
                }
                res = async { serial_flight.as_mut().expect("guarded").await }, if serial_flight.is_some() => {
                    serial_flight = None;
                    let (id, cmd, retried, result) = res;
                    if let Err(ref e) = result {
                        if e.kind == ApiKind::Server(ErrorCode::ConnectionClosed) {
                            info!("serial REST command got 410 ConnectionClosed; reconnecting");
                            pending_serial.clear();
                            break SessionEnd::Closed {
                                outcome: CloseOutcome::UnexpectedEof,
                                token: current_token,
                            };
                        }
                        if e.kind == ApiKind::Timeout
                            && !retried
                            && cmd.is_coalescing_setter()
                            && !pending_serial.iter().any(|q| q.cmd.same_setter_kind(&cmd))
                        {
                            warn!(?id, "state setter timed out; re-sending latest wanted value");
                            pending_serial.push_front(QueuedSerial {
                                id,
                                cmd,
                                retried: true,
                            });
                            if let Some(next_cmd) = pending_serial.pop_front() {
                                serial_flight = Some(start_serial(
                                    self.api.clone(),
                                    conn_id.clone(),
                                    next_cmd,
                                ));
                            }
                            continue;
                        }
                    }
                    if self.emit(ConnEvent::CommandResult { id, result }).await.is_err() {
                        session_cancel.cancel();
                        return Err(Gone);
                    }
                    if let Some(next_cmd) = pending_serial.pop_front() {
                        serial_flight = Some(start_serial(
                            self.api.clone(),
                            conn_id.clone(),
                            next_cmd,
                        ));
                    }
                }
                () = sleep_until(next_hb), if hb_flight.is_none() => {
                    let api = self.api.clone();
                    let cid = conn_id.clone();
                    hb_flight = Some(Box::pin(async move { api.heartbeat(&cid, REFRESH_LEAD).await }));
                }
                () = self.signals.probe.notified() => {
                    info!("the OS resumed or the network changed: probing via heartbeat");
                    probe_deadline = Some(Instant::now() + PROBE_TIMEOUT);
                    if hb_flight.is_none() {
                        let api = self.api.clone();
                        let cid = conn_id.clone();
                        hb_flight = Some(Box::pin(async move { api.heartbeat(&cid, REFRESH_LEAD).await }));
                    } else {
                        probe_queued = true;
                    }
                }
                hb_res = async { hb_flight.as_mut().expect("guarded").await }, if hb_flight.is_some() => {
                    hb_flight = None;
                    match hb_res {
                        Ok(used_token) => {
                            current_token = used_token;
                            if probe_queued {
                                probe_queued = false;
                                let api = self.api.clone();
                                let cid = conn_id.clone();
                                hb_flight = Some(Box::pin(async move { api.heartbeat(&cid, REFRESH_LEAD).await }));
                            } else {
                                next_hb = self.next_heartbeat_at(heartbeat_interval).await;
                            }
                        }
                        Err(e) if e.kind == ApiKind::Server(ErrorCode::ConnectionClosed) => {
                            info!("heartbeat received 410 ConnectionClosed; reconnecting");
                            break SessionEnd::Closed {
                                outcome: CloseOutcome::UnexpectedEof,
                                token: current_token,
                            };
                        }
                        Err(e) if e.kind == ApiKind::SessionExpired => {
                            info!("heartbeat refresh rejected: session expired");
                            break SessionEnd::NeedsAuth;
                        }
                        Err(e) => {
                            warn!(error = %e, "heartbeat failed");
                            probe_queued = false;
                            next_hb = Instant::now() + heartbeat_interval.min(REFRESH_RETRY);
                        }
                    }
                }
                () = sleep_until(last_frame + stale_after) => {
                    warn!(?stale_after, "no SSE frame from the server: connection is stale");
                    break SessionEnd::Dead;
                }
                () = probing => {
                    warn!("no SSE answer to the resume probe: connection is dead");
                    break SessionEnd::Dead;
                }
            }
        };
        session_cancel.cancel();
        Ok(end)
    }

    async fn next_heartbeat_at(&self, heartbeat_interval: Duration) -> Instant {
        let regular = Instant::now() + heartbeat_interval;
        let Some(expires) = self.api.access_expires_at().await else {
            return regular;
        };
        let remaining = Duration::from_millis(
            u64::try_from(expires.0.saturating_sub(lobby_protocol::UnixMs::now().0)).unwrap_or(0),
        );
        let until_refresh = remaining
            .saturating_sub(REFRESH_LEAD)
            .max(Duration::from_secs(5));
        regular.min(Instant::now() + until_refresh)
    }
}

enum ReadyWait {
    Ready(Box<lobby_protocol::generated::Ready>),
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

fn enqueue_coalesced(
    queue: &mut VecDeque<QueuedSerial>,
    id: CmdId,
    cmd: ConnCommand,
) -> Option<CmdId> {
    if cmd.is_coalescing_setter()
        && let Some(existing) = queue.iter_mut().find(|q| q.cmd.same_setter_kind(&cmd))
    {
        let old_id = existing.id;
        existing.id = id;
        existing.retried = false;
        match (&mut existing.cmd, cmd) {
            (ConnCommand::ScreenShareUpdate(old_u), ConnCommand::ScreenShareUpdate(new_u)) => {
                if new_u.audio.is_some() {
                    old_u.audio = new_u.audio;
                }
                if new_u.drawing.is_some() {
                    old_u.drawing = new_u.drawing;
                }
                if new_u.source.is_some() {
                    old_u.source = new_u.source;
                }
            }
            (slot, new_cmd) => *slot = new_cmd,
        }
        return Some(old_id);
    }
    queue.push_back(QueuedSerial {
        id,
        cmd,
        retried: false,
    });
    None
}

fn start_serial(api: Arc<ApiClient>, conn_id: ConnId, queued: QueuedSerial) -> SerialFuture {
    let QueuedSerial { id, cmd, retried } = queued;
    Box::pin(async move {
        let result = run_command(&api, &conn_id, &cmd).await;
        (id, cmd, retried, result)
    })
}

fn spawn_bypass(
    api: Arc<ApiClient>,
    conn_id: ConnId,
    id: CmdId,
    cmd: ConnCommand,
    events: mpsc::Sender<SessionEvent>,
    conn_closed: Arc<Notify>,
    cancel: CancellationToken,
) {
    let send_result = !matches!(cmd, ConnCommand::Typing);
    tokio::spawn(async move {
        let res = tokio::select! {
            biased;
            () = cancel.cancelled() => return,
            r = run_command(&api, &conn_id, &cmd) => r,
        };
        if let Err(ref e) = res
            && e.kind == ApiKind::Server(ErrorCode::ConnectionClosed)
        {
            conn_closed.notify_one();
            return;
        }
        if send_result {
            let _ = events
                .send(SessionEvent::Conn(ConnEvent::CommandResult {
                    id,
                    result: res,
                }))
                .await;
        }
    });
}

async fn run_command(
    api: &ApiClient,
    conn_id: &ConnId,
    cmd: &ConnCommand,
) -> Result<CommandOk, ApiError> {
    match cmd {
        ConnCommand::MessageSend(body) => {
            let msg = api.send_message_rest(body).await?;
            Ok(CommandOk::Message(Box::new(msg)))
        }
        ConnCommand::MessageEdit {
            message_id,
            content,
        } => {
            api.edit_message(*message_id, content.clone()).await?;
            Ok(CommandOk::Empty)
        }
        ConnCommand::MessageDelete { message_id } => {
            api.delete_message(*message_id).await?;
            Ok(CommandOk::Empty)
        }
        ConnCommand::ReactionSet {
            message_id,
            emoji,
            active,
        } => {
            api.set_reaction(*message_id, emoji.clone(), *active)
                .await?;
            Ok(CommandOk::Empty)
        }
        ConnCommand::Typing => {
            api.send_typing(conn_id).await?;
            Ok(CommandOk::Empty)
        }
        ConnCommand::RtcAnswer(body) => {
            api.send_voice_answer(conn_id, body).await?;
            Ok(CommandOk::Empty)
        }
        ConnCommand::PresenceSet(presence) => {
            api.set_presence(conn_id, *presence).await?;
            Ok(CommandOk::Empty)
        }
        ConnCommand::VoiceJoin(flags) => {
            let joined = api.join_voice(conn_id, *flags).await?;
            Ok(CommandOk::VoiceJoined(joined))
        }
        ConnCommand::VoiceLeave => {
            api.leave_voice(conn_id).await?;
            Ok(CommandOk::Empty)
        }
        ConnCommand::VoiceStateSet(flags) => {
            let confirmed = api.set_voice_flags(conn_id, *flags).await?;
            Ok(CommandOk::VoiceFlags(confirmed))
        }
        ConnCommand::RtcRestart(body) => {
            api.restart_voice(conn_id, body).await?;
            Ok(CommandOk::Empty)
        }
        ConnCommand::ScreenShareStart(body) => {
            api.start_screen_share(conn_id, body).await?;
            Ok(CommandOk::Empty)
        }
        ConnCommand::ScreenShareUpdate(body) => {
            api.update_screen_share(conn_id, body).await?;
            Ok(CommandOk::Empty)
        }
        ConnCommand::ScreenShareStop => {
            api.stop_screen_share(conn_id).await?;
            Ok(CommandOk::Empty)
        }
        ConnCommand::ScreenShareWatch(body) => {
            api.watch_screen_share(conn_id, body).await?;
            Ok(CommandOk::Empty)
        }
        ConnCommand::ScreenShareUnwatch => {
            api.unwatch_screen_share(conn_id).await?;
            Ok(CommandOk::Empty)
        }
    }
}
