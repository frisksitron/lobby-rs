//! Connection-scoped REST command dispatch (serial coalescing lane + bypass lane) and unified
//! heartbeat + live re-auth driver shared across reset sync and live sessions.

use std::{collections::VecDeque, sync::Arc, time::Duration};

use futures_util::future::BoxFuture;
use lobby_protocol::{AccessToken, ConnId, ErrorCode};
use tokio::{
    sync::{Notify, mpsc},
    time::Instant,
};
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

use super::{CmdId, CommandOk, ConnCommand, ConnEvent, REFRESH_LEAD, REFRESH_RETRY};
use crate::{
    api::{ApiClient, ApiError, ApiKind},
    session::SessionEvent,
};

pub(super) struct QueuedSerial {
    pub(super) id: CmdId,
    pub(super) cmd: ConnCommand,
    pub(super) retried: bool,
}

pub(super) type SerialResult = (CmdId, ConnCommand, bool, Result<CommandOk, ApiError>);
pub(super) type SerialFuture = BoxFuture<'static, SerialResult>;

pub(super) enum HeartbeatOutcome {
    Continue(Option<AccessToken>),
    ConnectionClosed,
    SessionExpired,
}

/// Drives periodic `POST /connections/{connId}/heartbeat` + resume probes without overlapping
/// requests. Shared by `finish_reset` and `session`.
pub(super) struct HeartbeatDriver {
    api: Arc<ApiClient>,
    conn_id: ConnId,
    interval: Duration,
    next_at: Instant,
    flight: Option<BoxFuture<'static, Result<AccessToken, ApiError>>>,
    probe_queued: bool,
}

impl HeartbeatDriver {
    pub(super) fn new(
        api: Arc<ApiClient>,
        conn_id: ConnId,
        interval: Duration,
        first_at: Instant,
    ) -> Self {
        Self {
            api,
            conn_id,
            interval,
            next_at: first_at,
            flight: None,
            probe_queued: false,
        }
    }

    pub(super) fn is_in_flight(&self) -> bool {
        self.flight.is_some()
    }

    pub(super) fn next_at(&self) -> Instant {
        self.next_at
    }

    pub(super) fn start(&mut self) {
        let api = self.api.clone();
        let cid = self.conn_id.clone();
        self.flight = Some(Box::pin(
            async move { api.heartbeat(&cid, REFRESH_LEAD).await },
        ));
    }

    pub(super) fn request_probe(&mut self) {
        if self.flight.is_none() {
            self.start();
        } else {
            self.probe_queued = true;
        }
    }

    /// Cancellation-safe: polls the in-flight future in place and clears it only on completion.
    pub(super) async fn await_flight(&mut self) -> Result<AccessToken, ApiError> {
        let res = self.flight.as_mut().expect("guarded by is_in_flight").await;
        self.flight = None;
        res
    }

    pub(super) async fn handle_result(
        &mut self,
        res: Result<AccessToken, ApiError>,
        refresh_aware: bool,
    ) -> HeartbeatOutcome {
        match res {
            Ok(used_token) => {
                if self.probe_queued {
                    self.probe_queued = false;
                    self.start();
                } else {
                    self.next_at = if refresh_aware {
                        next_heartbeat_at(&self.api, self.interval).await
                    } else {
                        Instant::now() + self.interval
                    };
                }
                HeartbeatOutcome::Continue(Some(used_token))
            }
            Err(e) if e.kind == ApiKind::Server(ErrorCode::ConnectionClosed) => {
                info!("heartbeat received 410 ConnectionClosed; reconnecting");
                HeartbeatOutcome::ConnectionClosed
            }
            Err(e) if e.kind == ApiKind::SessionExpired => {
                info!("heartbeat refresh rejected: session expired");
                HeartbeatOutcome::SessionExpired
            }
            Err(e) => {
                warn!(error = %e, "heartbeat failed");
                self.probe_queued = false;
                self.next_at = Instant::now() + self.interval.min(REFRESH_RETRY);
                HeartbeatOutcome::Continue(None)
            }
        }
    }
}

pub(super) async fn next_heartbeat_at(api: &ApiClient, heartbeat_interval: Duration) -> Instant {
    let regular = Instant::now() + heartbeat_interval;
    let Some(expires) = api.access_expires_at().await else {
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

pub(super) fn enqueue_coalesced(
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

pub(super) fn start_serial(
    api: Arc<ApiClient>,
    conn_id: ConnId,
    queued: QueuedSerial,
) -> SerialFuture {
    let QueuedSerial { id, cmd, retried } = queued;
    Box::pin(async move {
        let result = run_command(&api, &conn_id, &cmd).await;
        (id, cmd, retried, result)
    })
}

pub(super) fn spawn_bypass(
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
