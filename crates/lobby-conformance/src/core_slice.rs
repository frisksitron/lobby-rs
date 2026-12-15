//! Black-box conformance scenarios for the Lobby Protocol v1 core thin slice.

use std::{future::Future, time::Duration};

use http::StatusCode;
use lobby_protocol::{
    ConnId, Email, MagicCode, Nonce, Presence, Username,
    generated::{
        ChatEvent, ClosedReason, ErrorCode, JoinOutcome, ReadySync, SseEvent, VerifyOutcome,
    },
};

use crate::client::{ConformanceClient, ConformanceError, Result};

const WAIT: Duration = Duration::from_secs(5);

/// Runs the core thin-slice black-box conformance flow against any Lobby Protocol v1 server:
/// discovery, Magic Code bootstrap sign-in, SSE `ready`, unified heartbeat + `event: pong`,
/// `410 ConnectionClosed`, `POST /messages` (`201` + live `chat` + idempotent `200`),
/// `GET /messages` + `GET /messages/{id}`, `Last-Event-ID` delta resume, token refresh + live
/// re-auth via heartbeat, and session replacement (`closed { reason: "replaced" }`).
pub async fn run<F, Fut>(base_url: &str, bootstrap_email: &str, mut fetch_code: F) -> Result<()>
where
    F: FnMut(String) -> Fut,
    Fut: Future<Output = String>,
{
    let client = ConformanceClient::new(base_url)?;

    // 1. Discovery (`GET /api/v1/lobby`)
    let lobby = client.get_lobby().await?;
    if lobby.protocol_version != 1 {
        return Err(ConformanceError::Assertion(format!(
            "expected protocolVersion == 1, got {}",
            lobby.protocol_version
        )));
    }
    let mut sorted_caps = lobby.capabilities.clone();
    sorted_caps.sort();
    sorted_caps.dedup();
    if lobby.capabilities != sorted_caps {
        return Err(ConformanceError::Assertion(format!(
            "capabilities must be sorted and unique, got {:?}",
            lobby.capabilities
        )));
    }

    // 2. Magic Code bootstrap sign-in
    let email = Email::parse(bootstrap_email)
        .map_err(|e| ConformanceError::Assertion(format!("bad bootstrap email: {e}")))?;
    let requested = client.request_magic_code(email).await?;
    let code_str = fetch_code(bootstrap_email.to_owned()).await;
    let code = MagicCode::new(code_str)
        .map_err(|e| ConformanceError::Assertion(format!("bad magic code: {e}")))?;
    let verified = client.verify_magic_code(requested.challenge, code).await?;
    let signed_in = match verified {
        VerifyOutcome::Session { session } => session,
        VerifyOutcome::CreateLobby { ticket } => {
            let username =
                Username::parse("alice").map_err(|e| ConformanceError::Assertion(e.to_string()))?;
            match client.join_lobby(ticket, username).await? {
                JoinOutcome::Session { session } => session,
                other => {
                    return Err(ConformanceError::Assertion(format!(
                        "expected JoinOutcome::Session on bootstrap, got {other:?}"
                    )));
                }
            }
        }
        other => {
            return Err(ConformanceError::Assertion(format!(
                "expected CreateLobby or Session, got {other:?}"
            )));
        }
    };
    let mut tokens = signed_in.tokens;

    // 3. Open SSE `GET /api/v1/events` and receive `ready` (`reset`)
    let mut sse = client
        .open_events(&tokens.access_token, Some(Presence::Online), None)
        .await?;
    let ready_ev = sse.next_event(WAIT, "ready").await?;
    let Some(SseEvent::Ready(ready)) = ready_ev.event else {
        return Err(ConformanceError::Assertion(format!(
            "expected event: ready, got {:?}",
            ready_ev.event_name
        )));
    };
    if ready.protocol_version != 1 {
        return Err(ConformanceError::Assertion(format!(
            "ready.protocolVersion expected 1, got {}",
            ready.protocol_version
        )));
    }
    if ready.sync != ReadySync::Reset {
        return Err(ConformanceError::Assertion(format!(
            "expected ReadySync::Reset without Last-Event-ID, got {:?}",
            ready.sync
        )));
    }
    let expected_ready_id = format!("{}:{}", ready.lobby.instance_id, ready.cursor);
    if ready_ev.id.as_deref() != Some(expected_ready_id.as_str()) {
        return Err(ConformanceError::Assertion(format!(
            "expected ready id {expected_ready_id:?}, got {:?}",
            ready_ev.id
        )));
    }
    let conn_id = ready.conn_id.clone();

    // 4. Unified heartbeat (`204`) -> `event: pong` (`{}`), bogus connId -> `410 ConnectionClosed`
    let (hb_status, _) = client.heartbeat(&tokens.access_token, &conn_id).await?;
    if hb_status != StatusCode::NO_CONTENT {
        return Err(ConformanceError::Assertion(format!(
            "expected 204 from heartbeat, got {hb_status}"
        )));
    }
    let pong_ev = sse.next_event(WAIT, "pong").await?;
    if !matches!(pong_ev.event, Some(SseEvent::Pong(_))) {
        return Err(ConformanceError::Assertion(format!(
            "expected event: pong, got {:?}",
            pong_ev.event_name
        )));
    }

    let bogus_conn: ConnId = "999999".parse().expect("valid ConnId");
    let (gone_status, gone_err) = client.heartbeat(&tokens.access_token, &bogus_conn).await?;
    if gone_status != StatusCode::GONE {
        return Err(ConformanceError::Assertion(format!(
            "expected 410 Gone for unknown connId, got {gone_status}"
        )));
    }
    if gone_err.as_ref().map(|e| e.error.code) != Some(ErrorCode::ConnectionClosed) {
        return Err(ConformanceError::Assertion(format!(
            "expected ConnectionClosed on 410, got {gone_err:?}"
        )));
    }

    // 5. `POST /messages` (`201` + live `event: chat` + idempotent duplicate `nonce` -> `200`)
    let nonce1: Nonce = "conformance-nonce-0001".parse().expect("valid Nonce");
    let (st1, msg1) = client
        .send_message(&tokens.access_token, nonce1.clone(), "hello v1".into())
        .await?;
    if st1 != StatusCode::CREATED {
        return Err(ConformanceError::Assertion(format!(
            "expected 201 Created on new message, got {st1}"
        )));
    }
    let chat1 = sse.next_event(WAIT, "chat1").await?;
    let chat1_id = chat1
        .id
        .clone()
        .ok_or_else(|| ConformanceError::Assertion("event: chat missing id".into()))?;
    let Some(SseEvent::Chat(seq1)) = chat1.event else {
        return Err(ConformanceError::Assertion(format!(
            "expected event: chat, got {:?}",
            chat1.event_name
        )));
    };
    match &seq1.event {
        ChatEvent::Created { message } if message.id == msg1.id => {}
        other => {
            return Err(ConformanceError::Assertion(format!(
                "expected ChatEvent::Created for msg1, got {other:?}"
            )));
        }
    }

    let (st_dup, msg1_dup) = client
        .send_message(&tokens.access_token, nonce1, "hello v1".into())
        .await?;
    if st_dup != StatusCode::OK || msg1_dup.id != msg1.id {
        return Err(ConformanceError::Assertion(format!(
            "expected 200 OK with same message id on duplicate nonce, got {st_dup} / {:?}",
            msg1_dup.id
        )));
    }

    // 6. `GET /messages` and `GET /messages/{id}`
    let page = client
        .list_messages(&tokens.access_token, None, Some(10))
        .await?;
    if !page.messages.iter().any(|m| m.id == msg1.id) {
        return Err(ConformanceError::Assertion(
            "GET /messages did not include sent message".into(),
        ));
    }
    let fetched = client.get_message(&tokens.access_token, msg1.id).await?;
    if fetched.id != msg1.id || fetched.content != "hello v1" {
        return Err(ConformanceError::Assertion(
            "GET /messages/{id} mismatch".into(),
        ));
    }

    // 6b. Chat mutations: edit (`PATCH 204`), react (`PUT 204`), search, delete (`DELETE 204`)
    let (edit_st, _) = client
        .edit_message(&tokens.access_token, msg1.id, "edited v1 text".into())
        .await?;
    if edit_st != StatusCode::NO_CONTENT {
        return Err(ConformanceError::Assertion(format!(
            "expected 204 on editMessage, got {edit_st}"
        )));
    }
    let edit_ev = sse.next_event(WAIT, "chat edited").await?;
    match edit_ev.event {
        Some(SseEvent::Chat(seq)) => match seq.event {
            ChatEvent::Edited {
                message_id,
                content,
                ..
            } if message_id == msg1.id && content == "edited v1 text" => {}
            other => {
                return Err(ConformanceError::Assertion(format!(
                    "expected ChatEvent::Edited, got {other:?}"
                )));
            }
        },
        other => {
            return Err(ConformanceError::Assertion(format!(
                "expected event: chat(edited), got {other:?}"
            )));
        }
    }

    let (react_st, _) = client
        .set_reaction(&tokens.access_token, msg1.id, "👍", true)
        .await?;
    if react_st != StatusCode::NO_CONTENT {
        return Err(ConformanceError::Assertion(format!(
            "expected 204 on setReaction, got {react_st}"
        )));
    }
    let react_ev = sse.next_event(WAIT, "chat reaction").await?;
    let last_id_before_disconnect = react_ev
        .id
        .clone()
        .ok_or_else(|| ConformanceError::Assertion("reaction chat event missing id".into()))?;
    let last_cursor_before_disconnect = match react_ev.event {
        Some(SseEvent::Chat(seq)) => match &seq.event {
            ChatEvent::ReactionSet {
                message_id,
                emoji,
                active,
                ..
            } if *message_id == msg1.id && emoji.as_str() == "👍" && *active => seq.cursor,
            other => {
                return Err(ConformanceError::Assertion(format!(
                    "expected ChatEvent::ReactionSet, got {other:?}"
                )));
            }
        },
        other => {
            return Err(ConformanceError::Assertion(format!(
                "expected event: chat(reactionSet), got {other:?}"
            )));
        }
    };

    let search = client
        .search_messages(&tokens.access_token, "edited v1", Some(&signed_in.user.id))
        .await?;
    if !search.messages.iter().any(|m| m.id == msg1.id) {
        return Err(ConformanceError::Assertion(
            "GET /messages/search did not find edited message".into(),
        ));
    }

    // 7. Disconnect, post msg2, reconnect with `Last-Event-ID` -> `sync: delta` + replayed `chat`
    drop(sse);
    let _ = chat1_id;
    let nonce2: Nonce = "conformance-nonce-0002".parse().expect("valid Nonce");
    let (st2, msg2) = client
        .send_message(&tokens.access_token, nonce2, "missed while away".into())
        .await?;
    if st2 != StatusCode::CREATED {
        return Err(ConformanceError::Assertion(format!(
            "expected 201 Created for msg2, got {st2}"
        )));
    }
    let mut sse2 = client
        .open_events(
            &tokens.access_token,
            Some(Presence::Online),
            Some(&last_id_before_disconnect),
        )
        .await?;
    let ready2_ev = sse2.next_event(WAIT, "ready2").await?;
    let Some(SseEvent::Ready(ready2)) = ready2_ev.event else {
        return Err(ConformanceError::Assertion("expected ready2".into()));
    };
    match ready2.sync {
        ReadySync::Delta { through } if through.get() > last_cursor_before_disconnect.get() => {}
        other => {
            return Err(ConformanceError::Assertion(format!(
                "expected ReadySync::Delta advancing past {}, got {other:?}",
                last_cursor_before_disconnect
            )));
        }
    }
    let replayed = sse2.next_event(WAIT, "replayed chat2").await?;
    match replayed.event {
        Some(SseEvent::Chat(seq)) => match seq.event {
            ChatEvent::Created { message } if message.id == msg2.id => {}
            other => {
                return Err(ConformanceError::Assertion(format!(
                    "expected replayed msg2, got {other:?}"
                )));
            }
        },
        other => {
            return Err(ConformanceError::Assertion(format!(
                "expected replayed event: chat, got {other:?}"
            )));
        }
    }

    // 7b. Delete msg2 (`DELETE 204`) -> live `ChatEvent::Deleted`
    let (del_st, _) = client.delete_message(&tokens.access_token, msg2.id).await?;
    if del_st != StatusCode::NO_CONTENT {
        return Err(ConformanceError::Assertion(format!(
            "expected 204 on deleteMessage, got {del_st}"
        )));
    }
    let del_ev = sse2.next_event(WAIT, "chat deleted").await?;
    match del_ev.event {
        Some(SseEvent::Chat(seq)) => match seq.event {
            ChatEvent::Deleted { message_id } if message_id == msg2.id => {}
            other => {
                return Err(ConformanceError::Assertion(format!(
                    "expected ChatEvent::Deleted, got {other:?}"
                )));
            }
        },
        other => {
            return Err(ConformanceError::Assertion(format!(
                "expected event: chat(deleted), got {other:?}"
            )));
        }
    }

    // 8. Refresh session + live re-auth via heartbeat on the SAME `connId`
    tokens = client.refresh_session(tokens.refresh_token).await?;
    let (reauth_status, _) = client
        .heartbeat(&tokens.access_token, &ready2.conn_id)
        .await?;
    if reauth_status != StatusCode::NO_CONTENT {
        return Err(ConformanceError::Assertion(format!(
            "expected 204 on refreshed-token heartbeat, got {reauth_status}"
        )));
    }
    let pong2 = sse2.next_event(WAIT, "pong after refresh").await?;
    if !matches!(pong2.event, Some(SseEvent::Pong(_))) {
        return Err(ConformanceError::Assertion(
            "expected pong after refreshed-token heartbeat".into(),
        ));
    }

    // 9. Second stream on the same session replaces the first -> `closed { reason: "replaced" }`
    let mut sse3 = client
        .open_events(&tokens.access_token, Some(Presence::Online), None)
        .await?;
    let _ready3 = sse3.next_event(WAIT, "ready3").await?;
    let closed2 = sse2.next_event(WAIT, "closed replaced").await?;
    match closed2.event {
        Some(SseEvent::Closed(c)) if c.reason == ClosedReason::Replaced => {}
        other => {
            return Err(ConformanceError::Assertion(format!(
                "expected event: closed(replaced), got {other:?}"
            )));
        }
    }
    sse2.expect_eof(WAIT).await?;

    let (old_status, old_err) = client
        .heartbeat(&tokens.access_token, &ready2.conn_id)
        .await?;
    if old_status != StatusCode::GONE
        || old_err.as_ref().map(|e| e.error.code) != Some(ErrorCode::ConnectionClosed)
    {
        return Err(ConformanceError::Assertion(format!(
            "expected 410 ConnectionClosed for replaced connId, got {old_status} / {old_err:?}"
        )));
    }

    drop(sse3);
    Ok(())
}

