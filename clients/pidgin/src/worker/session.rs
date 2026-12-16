//! Active SSE session loop, dedicated stream reader thread, and command dispatch.

use std::{
    io::BufReader,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use super::{
    DisconnectKind, SseOutcome, ThreadCounterGuard, UiEvent, Worker, WorkerCmd, auth::SessionAuth,
};
use crate::{
    format::{escape_html, markdown_to_html, render_message_html},
    protocol::{
        ChatEventKind, HttpError, Member, MessagePage, PROTOCOL_VERSION, PresenceSetRequest,
        RawSseFrame, ReadStep, ReadyEvent, ReadySync, SYNC_DELTA_MAX, SendMessageRequest, SseEvent,
        SseParser, map_ureq_err, next_nonce, percent_encode_segment,
    },
};

/// Read timeout for the SSE socket: long enough for real WAN TLS handshakes and initial server
/// snapshots, short enough that a detached reader exits cleanly before plugin unload.
const SSE_READ_TIMEOUT: Duration = Duration::from_secs(5);
const LOOP_POLL_INTERVAL: Duration = Duration::from_millis(50);

enum StreamMsg {
    Frame(RawSseFrame),
    Closed,
}

struct SseReaderGuard {
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl SseReaderGuard {
    fn spawn(
        resp: ureq::Response,
        parent_stop: Arc<AtomicBool>,
    ) -> (Self, mpsc::Receiver<StreamMsg>) {
        let local_stop = Arc::new(AtomicBool::new(false));
        let stop_bg = local_stop.clone();
        let (tx, rx) = mpsc::channel();
        let join = thread::Builder::new()
            .name("lobby-pidgin-sse".to_owned())
            .spawn(move || {
                let _guard = ThreadCounterGuard::enter();
                let mut reader = BufReader::new(resp.into_reader());
                let mut parser = SseParser::default();
                while !stop_bg.load(Ordering::SeqCst) && !parent_stop.load(Ordering::SeqCst) {
                    match parser.read_next(&mut reader) {
                        Ok(ReadStep::Frame(frame)) => {
                            if tx.send(StreamMsg::Frame(frame)).is_err() {
                                return;
                            }
                        }
                        Ok(ReadStep::TimedOut) => continue,
                        Ok(ReadStep::Eof) | Err(_) => {
                            let _ = tx.send(StreamMsg::Closed);
                            return;
                        }
                    }
                }
            })
            .expect("spawn lobby sse reader thread");
        (
            Self {
                stop: local_stop,
                join: Some(join),
            },
            rx,
        )
    }
}

impl Drop for SseReaderGuard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.join.take() {
            // Join promptly if already finished; otherwise `LIVE_THREADS` tracks exit on timeout.
            let deadline = Instant::now() + Duration::from_millis(250);
            while !handle.is_finished() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(10));
            }
            if handle.is_finished() {
                let _ = handle.join();
            }
        }
    }
}

impl Worker {
    pub(super) fn run_sse_session(&mut self) -> SseOutcome {
        let sse_agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(10))
            .timeout_read(SSE_READ_TIMEOUT)
            .timeout_write(Duration::from_secs(10))
            .build();

