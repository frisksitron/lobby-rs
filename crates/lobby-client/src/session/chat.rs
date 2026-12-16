//! Messages: sending, the failed-send memory, history, drafts' uploads and typing.

use std::time::{Duration, Instant};

use lobby_protocol::{
    BlobId, ErrorCode, Message, MessageId, MessagePage, MessageSend, UserId, content, limits,
};
use tracing::{debug, info, warn};

use super::cache_writer::CacheOp;
use super::io::Op;
use super::{Command, Session, UiEffect, UiEffects};
use crate::{
    ApiError, ApiKind, ConnError, Phase,
    api::Page,
    connection::{ConnCommand, ReadySnapshot},
    copy,
    drafts::{AttachError, DraftId, DraftSource, SendBlock, blob_ids},
    issues::{Issue, IssueKind},
    state::{Older, PendingMessage, Typist},
};

/// How long a send that failed without an answer (deadline or disconnect) is remembered: the
/// server may have stored it after all.
pub const FAILED_NONCE_MEMORY: Duration = Duration::from_secs(60);

/// Why the Session refused a send itself: the words of its Issue.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(super) enum SendError {
    /// Nothing is said: the Send button is disabled then.
    #[error("Send is not allowed: {0:?}")]
    Blocked(SendBlock),
    #[error("{}", copy::MESSAGE_TOO_LONG)]
    TooLong,
    #[error("{}", copy::MESSAGE_TOO_NESTED)]
    TooNested,
    #[error("{}", copy::SENDING_TOO_FAST)]
    TooFast,
}

/// The one answer to whether a refused send offers "Send again", whether this device or the
/// Lobby refused it: not for a Message refused for what it is, which the same text would be again.
fn send_issue_kind(code: ErrorCode) -> IssueKind {
    match code {
        ErrorCode::MessageTooLong
        | ErrorCode::MessageTooNested
        | ErrorCode::InvalidRequest
        | ErrorCode::AttachmentInvalid
        | ErrorCode::Forbidden => IssueKind::SendRefused,
        _ => IssueKind::SendFailed,
    }
}

#[derive(Debug)]
struct FailedSend {
    nonce: String,
    draft: String,
    attachments: Vec<BlobId>,
    until: Instant,
}

#[derive(Debug, Default)]
pub(super) struct FailedSends(Vec<FailedSend>);

impl FailedSends {
    fn insert(&mut self, nonce: String, draft: String, attachments: Vec<BlobId>, now: Instant) {
        self.prune(now);
        self.0.push(FailedSend {
            nonce,
            draft,
            attachments,
            until: now + FAILED_NONCE_MEMORY,
        });
    }

    fn prune(&mut self, now: Instant) {
        self.0.retain(|f| f.until > now);
    }

    fn take_by(&mut self, now: Instant, is: impl Fn(&FailedSend) -> bool) -> Option<FailedSend> {
        self.prune(now);
        let i = self.0.iter().position(is)?;
        Some(self.0.remove(i))
    }
}

/// A queued send the connection could not take (its queue was full) is tried again this soon.
const QUEUE_FULL_RETRY: Duration = Duration::from_millis(250);

/// A send the throttle refused (more sends than its burst, or another device of this Member sent
/// just before) goes again after the Lobby's `retryAfterMs`, but never later than this.
pub(super) const THROTTLE_RETRY_MAX: Duration = Duration::from_secs(2);

