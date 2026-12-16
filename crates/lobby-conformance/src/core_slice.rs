//! Black-box conformance scenarios for the Lobby Protocol v1 core thin slice.

use std::{future::Future, time::Duration};

use http::StatusCode;
use lobby_protocol::{
    AccessToken, ChatCursor, ChatEvent, ClosedReason, ConnId, Email, ErrorCode, JoinOutcome,
    MagicCode, Nonce, Presence, ReadySync, SessionTokens, SignedIn, SseEvent, UserId, Username,
    VerifyOutcome,
};

use crate::client::{ConformanceClient, ConformanceError, Result, SseStream};

const WAIT: Duration = Duration::from_secs(5);

fn assert_cond(cond: bool, msg: impl Into<String>) -> Result<()> {
    if cond {
        Ok(())
    } else {
        Err(ConformanceError::Assertion(msg.into()))
    }
}

async fn bootstrap_sign_in<F, Fut>(
    client: &ConformanceClient,
    bootstrap_email: &str,
    fetch_code: &mut F,
) -> Result<SignedIn>
where
    F: FnMut(String) -> Fut,
    Fut: Future<Output = String>,
{
    let email = Email::parse(bootstrap_email)
        .map_err(|e| ConformanceError::Assertion(format!("bad bootstrap email: {e}")))?;
    let requested = client.request_magic_code(email).await?;
    let code_str = fetch_code(bootstrap_email.to_owned()).await;
    let code = MagicCode::new(code_str)
        .map_err(|e| ConformanceError::Assertion(format!("bad magic code: {e}")))?;
    match client.verify_magic_code(requested.challenge, code).await? {
        VerifyOutcome::Session { session } => Ok(session),
        VerifyOutcome::CreateLobby { ticket } => {
            let username =
                Username::parse("alice").map_err(|e| ConformanceError::Assertion(e.to_string()))?;
            match client.join_lobby(ticket, username).await? {
                JoinOutcome::Session { session } => Ok(session),
                other => Err(ConformanceError::Assertion(format!(
                    "expected JoinOutcome::Session on bootstrap, got {other:?}"
                ))),
            }
        }
        other => Err(ConformanceError::Assertion(format!(
            "expected CreateLobby or Session, got {other:?}"
        ))),
    }
}

async fn verify_discovery(client: &ConformanceClient) -> Result<()> {
    let lobby = client.get_lobby().await?;
    assert_cond(
        lobby.protocol_version == 1,
        format!(
            "expected protocolVersion == 1, got {}",
            lobby.protocol_version
        ),
    )?;
    let mut sorted_caps = lobby.capabilities.clone();
    sorted_caps.sort();
    sorted_caps.dedup();
    assert_cond(
        lobby.capabilities == sorted_caps,
        format!(
            "capabilities must be sorted and unique, got {:?}",
            lobby.capabilities
        ),
    )
}

async fn verify_heartbeat_and_gone(
    client: &ConformanceClient,
    token: &AccessToken,
    conn_id: &ConnId,
    sse: &mut SseStream,
) -> Result<()> {
    let (hb_status, _) = client.heartbeat(token, conn_id).await?;
    assert_cond(
        hb_status == StatusCode::NO_CONTENT,
        format!("expected 204 from heartbeat, got {hb_status}"),
    )?;
    let pong_ev = sse.next_event(WAIT, "pong").await?;
    assert_cond(
        matches!(pong_ev.event, Some(SseEvent::Pong(_))),
        format!("expected event: pong, got {:?}", pong_ev.event_name),
    )?;

    let bogus_conn: ConnId = "999999".parse().expect("valid ConnId");
    let (gone_status, gone_err) = client.heartbeat(token, &bogus_conn).await?;
    assert_cond(
        gone_status == StatusCode::GONE,
        format!("expected 410 Gone for unknown connId, got {gone_status}"),
    )?;
    assert_cond(
        gone_err.as_ref().map(|e| e.error.code) == Some(ErrorCode::ConnectionClosed),
        format!("expected ConnectionClosed on 410, got {gone_err:?}"),
    )
}

