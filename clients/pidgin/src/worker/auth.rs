//! Magic Code sign-in, Ask to Join polling, and single-flight atomic token refresh.

use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use super::{DisconnectKind, MAX_RETRY_AFTER_MS, UiEvent, UiSink, WorkerCmd, wait_for_cmd};
use crate::{
    protocol::{
        HttpError, JoinOutcome, JoinRequest, JoinStatus, JoinStatusRequest, LobbyInfo,
        MagicCodeRequest, MagicCodeRequested, MagicCodeVerify, RefreshRequest, SessionTokens,
        VerifyOutcome, map_ureq_err, now_unix_ms,
    },
    tokens::TokenStore,
};

const REFRESH_LEAD_MS: i64 = 90_000;
const JOIN_POLL_INTERVAL: Duration = Duration::from_secs(5);

/// Shared session state so token refresh is single-flight and atomic persist-before-use holds
/// across both SSE and command requests.
pub(super) struct SessionAuth {
    pub(super) origin: String,
    token_key: String,
    store: TokenStore,
    pub(super) agent: ureq::Agent,
    tokens: Mutex<Option<SessionTokens>>,
}

impl SessionAuth {
    pub(super) fn new(origin: String, email: &str, store: TokenStore) -> Self {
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

    pub(super) fn set_tokens(&self, tokens: SessionTokens) -> Result<(), String> {
        let mut guard = self.tokens.lock().unwrap_or_else(|e| e.into_inner());
        self.store
            .save(&self.token_key, &tokens)
            .map_err(|e| format!("Could not persist Lobby tokens: {e}"))?;
        *guard = Some(tokens);
        Ok(())
    }

    pub(super) fn clear_tokens(&self) {
        let mut guard = self.tokens.lock().unwrap_or_else(|e| e.into_inner());
        *guard = None;
        let _ = self.store.clear(&self.token_key);
    }

    pub(super) fn has_tokens(&self) -> bool {
        self.tokens
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    /// Returns a usable access token, refreshing proactively within `REFRESH_LEAD_MS` of expiry.
    pub(super) fn access_token(&self) -> Result<String, HttpError> {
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
    pub(super) fn force_refresh(&self, stale: &str) -> Result<String, HttpError> {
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
    pub(super) fn force_refresh_now(&self) -> Result<String, HttpError> {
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

    /// Executes an authenticated request, refreshing once on `401`. Only returns `401` if refresh
    /// itself failed or the refreshed token was also rejected.
    pub(super) fn authed_request<T, F>(&self, make: F) -> Result<T, HttpError>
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

pub(super) fn fetch_lobby_info(agent: &ureq::Agent, origin: &str) -> Result<LobbyInfo, HttpError> {
    let url = format!("{origin}/api/v1/lobby");
    let resp = agent.get(&url).call().map_err(map_ureq_err)?;
    resp.into_json()
        .map_err(|e| HttpError::Decode(format!("Invalid /api/v1/lobby response: {e}")))
}

pub(super) fn magic_code_sign_in(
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
        let Some(code) = wait_for_cmd(stop, cmd_rx, |cmd| match cmd {
            WorkerCmd::SubmitMagicCode(code) => Some(code),
            _ => None,
        }) else {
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
        let Some(username) = wait_for_cmd(stop, cmd_rx, |cmd| match cmd {
            WorkerCmd::SubmitUsername(name) => Some(name),
            _ => None,
        }) else {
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
        if !sleep_while_waiting(wait, stop, cmd_rx) {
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

fn sleep_while_waiting(
    dur: Duration,
    stop: &AtomicBool,
    cmd_rx: &mpsc::Receiver<WorkerCmd>,
) -> bool {
    let deadline = Instant::now() + dur;
    while Instant::now() < deadline {
        if stop.load(Ordering::SeqCst) {
            return false;
        }
        let rem = deadline.saturating_duration_since(Instant::now());
        match cmd_rx.recv_timeout(rem.min(Duration::from_millis(200))) {
            Ok(_) | Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return false,
        }
    }
    !stop.load(Ordering::SeqCst)
}