fn random_nonce() -> String {
    let bytes: [u8; 16] = rand::random();
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

impl Session {
    pub(super) fn attach(&mut self, source: DraftSource) {
        let max = self.upload_max();
        match self.state.drafts.add(source, max) {
            Ok(id) => {
                info!(draft = %id, "attached");
                self.pump_uploads();
            }
            Err(e) => self.attach_refused(&e),
        }
    }

    /// What a refusal to attach shows, whether the Session or the pick itself (a folder, an
    /// unreadable file, a clipboard picture that did not decode) refused.
    pub(super) fn attach_refused(&mut self, e: &AttachError) {
        warn!(error = %e, "attachment refused");
        let kind = match e {
            AttachError::TooLarge => IssueKind::PayloadTooLarge,
            AttachError::TooMany | AttachError::NotAFile | AttachError::Unreadable => {
                IssueKind::AttachRefused
            }
        };
        self.raise(kind, e.to_string());
    }

    pub(super) fn retry_attachment(&mut self, id: DraftId) {
        if self.state.drafts.retry(id) {
            self.pump_uploads();
        }
    }

    pub(super) fn remove_attachment(&mut self, id: DraftId) {
        if let Some(key) = self.state.drafts.remove(id) {
            self.io.cancel_upload(key.draft);
        }
        self.pump_uploads();
    }

    pub(super) fn pump_uploads(&mut self) {
        for (key, source) in self.state.drafts.start_next() {
            self.request(Op::Upload { key, source });
        }
    }

    pub(super) fn on_history(
        &mut self,
        page: Page,
        seq: u64,
        result: Result<MessagePage, ApiError>,
        now: Instant,
    ) -> UiEffects {
        #[cfg(feature = "test-support")]
        {
            self.history_pages += 1;
        }
        if self.older_req != Some(seq) {
            debug!(?page, seq, "an older page for a feed that started over");
            return UiEffects::default();
        }
        self.older_req = None;
        let buffered = std::mem::take(&mut self.older_buffer);
        let p = match result {
            Ok(p) => p,
            Err(e) => {
                warn!(?page, error = %e, "history failed");
                self.state.older = Older::Available;
                return UiEffects(vec![UiEffect::Issue(Issue::new(
                    IssueKind::OlderFailed,
                    copy::OLDER_FAILED,
                ))]);
            }
        };
        let page_ids: std::collections::HashSet<MessageId> =
            p.messages.iter().map(|m| m.id).collect();
        let settled = self.state.merge_older(&p);
        for nonce in &settled {
            self.pending.remove_send_nonce(nonce);
        }
        self.state
            .replay_over_older(&buffered, p.cursor.get(), &page_ids);
        if let (Page::Before(before), Some(info)) = (page, &self.state.lobby) {
            let kept = p
                .messages
                .iter()
                .filter_map(|m| self.state.chat.get(&m.id).cloned())
                .collect();
            self.cache.send(CacheOp::PrependOlder {
                instance_id: info.instance_id.clone(),
                before,
                messages: kept,
                has_more: p.has_more,
            });
        }
        debug!(?page, count = p.messages.len(), "history page");
        self.recovered(&p.messages, now)
    }

    /// Applies a `ready` reset snapshot (`page` fetched from `GET /api/v1/messages`) and enqueues
    /// persistence.
    pub(super) fn on_ready_reset(
        &mut self,
        ready: &ReadySnapshot,
        page: &MessagePage,
        now: Instant,
    ) -> UiEffects {
        self.older_req = None;
        self.older_buffer.clear();
        self.delta_through = None;
        let (settled, created) = self.state.apply_ready_reset(page);
        for nonce in settled {
            self.pending.remove_send_nonce(&nonce);
        }
        self.hold_sync();
        debug!(
            count = page.messages.len(),
            cursor = page.cursor.get(),
            "ready reset snapshot"
        );
        self.cache.send(CacheOp::ReadySnapshot {
            ready: Box::new(ready.clone()),
            page: page.clone(),
        });
        self.recovered(&created, now)
    }

    /// Applies `ready` delta metadata; replayed `chat` events follow on SSE through `through`.
    pub(super) fn on_ready_delta(&mut self, ready: &ReadySnapshot, through: u64) {
        self.state.apply_ready_delta_start();
        self.delta_through = (through > self.state.cursor).then_some(through);
        self.hold_sync();
        debug!(through, cursor = self.state.cursor, "ready delta start");
        self.cache.send(CacheOp::ReadyDelta {
            ready: Box::new(ready.clone()),
            upserted: Vec::new(),
            deleted: Vec::new(),
        });
    }

    /// How many pages of history came back, the dropped ones included.
    #[cfg(feature = "test-support")]
    pub fn history_pages(&self) -> u64 {
        self.history_pages
    }

    /// The next `GET /events` sends our persisted sync cursor as `Last-Event-ID`.
    pub(super) fn hold_sync(&self) {
        self.conn.set_sync(self.state.sync_cursor());
    }

    /// A `404` on a resent `POST /messages` whose Message was stored and deleted since: a resend
    /// of a delivery whose answer was lost. It settles as deleted.
    pub(super) fn send_acked(&mut self, nonce: &str) {
        if self.state.take_pending(nonce).is_some() {
            info!(nonce, "a resent Message was deleted meanwhile");
        }
    }

    pub(super) fn load_older(&mut self) {
        if self.state.older != Older::Available {
            return;
        }
        // If deletions emptied the loaded feed while older history exists, recover via Latest.
        let page = self
            .state
            .oldest_message()
            .map_or(Page::Latest, Page::Before);
        self.older_seq = self.older_seq.wrapping_add(1);
        let seq = self.older_seq;
        debug!(?page, seq, "loading older Messages");
        self.older_req = Some(seq);
        self.older_buffer.clear();
        self.state.older = Older::Loading;
        self.request(Op::Messages {
            page,
            limit: limits::HISTORY_DEFAULT,
            seq,
        });
    }

    pub(super) fn typing(&mut self, now: Instant) {
        if self.state.phase != Phase::Connected
            || self
                .typing_sent
                .is_some_and(|at| now.duration_since(at) < limits::TYPING_SEND_INTERVAL)
        {
            return;
        }
        let id = self.next_cmd_id();
        if self.conn.send(id, ConnCommand::Typing).is_ok() {
            self.typing_sent = Some(now);
        }
    }

    pub(super) fn recovered(&mut self, messages: &[Message], now: Instant) -> UiEffects {
        let mut fx = UiEffects::default();
        let Some(me) = self.state.me.clone() else {
            return fx;
        };
        for m in messages.iter().filter(|m| m.author.id == me) {
            if let Some(f) = self.failed.take_by(now, |f| f.nonce == m.nonce.as_str()) {
                info!(id = m.id.get(), "a send reported as failed was delivered");
                // Its restored attachments went with it after all.
                self.state.drafts.withdraw(&m.attachments);
                fx.0.push(UiEffect::SendRecovered { draft: f.draft });
            }
        }
        fx
    }

    /// No answer is not a refusal: the server may have stored the Message. Its nonce is kept to
    /// recognize it, and a re-send of the same text reuses it, so the server replays the stored
    /// Message instead of storing a second one.
    pub(super) fn failed_without_answer(
        &mut self,
        p: PendingMessage,
        reason: &str,
        now: Instant,
    ) -> UiEffect {
        self.failed
            .insert(p.nonce, p.draft.clone(), blob_ids(&p.attachments), now);
        self.state.drafts.restore(p.attachments, false);
        UiEffect::SendFailed {
            draft: p.draft,
            issue: Issue::new(IssueKind::SendFailed, reason.to_owned()),
        }
    }

    /// A send the Session takes shows in the feed at once and clears the composer. One it
    /// refuses is its Issue, of the kind the Lobby's refusal for the same reason would have.
    /// Nothing is said for a blank one, or while an upload runs or failed: Send is disabled then.
    pub(super) fn send(&mut self, draft: &str, reply_to: Option<MessageId>, now: Instant) {
        let Err(e) = self.send_message(draft, reply_to, now) else {
            let draft = draft.to_owned();
            self.queued.push(UiEffect::Sent { draft });
            return;
        };
        warn!(error = %e, "send refused");
        let code = match e {
            SendError::Blocked(_) => return,
            SendError::TooLong => ErrorCode::MessageTooLong,
            SendError::TooNested => ErrorCode::MessageTooNested,
            SendError::TooFast => ErrorCode::RateLimited,
        };
        self.raise(send_issue_kind(code), e.to_string());
    }

    /// Optimistic send: the Message shows as pending at once and is reconciled by author and
    /// nonce. While not connected it waits in the feed (queued) and goes out when the connection
    /// is back. The Ready drafts go with it (blank text is fine then).
    fn send_message(
        &mut self,
        draft: &str,
        reply_to: Option<MessageId>,
        now: Instant,
    ) -> Result<(), SendError> {
        if let Some(block) = self.state.send_block(draft) {
            return Err(SendError::Blocked(block));
        }
        let ids = self.state.drafts.ready_ids();
        // Leading spaces of the first line can be indentation that means something.
        let content = draft.trim_end().trim_start_matches(['\n', '\r']).to_owned();
        if content.chars().count() > limits::MESSAGE_MAX_CHARS {
            return Err(SendError::TooLong);
        }
        if content::parse(&content).is_err() {
            return Err(SendError::TooNested);
        }
        let retried = self
            .failed
            .take_by(now, |f| f.draft == draft && f.attachments == ids);
        let nonce = retried
            .as_ref()
            .map_or_else(random_nonce, |f| f.nonce.clone());
        let reply_ref = reply_to.map(|id| match self.state.chat.get(&id) {
            Some(target) => lobby_protocol::ReplyRef {
                id,
                author: Some(target.author.clone()),
                content: Some(target.content.clone()),
                deleted: false,
            },
            None => lobby_protocol::ReplyRef {
                id,
                author: None,
                content: None,
                deleted: false,
            },
        });
        let mut pending = PendingMessage {
            nonce,
            draft: draft.to_owned(),
            content,
            queued: true,
            throttled: false,
            at: lobby_protocol::UnixMs::now(),
            attachments: self.state.drafts.take_ready(),
            reply_to: reply_ref,
        };
        // The next keystroke says "typing" again at once: the Message just sent cleared it (the
        // Lobby's TYPING budget starts afresh with an accepted send too).
        self.typing_sent = None;
        // One send is on its way at a time, so the Messages arrive in the order they were sent
        // even when the Lobby's throttle refuses one. The next ("lol" after "ok⏎") waits in the
        // feed for the answer to the one before, a round trip.
        if self.state.phase == Phase::Connected && self.state.pending.is_empty() {
            match self.send_pending(&pending, now) {
                Ok(()) => pending.queued = false,
                Err(ConnError::NotConnected) => {}
                Err(ConnError::QueueFull) => {
                    if let Some(f) = retried {
                        self.failed.0.push(f);
                    }
                    self.state.drafts.restore(pending.attachments, false);
                    return Err(SendError::TooFast);
                }
            }
        }
        if pending.queued {
            debug!(nonce = %pending.nonce, "send queued");
        }
        self.state.pending.push(pending);
        Ok(())
    }

    /// Not optimistic: the feed shows the edit when the Lobby's `event: chat` (`edited`) comes.
    /// An edit that changes nothing sends nothing.
    pub(super) fn edit_message(&mut self, id: MessageId, content: String, now: Instant) {
        let content = content
            .trim_end()
            .trim_start_matches(['\n', '\r'])
            .to_owned();
        if !self.state.may_change(id) || self.state.chat[&id].content == content {
            return;
        }
        let refused = if content.trim().is_empty() {
            Some(copy::CHANGE_EMPTY)
        } else if content.chars().count() > limits::MESSAGE_MAX_CHARS {
            Some(copy::MESSAGE_TOO_LONG)
        } else if content::parse(&content).is_err() {
            Some(copy::MESSAGE_TOO_NESTED)
        } else {
            None
        };
        if let Some(why) = refused {
            self.raise(IssueKind::ChangeFailed, why);
            return;
        }
        self.change(
            ConnCommand::MessageEdit {
                message_id: id,
                content,
            },
            now,
        );
    }

    pub(super) fn delete_message(&mut self, id: MessageId, now: Instant) {
        if self.state.may_change(id) {
            self.change(ConnCommand::MessageDelete { message_id: id }, now);
        }
    }

    pub(super) fn set_reaction(
        &mut self,
        message_id: MessageId,
        emoji: String,
        active: bool,
        now: Instant,
    ) {
        if !self.state.chat.contains_key(&message_id) {
            return;
        }
        self.change(
            ConnCommand::ReactionSet {
                message_id,
                emoji,
                active,
            },
            now,
        );
    }

    fn change(&mut self, cmd: ConnCommand, now: Instant) {
        if self.command(cmd, Command::MessageChange, now).is_err() {
            self.raise(IssueKind::ChangeFailed, copy::NOT_CONNECTED);
        }
    }

    fn send_pending(&mut self, p: &PendingMessage, now: Instant) -> Result<(), ConnError> {
        let body = MessageSend {
            content: p.content.clone(),
            attachment_ids: blob_ids(&p.attachments),
            reply_to: p.reply_to.as_ref().map(|r| r.id),
            nonce: p.nonce.parse().expect("a nonce is a valid SendNonce"),
        };
        let _ = self.command(
            ConnCommand::MessageSend(body),
            Command::MessageSend {
                nonce: p.nonce.clone(),
            },
            now,
        )?;
        Ok(())
    }

    /// Holds the queued sends until `at`, the Lobby's `retryAfterMs` after a throttle refusal.
    pub(super) fn queue_at(&mut self, at: Instant) {
        self.queued_next_at = Some(self.queued_next_at.map_or(at, |q| q.min(at)));
    }

    /// The oldest queued send goes out once the one before it was answered.
    pub(super) fn send_queued(&mut self, now: Instant) {
        if self.queued_next_at.is_some_and(|at| at > now) || self.state.phase != Phase::Connected {
            return;
        }
        self.queued_next_at = None;
        if self.state.pending.iter().any(|p| !p.queued) {
            return;
        }
        let Some(index) = self.state.pending.iter().position(|p| p.queued) else {
            return;
        };
        let p = self.state.pending[index].clone();
        if self.send_pending(&p, now).is_err() {
            self.queued_next_at = Some(now + QUEUE_FULL_RETRY);
            return;
        }
        info!(nonce = %p.nonce, "queued send went out");
        self.state.pending[index].queued = false;
    }

    pub(super) fn typing_seen(&mut self, user: UserId, now: Instant) {
        let since = self.state.typing.get(&user).map_or(now, |t| t.since);
        self.state.typing.insert(
            user,
            Typist {
                since,
                until: now + limits::TYPING_EXPIRY,
            },
        );
    }

    pub(super) fn send_failed(&mut self, nonce: &str, e: &ApiError, now: Instant) -> UiEffects {
        let mut fx = UiEffects::default();
        if matches!(e.kind, ApiKind::Network | ApiKind::Timeout) {
            if let Some(p) = self.state.take_pending(nonce) {
                fx.0.push(self.failed_without_answer(p, copy::MESSAGE_NOT_DELIVERED, now));
            }
            return fx;
        }
        let code = match e.kind {
            ApiKind::Server(code) => code,
            _ => ErrorCode::Unknown,
        };
        if let (ErrorCode::RateLimited, Some(wait), Some(p)) = (
            code,
            e.retry_after,
            self.state
                .pending
                .iter_mut()
                .find(|p| p.nonce == nonce && !p.throttled),
        ) {
            debug!(nonce, "send throttled: sending again");
            p.throttled = true;
            p.queued = true;
            self.queue_at(now + wait.min(THROTTLE_RETRY_MAX));
            return fx;
        }
        if let Some(p) = self.state.take_pending(nonce) {
            self.state
                .drafts
                .restore(p.attachments, code == ErrorCode::AttachmentInvalid);
            let issue = Issue::new(send_issue_kind(code), e.message.clone());
            fx.0.push(UiEffect::SendFailed {
                draft: p.draft,
                issue,
            });
        }
        fx
    }

    pub(super) fn search(&mut self, raw_query: String) {
        let query = raw_query.trim().to_owned();
        if query.is_empty() {
            self.clear_search();
            return;
        }
        if query.chars().count() > limits::SEARCH_QUERY_MAX_CHARS {
            self.io.cancel_search();
            self.state.search.query = query;
            self.state.search.results.clear();
            self.state.search.has_more = false;
            self.state.search.loading = false;
            self.state.search.loading_more = false;
            self.state.search.error = Some(format!(
                "Search query is too long (at most {} characters).",
                limits::SEARCH_QUERY_MAX_CHARS
            ));
            return;
        }
        self.state.search.query = query.clone();
        self.state.search.loading = true;
        self.state.search.loading_more = false;
        self.state.search.error = None;
        self.io.run(Op::Search {
            query,
            before: None,
            limit: limits::SEARCH_DEFAULT,
        });
    }

    pub(super) fn search_more(&mut self) {
        if self.state.search.loading
            || self.state.search.loading_more
            || !self.state.search.has_more
            || self.state.search.query.is_empty()
        {
            return;
        }
        let Some(before) = self.state.search.results.last().map(|m| m.id) else {
            return;
        };
        let query = self.state.search.query.clone();
        self.state.search.loading_more = true;
        self.state.search.error = None;
        self.io.run(Op::Search {
            query,
            before: Some(before),
            limit: limits::SEARCH_DEFAULT,
        });
    }

    pub(super) fn clear_search(&mut self) {
        self.io.cancel_search();
        self.state.search = crate::state::SearchState::default();
    }

    pub(super) fn on_searched(
        &mut self,
        query: String,
        before: Option<MessageId>,
        result: Result<MessagePage, ApiError>,
    ) {
        if self.state.search.query != query {
            return;
        }
        self.state.search.loading = false;
        self.state.search.loading_more = false;
        match result {
            Ok(page) => {
                self.state.search.error = None;
                self.state.search.has_more = page.has_more;
                if before.is_none() {
                    self.state.search.results =
                        page.messages.into_iter().map(std::sync::Arc::new).collect();
                } else {
                    for msg in page.messages {
                        if !self.state.search.results.iter().any(|m| m.id == msg.id) {
                            self.state.search.results.push(std::sync::Arc::new(msg));
                        }
                    }
                }
            }
            Err(e) if e.status == Some(404) => {
                // Older servers without `/messages/search` fall back to filtering loaded history.
                let terms: Vec<String> = query
                    .split_whitespace()
                    .map(str::to_lowercase)
                    .filter(|t| !t.is_empty())
                    .collect();
                self.state.search.error = None;
                self.state.search.has_more = false;
                self.state.search.results = self
                    .state
                    .chat
                    .values()
                    .rev()
                    .filter(|m| {
                        let lower = m.content.to_lowercase();
                        terms.iter().all(|t| lower.contains(t.as_str()))
                    })
                    .cloned()
                    .collect();
            }
            Err(e) => {
                warn!(error = %e, "message search failed");
                self.state.search.error = Some(e.message);
            }
        }
    }
}