async fn verify_chat_lifecycle(
    client: &ConformanceClient,
    token: &AccessToken,
    me: &UserId,
    sse: &mut SseStream,
) -> Result<(String, ChatCursor)> {
    let nonce1: Nonce = "conformance-nonce-0001".parse().expect("valid Nonce");
    let (st1, msg1) = client
        .send_message(token, nonce1.clone(), "hello v1".into())
        .await?;
    assert_cond(
        st1 == StatusCode::CREATED,
        format!("expected 201 Created on new message, got {st1}"),
    )?;
    let chat1 = sse.next_event(WAIT, "chat1").await?;
    assert_cond(chat1.id.is_some(), "event: chat missing id")?;
    match chat1.event {
        Some(SseEvent::Chat(seq)) => match &seq.event {
            ChatEvent::Created { message } if message.id == msg1.id => {}
            other => {
                return Err(ConformanceError::Assertion(format!(
                    "expected ChatEvent::Created for msg1, got {other:?}"
                )));
            }
        },
        other => {
            return Err(ConformanceError::Assertion(format!(
                "expected event: chat, got {other:?}"
            )));
        }
    }

    let (st_dup, msg1_dup) = client
        .send_message(token, nonce1, "hello v1".into())
        .await?;
    assert_cond(
        st_dup == StatusCode::OK && msg1_dup.id == msg1.id,
        format!(
            "expected 200 OK with same message id on duplicate nonce, got {st_dup} / {:?}",
            msg1_dup.id
        ),
    )?;

    let page = client.list_messages(token, None, Some(10)).await?;
    assert_cond(
        page.messages.iter().any(|m| m.id == msg1.id),
        "GET /messages did not include sent message",
    )?;
    let fetched = client.get_message(token, msg1.id).await?;
    assert_cond(
        fetched.id == msg1.id && fetched.content == "hello v1",
        "GET /messages/{id} mismatch",
    )?;

    let (edit_st, _) = client
        .edit_message(token, msg1.id, "edited v1 text".into())
        .await?;
    assert_cond(
        edit_st == StatusCode::NO_CONTENT,
        format!("expected 204 on editMessage, got {edit_st}"),
    )?;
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

    let (react_st, _) = client.set_reaction(token, msg1.id, "👍", true).await?;
    assert_cond(
        react_st == StatusCode::NO_CONTENT,
        format!("expected 204 on setReaction, got {react_st}"),
    )?;
    let react_ev = sse.next_event(WAIT, "chat reaction").await?;
    let last_id = react_ev
        .id
        .clone()
        .ok_or_else(|| ConformanceError::Assertion("reaction chat event missing id".into()))?;
    let last_cursor = match react_ev.event {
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
                "expected event: chat(reaction_set), got {other:?}"
            )));
        }
    };

    let search = client.search_messages(token, "edited v1", Some(me)).await?;
    assert_cond(
        search.messages.iter().any(|m| m.id == msg1.id),
        "GET /messages/search did not find edited message",
    )?;
    Ok((last_id, last_cursor))
}

