//! Live SSE session loop and normative `reset` sync handshake for [`super::Actor`].

use std::{
    collections::VecDeque,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use lobby_protocol::{AccessToken, ConnId, ErrorCode, SyncCursor, limits};
use tokio::{
    sync::Notify,
    time::{Instant, sleep_until, timeout},
};
use tracing::{debug, info, warn};

use super::{
    Actor, CLOSE_BUDGET, ConnCommand, ConnEvent, Gone, LiveEvent, PROBE_TIMEOUT, Phase,
    ReadySnapshot, ResetOutcome, SessionEnd,
    commands::{
        HeartbeatDriver, HeartbeatOutcome, QueuedSerial, SerialFuture, enqueue_coalesced,
        next_heartbeat_at, spawn_bypass, start_serial,
    },
    redial::CloseOutcome,
    sse::{self, ClassifiedSse, SseItem, SseReadError, SseReader},
};
use crate::api::{ApiKind, Page};

impl Actor {
    /// Normative `reset` sequence: fetch `GET /api/v1/messages` concurrently while reading SSE and
    /// buffering incoming live events (capping buffered `chat` events at `SYNC_DELTA_MAX = 500`),
    /// then emit `ReadyReset` + `Phase::Connected` + buffered events with `cursor > page.cursor`.
    pub(super) async fn finish_reset(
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
        let mut hb = HeartbeatDriver::new(
            self.api.clone(),
            conn_id.clone(),
            heartbeat_interval,
            Instant::now() + heartbeat_interval,
        );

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
                () = sleep_until(hb.next_at()), if !hb.is_in_flight() => {
                    hb.start();
                }
                hb_res = hb.await_flight(), if hb.is_in_flight() => {
                    match hb.handle_result(hb_res, false).await {
                        HeartbeatOutcome::Continue(_) => {}
                        HeartbeatOutcome::SessionExpired => return Ok(ResetOutcome::NeedsAuth),
                        HeartbeatOutcome::ConnectionClosed => {
                            return Ok(ResetOutcome::Closed(CloseOutcome::UnexpectedEof));
                        }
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

        let page_cursor = page.cursor.get();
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
                && ev.cursor.get() <= page_cursor
            {
                continue;
            }
            self.emit(ConnEvent::Event(live)).await?;
        }
        Ok(ResetOutcome::Done)
    }

    /// Drains any replayed `chat` events promised by `ReadySync::Delta { through }` before
    /// emitting `Phase::Connected`, so callers observing `Connected` already see everything the
    /// Lobby replayed up to `through`.
    pub(super) async fn finish_delta(
        &mut self,
        reader: &mut SseReader,
        conn_id: &ConnId,
        ready: ReadySnapshot,
        range: (u64, u64),
        socket: u64,
        timing: (Duration, Duration),
    ) -> Result<ResetOutcome, Gone> {
        let (sent_cursor, through) = range;
        let (heartbeat_interval, stale_after) = timing;
        let mut buffered: Vec<LiveEvent> = Vec::new();
        let mut highest_cursor = sent_cursor;
        if through > sent_cursor {
            let max_total_buffered = limits::SYNC_DELTA_MAX * 4;
            let deadline = Instant::now() + stale_after.max(Duration::from_secs(30));
            let mut hb = HeartbeatDriver::new(
                self.api.clone(),
                conn_id.clone(),
                heartbeat_interval,
                Instant::now() + heartbeat_interval,
            );
            while highest_cursor < through {
                tokio::select! {
                    biased;
                    () = self.cancel.cancelled() => return Err(Gone),
                    () = sleep_until(hb.next_at()), if !hb.is_in_flight() => {
                        hb.start();
                    }
                    hb_res = hb.await_flight(), if hb.is_in_flight() => {
                        match hb.handle_result(hb_res, false).await {
                            HeartbeatOutcome::Continue(_) => {}
                            HeartbeatOutcome::SessionExpired => return Ok(ResetOutcome::NeedsAuth),
                            HeartbeatOutcome::ConnectionClosed => {
                                return Ok(ResetOutcome::Closed(CloseOutcome::UnexpectedEof));
                            }
                        }
                    }
                    next = reader.next() => match next {
                        Ok(Some(SseItem::Event(ev))) => match sse::classify(ev) {
                            ClassifiedSse::Live(live) => {
                                if let LiveEvent::Chat(ref chat) = live {
                                    highest_cursor = highest_cursor.max(chat.cursor.get());
                                }
                                if buffered.len() >= max_total_buffered {
                                    warn!("delta replay buffer exceeded cap; reconnecting");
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
                            warn!(error = %e, "SSE stream error during delta replay");
                            return Ok(ResetOutcome::Closed(CloseOutcome::UnexpectedEof));
                        }
                    },
                    () = sleep_until(deadline) => {
                        warn!(through, highest_cursor, "delta replay timed out");
                        return Ok(ResetOutcome::Dead);
                    }
                }
            }
        }

        if highest_cursor > sent_cursor {
            *self.signals.sync.lock().expect("sync cursor") = Some(SyncCursor {
                instance_id: ready.lobby.instance_id.clone(),
                cursor: highest_cursor,
            });
        }
        self.signals.reset_pending.store(false, Ordering::SeqCst);
        self.socket.store(socket, Ordering::SeqCst);
        self.emit(ConnEvent::Event(LiveEvent::ReadyDelta {
            ready: Box::new(ready),
            through,
        }))
        .await?;
        for live in buffered {
            self.emit(ConnEvent::Event(live)).await?;
        }
        self.emit(ConnEvent::Phase(Phase::Connected)).await?;
        Ok(ResetOutcome::Done)
    }

    /// Flushes a queued `DELETE /voice` once on shutdown (checking both any in-session pending
    /// queue and the command channel) within a single [`CLOSE_BUDGET`].
    async fn flush_voice_leave(&mut self, conn_id: &ConnId, socket: u64, already_queued: bool) {
        let mut wants_leave = already_queued;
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

    pub(super) async fn session(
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
        let first_hb = next_heartbeat_at(&self.api, heartbeat_interval).await;
        let mut hb = HeartbeatDriver::new(
            self.api.clone(),
            conn_id.clone(),
            heartbeat_interval,
            first_hb,
        );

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
                    let had_leave = pending_serial
                        .iter()
                        .any(|q| matches!(q.cmd, ConnCommand::VoiceLeave));
                    session_cancel.cancel();
                    self.flush_voice_leave(&conn_id, socket, had_leave).await;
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
                () = sleep_until(hb.next_at()), if !hb.is_in_flight() => {
                    hb.start();
                }
                () = self.signals.probe.notified() => {
                    info!("the OS resumed or the network changed: probing via heartbeat");
                    probe_deadline = Some(Instant::now() + PROBE_TIMEOUT);
                    hb.request_probe();
                }
                hb_res = hb.await_flight(), if hb.is_in_flight() => {
                    match hb.handle_result(hb_res, true).await {
                        HeartbeatOutcome::Continue(Some(used_token)) => {
                            current_token = used_token;
                        }
                        HeartbeatOutcome::Continue(None) => {}
                        HeartbeatOutcome::ConnectionClosed => {
                            break SessionEnd::Closed {
                                outcome: CloseOutcome::UnexpectedEof,
                                token: current_token,
                            };
                        }
                        HeartbeatOutcome::SessionExpired => {
                            break SessionEnd::NeedsAuth;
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
}