        let events_url = format!(
            "{}/api/v1/events?presence={}",
            self.auth.origin, self.presence
        );
        let last_id_clone = self.last_event_id.clone();
        let resp = match self.auth.authed_request(|_, token| {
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
            Err(HttpError::Status { status: 401, .. }) => return SseOutcome::ReauthNeeded,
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
            Err(err) => {
                if let HttpError::Status {
                    status: 403,
                    ref message,
                    ..
                } = err
                {
                    (self.sink)(UiEvent::StatusText(format!("Access refused: {message}")));
                }
                return SseOutcome::Reconnect {
                    immediate: false,
                    retry_after_ms: None,
                };
            }
        };

        let (_reader_guard, sse_rx) = SseReaderGuard::spawn(resp, self.stop.clone());

        let ready = match self.wait_for_ready(&sse_rx) {
            Ok(r) => r,
            Err(outcome) => return outcome,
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

        self.backoff_secs = 1;
        let conn_id = ready.conn_id.clone();
        let instance_id = ready.lobby.instance_id.clone();
        if self.last_instance_id != instance_id {
            self.last_instance_id = instance_id.clone();
            self.last_event_id = None;
            self.last_cursor = 0;
            self.seen_msg_ids.clear();
        }
        let hb_interval = Duration::from_millis(u64::from(ready.heartbeat_ms.max(500)));
        let hb_timeout = hb_interval.saturating_mul(5) / 2;

        self.apply_ready_snapshot(&ready);

        let is_reset = matches!(ready.sync, ReadySync::Reset);
        let delta_through = match ready.sync {
            ReadySync::Reset => match self.finish_reset(&instance_id, &sse_rx) {
                Ok(cursor) => cursor,
                Err(outcome) => return outcome,
            },
            ReadySync::Delta { through } => through,
        };

        let mut last_hb_sent = Instant::now();
        let mut last_pong = Instant::now();

        loop {
            if self.stop.load(Ordering::SeqCst) {
                return SseOutcome::Stopped;
            }

            if let Some(outcome) = self.flush_pending_and_commands(&conn_id) {
                return outcome;
            }

            if last_hb_sent.elapsed() >= hb_interval {
                last_hb_sent = Instant::now();
                if let Some(outcome) = self.send_heartbeat(&conn_id) {
                    return outcome;
                }
            }

            if last_pong.elapsed() > hb_timeout {
                return SseOutcome::Reconnect {
                    immediate: false,
                    retry_after_ms: None,
                };
            }

            match sse_rx.recv_timeout(LOOP_POLL_INTERVAL) {
                Ok(StreamMsg::Frame(frame)) => {
                    if let Some(outcome) =
                        self.handle_sse_frame(&frame, is_reset, delta_through, &mut last_pong)
                    {
                        return outcome;
                    }
                }
                Ok(StreamMsg::Closed) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return SseOutcome::Reconnect {
                        immediate: false,
                        retry_after_ms: None,
                    };
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }

    fn wait_for_ready(
        &mut self,
        sse_rx: &mpsc::Receiver<StreamMsg>,
    ) -> Result<Box<ReadyEvent>, SseOutcome> {
        let ready_deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if self.stop.load(Ordering::SeqCst) {
                return Err(SseOutcome::Stopped);
            }
            if Instant::now() >= ready_deadline {
                return Err(SseOutcome::Reconnect {
                    immediate: false,
                    retry_after_ms: None,
                });
            }
            match sse_rx.recv_timeout(LOOP_POLL_INTERVAL) {
                Ok(StreamMsg::Frame(frame)) => match SseEvent::decode(&frame) {
                    Ok(SseEvent::Ready(r)) => return Ok(r),
                    Ok(SseEvent::Closed(c)) => return Err(handle_closed(&c.reason, &self.auth)),
                    Ok(_) => continue,
                    Err(_) => {
                        return Err(SseOutcome::Reconnect {
                            immediate: false,
                            retry_after_ms: None,
                        });
                    }
                },
                Ok(StreamMsg::Closed) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(SseOutcome::Reconnect {
                        immediate: false,
                        retry_after_ms: None,
                    });
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
            }
        }
    }

    fn apply_ready_snapshot(&mut self, ready: &ReadyEvent) {
        self.me_id = ready.me.clone();
        self.lobby_name = ready.lobby.name.clone();
        self.known_members.clear();
        self.me_username.clear();
        for m in &ready.members {
            self.known_members.insert(m.id.clone(), m.clone());
            if m.id == self.me_id {
                self.me_username = m.username.clone();
            }
        }
        (self.sink)(UiEvent::Connected {
            lobby_name: self.lobby_name.clone(),
            me_id: self.me_id.clone(),
            me_username: self.me_username.clone(),
            members: ready.members.clone(),
        });
    }

    /// Runs the normative `ReadySync::Reset` protocol: clears local resume cursor, fetches the
    /// latest history page while the reader thread buffers live frames concurrently, applies the
    /// page, and drains buffered frames with `cursor > page.cursor` up to `SYNC_DELTA_MAX`.
    fn finish_reset(
        &mut self,
        instance_id: &str,
        sse_rx: &mpsc::Receiver<StreamMsg>,
    ) -> Result<u64, SseOutcome> {
        self.last_event_id = None;
        self.last_cursor = 0;

        let page = match fetch_history_page(&self.auth) {
            Ok(page) => page,
            Err(HttpError::Status { status: 401, .. }) => return Err(SseOutcome::ReauthNeeded),
            Err(HttpError::Status {
                status: 429,
                retry_after_ms,
                ..
            }) => {
                return Err(SseOutcome::Reconnect {
                    immediate: false,
                    retry_after_ms,
                });
            }
            Err(_) => {
                return Err(SseOutcome::Reconnect {
                    immediate: false,
                    retry_after_ms: None,
                });
            }
        };

        for msg in &page.messages {
            if self.record_seen_msg(msg.id) {
                (self.sink)(UiEvent::ChatMessage {
                    who: msg.author.username.clone(),
                    html: render_message_html(&self.auth.origin, msg),
                    timestamp_secs: msg.created_at / 1000,
                    is_self: msg.author.id == self.me_id,
                    delayed: true,
                });
            }
        }
        self.last_cursor = page.cursor;
        self.last_event_id = Some(format!("{instance_id}:{}", page.cursor));

        // Drain frames buffered while GET /messages was in flight, enforcing SYNC_DELTA_MAX.
        let mut buffered_chat = 0usize;
        let mut dummy_pong = Instant::now();
        while let Ok(msg) = sse_rx.try_recv() {
            match msg {
                StreamMsg::Closed => {
                    return Err(SseOutcome::Reconnect {
                        immediate: false,
                        retry_after_ms: None,
                    });
                }
                StreamMsg::Frame(frame) => {
                    if frame.event == "chat" {
                        buffered_chat += 1;
                        if buffered_chat > SYNC_DELTA_MAX {
                            return Err(SseOutcome::Reconnect {
                                immediate: true,
                                retry_after_ms: None,
                            });
                        }
                    }
                    if let Some(outcome) =
                        self.handle_sse_frame(&frame, true, page.cursor, &mut dummy_pong)
                    {
                        return Err(outcome);
                    }
                }
            }
        }

        Ok(page.cursor)
    }

    fn flush_pending_and_commands(&mut self, conn_id: &str) -> Option<SseOutcome> {
        while let Some(content) = self.pending_sends.pop_front() {
            if let Some(outcome) = self.send_chat_message(content) {
                return Some(outcome);
            }
        }
        while let Ok(cmd) = self.cmd_rx.try_recv() {
            match cmd {
                WorkerCmd::SendMessage(content) => {
                    if let Some(outcome) = self.send_chat_message(content) {
                        return Some(outcome);
                    }
                }
                WorkerCmd::SetPresence(new_presence) => {
                    self.presence = new_presence.clone();
                    let url = format!(
                        "{}/api/v1/connections/{}/presence",
                        self.auth.origin,
                        percent_encode_segment(conn_id)
                    );
                    let res = self.auth.authed_request(|agent, token| {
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
                            return Some(SseOutcome::Reconnect {
                                immediate: true,
                                retry_after_ms: None,
                            });
                        }
                        Err(HttpError::Status { status: 401, .. }) => {
                            return Some(SseOutcome::ReauthNeeded);
                        }
                        Err(_) => {}
                    }
                }
                WorkerCmd::RejoinChat => {
                    let members: Vec<Member> = self.known_members.values().cloned().collect();
                    (self.sink)(UiEvent::Connected {
                        lobby_name: self.lobby_name.clone(),
                        me_id: self.me_id.clone(),
                        me_username: self.me_username.clone(),
                        members,
                    });
                }
                WorkerCmd::SubmitMagicCode(_) | WorkerCmd::SubmitUsername(_) => {}
            }
        }
        None
    }

    fn send_heartbeat(&self, conn_id: &str) -> Option<SseOutcome> {
        let hb_url = format!(
            "{}/api/v1/connections/{}/heartbeat",
            self.auth.origin,
            percent_encode_segment(conn_id)
        );
        match self.auth.authed_request(|agent, token| {
            agent
                .post(&hb_url)
                .set("Authorization", &format!("Bearer {token}"))
                .call()
                .map(|_| ())
                .map_err(map_ureq_err)
        }) {
            Ok(()) => None,
            Err(HttpError::Status { status: 410, .. }) => Some(SseOutcome::Reconnect {
                immediate: true,
                retry_after_ms: None,
            }),
            Err(HttpError::Status { status: 401, .. }) => Some(SseOutcome::ReauthNeeded),
            Err(_) => None,
        }
    }

    fn handle_sse_frame(
        &mut self,
        frame: &RawSseFrame,
        is_reset: bool,
        delta_through: u64,
        last_pong: &mut Instant,
    ) -> Option<SseOutcome> {
        let Ok(ev) = SseEvent::decode(frame) else {
            return None;
        };
        match ev {
            SseEvent::Pong => {
                *last_pong = Instant::now();
            }
            SseEvent::Chat(seq) => {
                // Skip events already covered by the Reset history page and only advance the
                // resume cursor monotonically so Last-Event-ID can never roll backwards.
                if is_reset && seq.cursor <= delta_through {
                    return None;
                }
                if seq.cursor > self.last_cursor {
                    self.last_cursor = seq.cursor;
                    if let Some(id) = &frame.id {
                        self.last_event_id = Some(id.clone());
                    }
                }
                let delayed = !is_reset && seq.cursor <= delta_through;
                match seq.event {
                    ChatEventKind::Created { message } => {
                        if self.record_seen_msg(message.id) {
                            (self.sink)(UiEvent::ChatMessage {
                                who: message.author.username.clone(),
                                html: render_message_html(&self.auth.origin, &message),
                                timestamp_secs: message.created_at / 1000,
                                is_self: message.author.id == self.me_id,
                                delayed,
                            });
                        }
                    }
                    ChatEventKind::Edited {
                        message_id,
                        content,
                        ..
                    } => {
                        (self.sink)(UiEvent::SystemNotice {
                            html: format!(
                                "Message #{message_id} edited: {}",
                                markdown_to_html(&content)
                            ),
                        });
                    }
                    ChatEventKind::Deleted { message_id } => {
                        (self.sink)(UiEvent::SystemNotice {
                            html: format!("Message #{message_id} was deleted."),
                        });
                    }
                    ChatEventKind::ReactionSet {
                        message_id,
                        user_id,
                        emoji,
                        active,
                    } => {
                        let who = self
                            .known_members
                            .get(&user_id)
                            .map(|m| m.username.clone())
                            .unwrap_or(user_id);
                        let verb = if active {
                            "reacted"
                        } else {
                            "removed reaction"
                        };
                        (self.sink)(UiEvent::SystemNotice {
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
                if u.member.id == self.me_id {
                    self.me_username = u.member.username.clone();
                }
                self.known_members
                    .insert(u.member.id.clone(), u.member.clone());
                (self.sink)(UiEvent::MemberUpsert(u.member));
            }
            SseEvent::MemberRemoved(r) => {
                self.known_members.remove(&r.user_id);
                (self.sink)(UiEvent::MemberRemoved { user_id: r.user_id });
            }
            SseEvent::LobbyUpdate(u) => {
                self.lobby_name = u.lobby.name.clone();
                (self.sink)(UiEvent::LobbyRenamed(u.lobby.name));
            }
            SseEvent::Closed(c) => return Some(handle_closed(&c.reason, &self.auth)),
            SseEvent::Ready(_) | SseEvent::Unknown => {}
        }
        None
    }

    fn send_chat_message(&mut self, content: String) -> Option<SseOutcome> {
        let body = SendMessageRequest {
            nonce: next_nonce(),
            content,
            attachment_ids: Vec::new(),
        };
        let url = format!("{}/api/v1/messages", self.auth.origin);
        let mut attempt = 0;
        loop {
            let res = self.auth.authed_request(|agent, token| {
                agent
                    .post(&url)
                    .set("Authorization", &format!("Bearer {token}"))
                    .send_json(&body)
                    .map(|_| ())
                    .map_err(map_ureq_err)
            });
            match res {
                Ok(()) => return None,
                Err(HttpError::Status { status: 401, .. }) => {
                    return Some(SseOutcome::ReauthNeeded);
                }
                Err(HttpError::Status {
                    status: 429,
                    retry_after_ms,
                    ..
                }) if attempt == 0 => {
                    attempt += 1;
                    let wait =
                        Duration::from_millis(retry_after_ms.unwrap_or(1_500).clamp(250, 15_000));
                    if !self.sleep_cancelable(wait, true) {
                        return Some(SseOutcome::Stopped);
                    }
                }
                Err(err) => {
                    (self.sink)(UiEvent::SystemNotice {
                        html: format!("Failed to send message: {}", escape_html(&err.to_string())),
                    });
                    return None;
                }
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