async fn verify_delta_resume_and_delete(
    client: &ConformanceClient,
    token: &AccessToken,
    last_id: &str,
    last_cursor: ChatCursor,
) -> Result<(SseStream, ConnId)> {
    let nonce2: Nonce = "conformance-nonce-0002".parse().expect("valid Nonce");
    let (st2, msg2) = client
        .send_message(token, nonce2, "missed while away".into())
        .await?;
    assert_cond(
        st2 == StatusCode::CREATED,
        format!("expected 201 Created for msg2, got {st2}"),
    )?;
    let mut sse2 = client
        .open_events(token, Some(Presence::Online), Some(last_id))
        .await?;
    let ready2_ev = sse2.next_event(WAIT, "ready2").await?;
    let Some(SseEvent::Ready(ready2)) = ready2_ev.event else {
        return Err(ConformanceError::Assertion("expected ready2".into()));
    };
    match ready2.sync {
        ReadySync::Delta { through } if through.get() > last_cursor.get() => {}
        other => {
            return Err(ConformanceError::Assertion(format!(
                "expected ReadySync::Delta advancing past {last_cursor}, got {other:?}"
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

    let (del_st, _) = client.delete_message(token, msg2.id).await?;
    assert_cond(
        del_st == StatusCode::NO_CONTENT,
        format!("expected 204 on deleteMessage, got {del_st}"),
    )?;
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
    Ok((sse2, ready2.conn_id))
}

async fn verify_refresh_and_replacement(
    client: &ConformanceClient,
    tokens: SessionTokens,
    mut sse2: SseStream,
    conn2: &ConnId,
) -> Result<()> {
    let tokens = client.refresh_session(tokens.refresh_token).await?;
    let (reauth_status, _) = client.heartbeat(&tokens.access_token, conn2).await?;
    assert_cond(
        reauth_status == StatusCode::NO_CONTENT,
        format!("expected 204 on refreshed-token heartbeat, got {reauth_status}"),
    )?;
    let pong2 = sse2.next_event(WAIT, "pong after refresh").await?;
    assert_cond(
        matches!(pong2.event, Some(SseEvent::Pong(_))),
        "expected pong after refreshed-token heartbeat",
    )?;

    let mut sse3 = client
        .open_events(&tokens.access_token, Some(Presence::Online), None)
        .await?;
    let _ready3 = sse3.next_event(WAIT, "ready3").await?;
    let closed2 = sse2.next_event(WAIT, "closed replaced").await?;
    assert_cond(
        matches!(closed2.event, Some(SseEvent::Closed(c)) if c.reason == ClosedReason::Replaced),
        format!("expected event: closed(replaced), got {:?}", closed2.event),
    )?;
    sse2.expect_eof(WAIT).await?;

    let (old_status, old_err) = client.heartbeat(&tokens.access_token, conn2).await?;
    assert_cond(
        old_status == StatusCode::GONE
            && old_err.as_ref().map(|e| e.error.code) == Some(ErrorCode::ConnectionClosed),
        format!(
            "expected 410 ConnectionClosed for replaced connId, got {old_status} / {old_err:?}"
        ),
    )?;
    drop(sse3);
    Ok(())
}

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
    verify_discovery(&client).await?;
    let signed_in = bootstrap_sign_in(&client, bootstrap_email, &mut fetch_code).await?;

    let mut sse = client
        .open_events(&signed_in.tokens.access_token, Some(Presence::Online), None)
        .await?;
    let ready_ev = sse.next_event(WAIT, "ready").await?;
    let Some(SseEvent::Ready(ready)) = ready_ev.event else {
        return Err(ConformanceError::Assertion(format!(
            "expected event: ready, got {:?}",
            ready_ev.event_name
        )));
    };
    assert_cond(
        ready.protocol_version == 1,
        format!(
            "ready.protocolVersion expected 1, got {}",
            ready.protocol_version
        ),
    )?;
    assert_cond(
        ready.sync == ReadySync::Reset,
        format!(
            "expected ReadySync::Reset without Last-Event-ID, got {:?}",
            ready.sync
        ),
    )?;
    assert_cond(
        ready_ev.id.is_none(),
        format!("event: ready must omit SSE id:, got {:?}", ready_ev.id),
    )?;

    verify_heartbeat_and_gone(
        &client,
        &signed_in.tokens.access_token,
        &ready.conn_id,
        &mut sse,
    )
    .await?;
    let (last_id, last_cursor) = verify_chat_lifecycle(
        &client,
        &signed_in.tokens.access_token,
        &signed_in.user.id,
        &mut sse,
    )
    .await?;
    drop(sse);

    let (sse2, conn2) = verify_delta_resume_and_delete(
        &client,
        &signed_in.tokens.access_token,
        &last_id,
        last_cursor,
    )
    .await?;
    verify_refresh_and_replacement(&client, signed_in.tokens, sse2, &conn2).await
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
    let signed_in = bootstrap_sign_in(&client, bootstrap_email, &mut fetch_code).await?;

    let mut sse = client
        .open_events(&signed_in.tokens.access_token, Some(Presence::Online), None)
        .await?;
    let ready_ev = sse.next_event(WAIT, "ready").await?;
    let Some(SseEvent::Ready(ready)) = ready_ev.event else {
        return Err(ConformanceError::Assertion("expected ready".into()));
    };

    // Wait up to `4 * heartbeatMs + 2 s` without sending any heartbeat.
    let wait = Duration::from_millis(u64::from(ready.heartbeat_ms) * 4 + 2000);
    let closed = sse.next_event(wait, "heartbeat_timeout").await?;
    assert_cond(
        matches!(closed.event, Some(SseEvent::Closed(c)) if c.reason == ClosedReason::HeartbeatTimeout),
        format!("expected closed(heartbeat_timeout), got {:?}", closed.event),
    )?;
    sse.expect_eof(WAIT).await?;

    let (status, err) = client
        .heartbeat(&signed_in.tokens.access_token, &ready.conn_id)
        .await?;
    assert_cond(
        status == StatusCode::GONE
            && err.as_ref().map(|e| e.error.code) == Some(ErrorCode::ConnectionClosed),
        format!("expected 410 ConnectionClosed after timeout, got {status} / {err:?}"),
    )
}