/// Verifies that an SSE stream with no heartbeats closes with `event: closed { reason:
/// "heartbeat_timeout" }` around `2.5 * heartbeatMs` and rejects subsequent heartbeats with `410`.
pub async fn run_heartbeat_timeout<F, Fut>(
    base_url: &str,
    bootstrap_email: &str,
    mut fetch_code: F,
) -> Result<()>
where
    F: FnMut(String) -> Fut,
    Fut: Future<Output = String>,
{
    let client = ConformanceClient::new(base_url)?;
    let email =
        Email::parse(bootstrap_email).map_err(|e| ConformanceError::Assertion(e.to_string()))?;
    let requested = client.request_magic_code(email).await?;
    let code = MagicCode::new(fetch_code(bootstrap_email.to_owned()).await)
        .map_err(|e| ConformanceError::Assertion(e.to_string()))?;
    let tokens = match client.verify_magic_code(requested.challenge, code).await? {
        VerifyOutcome::Session { session } => session.tokens,
        VerifyOutcome::CreateLobby { ticket } => {
            let username =
                Username::parse("alice").map_err(|e| ConformanceError::Assertion(e.to_string()))?;
            match client.join_lobby(ticket, username).await? {
                JoinOutcome::Session { session } => session.tokens,
                other => {
                    return Err(ConformanceError::Assertion(format!(
                        "unexpected join outcome: {other:?}"
                    )));
                }
            }
        }
        other => {
            return Err(ConformanceError::Assertion(format!(
                "unexpected verify outcome: {other:?}"
            )));
        }
    };

    let mut sse = client
        .open_events(&tokens.access_token, Some(Presence::Online), None)
        .await?;
    let ready_ev = sse.next_event(WAIT, "ready").await?;
    let Some(SseEvent::Ready(ready)) = ready_ev.event else {
        return Err(ConformanceError::Assertion("expected ready".into()));
    };

    // Wait up to `4 * heartbeatMs + 2 s` without sending any heartbeat.
    let wait = Duration::from_millis(u64::from(ready.heartbeat_ms) * 4 + 2000);
    let closed = sse.next_event(wait, "heartbeat_timeout").await?;
    match closed.event {
        Some(SseEvent::Closed(c)) if c.reason == ClosedReason::HeartbeatTimeout => {}
        other => {
            return Err(ConformanceError::Assertion(format!(
                "expected closed(heartbeat_timeout), got {other:?}"
            )));
        }
    }
    sse.expect_eof(WAIT).await?;

    let (status, err) = client
        .heartbeat(&tokens.access_token, &ready.conn_id)
        .await?;
    if status != StatusCode::GONE
        || err.as_ref().map(|e| e.error.code) != Some(ErrorCode::ConnectionClosed)
    {
        return Err(ConformanceError::Assertion(format!(
            "expected 410 ConnectionClosed after timeout, got {status} / {err:?}"
        )));
    }
    Ok(())
}
