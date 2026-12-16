//! `messages` and `chat_events`: the Lobby's single Chat and its monotonic sync log. A deleted
//! Message keeps its tombstone row so a resend of its nonce still sees it.

use lobby_protocol::{
    AuthorRef, BlobId, ChatCursor, ChatEvent, Message, MessageId, MessagePage, Nonce, Reaction,
    ReactionEmoji, ReplyRef, SequencedEvent, SyncCursor, UnixMs, UserId, limits,
};
use redb::{ReadableTable as _, WriteTransaction};
use tracing::warn;

use super::{
    Db, DbError, blobs, codec,
    schema::{
        BLOBS, CHAT_EVENTS, LOBBY_SETTINGS, MESSAGES, MESSAGES_BY_NONCE, META, META_NEXT_CURSOR,
        META_NEXT_SEQ, MessageRow, SETTINGS_KEY, USERS, UserRow, bump_meta_u64, read_meta_u64,
    },
    users,
};
use crate::blobs::BlobFiles;

pub fn current_cursor(db: &Db) -> Result<u64, DbError> {
    let tx = db.read()?;
    let meta = tx.open_table(META)?;
    read_meta_u64(&meta, META_NEXT_CURSOR)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredMessage {
    pub cursor: u64,
    pub message: Message,
}

impl StoredMessage {
    pub fn into_event(self) -> SequencedEvent {
        SequencedEvent {
            cursor: ChatCursor::new(self.cursor),
            event: ChatEvent::Created {
                message: Box::new(self.message),
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Inserted {
    New(StoredMessage),
    /// `(author, nonce)` was stored before: the stored Message and its original cursor, for the
    /// sender only.
    Duplicate(StoredMessage),
    /// `(author, nonce)` was stored and deleted since. Nothing stored.
    Deleted,
    /// One or more attachment ids were another Member's, expired, or already claimed.
    AttachmentsUnavailable,
    /// The author is no longer an active Member.
    AuthorRemoved,
    /// `reply_to` points to a Message that does not exist or was deleted.
    ReplyMissing,
}

/// Inserts a new Message and appends its `ChatEvent::Created` in the caller's write transaction.
/// If this returns anything other than `Inserted::New`, the caller does not commit `tx`.
pub fn insert(
    tx: &WriteTransaction,
    author: &UserId,
    content: &str,
    nonce: &str,
    attachments: &[BlobId],
    reply_to: Option<MessageId>,
    now: UnixMs,
) -> Result<Inserted, DbError> {
    if users::active_profile(tx, author)?.is_none() {
        return Ok(Inserted::AuthorRemoved);
    }
    if let Some(target) = reply_to {
        let messages = MESSAGES.open_write(tx)?;
        let exists = MESSAGES
            .get_in(&messages, target.get())?
            .is_some_and(|r| r.deleted_at.is_none());
        if !exists {
            return Ok(Inserted::ReplyMissing);
        }
    }
    // Check duplicate `(author, nonce)` before claiming blobs so resends replay cleanly even
    // after the original blobs were claimed.
    let existing_id = {
        let by_nonce = tx.open_table(MESSAGES_BY_NONCE)?;
        by_nonce.get((author.as_str(), nonce))?.map(|v| v.value())
    };
    if let Some(id) = existing_id {
        let messages = MESSAGES.open_write(tx)?;
        let Some(row) = MESSAGES.get_in(&messages, id)? else {
            return Ok(Inserted::Deleted);
        };
        if row.deleted_at.is_some() {
            return Ok(Inserted::Deleted);
        }
        let cursor = row.created_cursor;
        let users_t = USERS.open_write(tx)?;
        let blobs_t = BLOBS.open_write(tx)?;
        let message = hydrate_row(&row, &users_t, &blobs_t, &messages)?;
        return Ok(Inserted::Duplicate(StoredMessage { cursor, message }));
    }

    let raw_seq = bump_meta_u64(tx, META_NEXT_SEQ)?;
    let id = MessageId::new(i64::try_from(raw_seq).map_err(|e| DbError::Corrupt(e.to_string()))?)
        .map_err(|e| DbError::Corrupt(e.to_string()))?;
    if !attachments.is_empty() && !blobs::claim(tx, id, attachments, author, now)? {
        return Ok(Inserted::AttachmentsUnavailable);
    }
    let cursor = bump_meta_u64(tx, META_NEXT_CURSOR)?;
    let row = MessageRow {
        id,
        author_id: author.clone(),
        content: content.to_owned(),
        reply_to,
        nonce: nonce.to_owned(),
        created_at: now,
        edited_at: None,
        deleted_at: None,
        created_cursor: cursor,
        attachment_ids: attachments.to_vec(),
        reactions: Vec::new(),
    };
    {
        let mut by_nonce = tx.open_table(MESSAGES_BY_NONCE)?;
        by_nonce.insert((author.as_str(), nonce), id.get())?;
    }
    let message = {
        let mut messages = MESSAGES.open_write(tx)?;
        MESSAGES.insert_in(&mut messages, id.get(), &row)?;
        let users_t = USERS.open_write(tx)?;
        let blobs_t = BLOBS.open_write(tx)?;
        hydrate_row(&row, &users_t, &blobs_t, &messages)?
    };
    let event = ChatEvent::Created {
        message: Box::new(message.clone()),
    };
    append_event(tx, cursor, &event)?;
    Ok(Inserted::New(StoredMessage { cursor, message }))
}

/// Why an edit or a delete changed nothing. Nothing was written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotChanged {
    /// No such Message, or it was deleted.
    Missing,
    NotAuthor,
    /// The author is no longer an active Member.
    AuthorRemoved,
}

fn check_author(
    tx: &WriteTransaction,
    author: &UserId,
    id: MessageId,
) -> Result<Result<MessageRow, NotChanged>, DbError> {
    if users::active_profile(tx, author)?.is_none() {
        return Ok(Err(NotChanged::AuthorRemoved));
    }
    let messages = MESSAGES.open_write(tx)?;
    let Some(row) = MESSAGES.get_in(&messages, id.get())? else {
        return Ok(Err(NotChanged::Missing));
    };
    if row.deleted_at.is_some() {
        return Ok(Err(NotChanged::Missing));
    }
    if &row.author_id != author {
        return Ok(Err(NotChanged::NotAuthor));
    }
    Ok(Ok(row))
}

pub fn edit(
    tx: &WriteTransaction,
    author: &UserId,
    id: MessageId,
    content: &str,
    now: UnixMs,
) -> Result<Result<SequencedEvent, NotChanged>, DbError> {
    let mut row = match check_author(tx, author, id)? {
        Ok(row) => row,
        Err(no) => return Ok(Err(no)),
    };
    row.content = content.to_owned();
    row.edited_at = Some(now);
    {
        let mut messages = MESSAGES.open_write(tx)?;
        MESSAGES.insert_in(&mut messages, row.id.get(), &row)?;
    }
    let cursor = bump_meta_u64(tx, META_NEXT_CURSOR)?;
    scrub_edited_events(tx, id, row.created_cursor, &row.content, now)?;
    let event = ChatEvent::Edited {
        message_id: id,
        content: row.content,
        edited_at: now,
    };
    append_event(tx, cursor, &event)?;
    Ok(Ok(SequencedEvent {
        cursor: ChatCursor::new(cursor),
        event,
    }))
}

#[derive(Debug)]
pub struct Deleted {
    /// For the caller to discard after the commit.
    pub files: Vec<BlobFiles>,
    pub event: SequencedEvent,
}

pub fn delete(
    tx: &WriteTransaction,
    author: &UserId,
    id: MessageId,
    now: UnixMs,
) -> Result<Result<Deleted, NotChanged>, DbError> {
    let mut row = match check_author(tx, author, id)? {
        Ok(row) => row,
        Err(no) => return Ok(Err(no)),
    };
    let files = blobs::take_of_message(tx, &row.attachment_ids)?;
    row.content.clear();
    row.deleted_at = Some(now);
    row.attachment_ids.clear();
    row.reactions.clear();
    {
        let mut messages = MESSAGES.open_write(tx)?;
        MESSAGES.insert_in(&mut messages, row.id.get(), &row)?;
    }
    let cursor = bump_meta_u64(tx, META_NEXT_CURSOR)?;
    scrub_deleted_events(tx, id, row.created_cursor)?;
    let event = ChatEvent::Deleted { message_id: id };
    append_event(tx, cursor, &event)?;
    Ok(Ok(Deleted {
        files,
        event: SequencedEvent {
            cursor: ChatCursor::new(cursor),
            event,
        },
    }))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReactionRefused {
    Missing,
    AuthorRemoved,
    TooManyReactions,
}

/// Idempotently adds (`active = true`) or removes (`active = false`) a Member's reaction on a
/// Message. Returns `Ok(Ok(Some(event)))` when the reaction set changed, or `Ok(Ok(None))` when
/// already in the requested state.
pub fn set_reaction(
    tx: &WriteTransaction,
    user: &UserId,
    id: MessageId,
    emoji: &str,
    active: bool,
) -> Result<Result<Option<SequencedEvent>, ReactionRefused>, DbError> {
    if users::active_profile(tx, user)?.is_none() {
        return Ok(Err(ReactionRefused::AuthorRemoved));
    }
    let mut row = {
        let messages = MESSAGES.open_write(tx)?;
        let Some(row) = MESSAGES.get_in(&messages, id.get())? else {
            return Ok(Err(ReactionRefused::Missing));
        };
        if row.deleted_at.is_some() {
            return Ok(Err(ReactionRefused::Missing));
        }
        row
    };
    let changed = if active {
        if let Some(group) = row.reactions.iter_mut().find(|r| r.emoji == emoji) {
            if group.users.contains(user) {
                false
            } else {
                group.users.push(user.clone());
                true
            }
        } else {
            if row.reactions.len() >= limits::REACTIONS_PER_MESSAGE_MAX {
                return Ok(Err(ReactionRefused::TooManyReactions));
            }
            row.reactions.push(Reaction {
                emoji: ReactionEmoji::from(emoji),
                users: vec![user.clone()],
            });
            true
        }
    } else if let Some(pos) = row.reactions.iter().position(|r| r.emoji == emoji) {
        let before = row.reactions[pos].users.len();
        row.reactions[pos].users.retain(|u| u != user);
        let removed = row.reactions[pos].users.len() != before;
        if row.reactions[pos].users.is_empty() {
            row.reactions.remove(pos);
        }
        removed
    } else {
        false
    };
    if !changed {
        return Ok(Ok(None));
    }
    {
        let mut messages = MESSAGES.open_write(tx)?;
        MESSAGES.insert_in(&mut messages, row.id.get(), &row)?;
    }
    let cursor = bump_meta_u64(tx, META_NEXT_CURSOR)?;
    let event = ChatEvent::ReactionSet {
        message_id: id,
        user_id: user.clone(),
        emoji: ReactionEmoji::from(emoji),
        active,
    };
    append_event(tx, cursor, &event)?;
    Ok(Ok(Some(SequencedEvent {
        cursor: ChatCursor::new(cursor),
        event,
    })))
}

fn append_event(tx: &WriteTransaction, cursor: u64, event: &ChatEvent) -> Result<(), DbError> {
    let mut events = CHAT_EVENTS.open_write(tx)?;
    CHAT_EVENTS.insert_in(&mut events, cursor, event)
}

/// Scrubs pre-edit content from any retained `Created`/`Edited` events for `id` so old text never
/// remains on disk or crosses the wire in a future `ReadySync::Delta`.
fn scrub_edited_events(
    tx: &WriteTransaction,
    id: MessageId,
    from_cursor: u64,
    new_content: &str,
    edited_at: UnixMs,
) -> Result<(), DbError> {
    let mut events = CHAT_EVENTS.open_write(tx)?;
    let mut to_update: Vec<(u64, ChatEvent)> = Vec::new();
    let mut to_remove: Vec<u64> = Vec::new();
    for entry in events.range(from_cursor..)? {
        let (k, v) = entry?;
        let mut ev = match codec::decode::<ChatEvent>(v.value()) {
            Ok(ev) => ev,
            Err(e) => {
                warn!(cursor = k.value(), error = %e, "corrupt chat_events entry during edit scrub");
                continue;
            }
        };
        match &mut ev {
            ChatEvent::Created { message } if message.id == id => {
                message.content = new_content.to_owned();
                message.edited_at = Some(edited_at);
                to_update.push((k.value(), ev));
            }
            ChatEvent::Edited { message_id, .. } if *message_id == id => {
                to_remove.push(k.value());
            }
            _ => {}
        }
    }
    for (k, ev) in to_update {
        CHAT_EVENTS.insert_in(&mut events, k, &ev)?;
    }
    for k in to_remove {
        events.remove(k)?;
    }
    Ok(())
}

/// Removes all retained events for a deleted Message and blanks any `ReplyRef` snippet quoting it
/// in later `Created` events so deleted text never lingers on disk or replays in a Delta.
fn scrub_deleted_events(
    tx: &WriteTransaction,
    id: MessageId,
    from_cursor: u64,
) -> Result<(), DbError> {
    let mut events = CHAT_EVENTS.open_write(tx)?;
    let mut to_remove: Vec<u64> = Vec::new();
    let mut to_update: Vec<(u64, ChatEvent)> = Vec::new();
    for entry in events.range(from_cursor..)? {
        let (k, v) = entry?;
        let mut ev = match codec::decode::<ChatEvent>(v.value()) {
            Ok(ev) => ev,
            Err(e) => {
                warn!(cursor = k.value(), error = %e, "corrupt chat_events entry during delete scrub");
                continue;
            }
        };
        match &mut ev {
            ChatEvent::Created { message } if message.id == id => {
                to_remove.push(k.value());
            }
            ChatEvent::Created { message } => {
                if let Some(reply) = message.reply_to.as_deref_mut()
                    && reply.id == id
                    && !reply.deleted
                {
                    reply.deleted = true;
                    reply.content = None;
                    reply.author = None;
                    to_update.push((k.value(), ev));
                }
            }
            ChatEvent::Edited { message_id, .. }
            | ChatEvent::Deleted { message_id }
            | ChatEvent::ReactionSet { message_id, .. }
                if *message_id == id =>
            {
                to_remove.push(k.value());
            }
            _ => {}
        }
    }
    for (k, ev) in to_update {
        CHAT_EVENTS.insert_in(&mut events, k, &ev)?;
    }
    for k in to_remove {
        events.remove(k)?;
    }
    Ok(())
}

/// Deletes `chat_events` older than the `SYNC_DELTA_MAX` window: anything older is never served as
/// a delta and would be dead weight.
pub fn prune_events(tx: &WriteTransaction) -> Result<u64, DbError> {
    let current = {
        let meta = tx.open_table(META)?;
        read_meta_u64(&meta, META_NEXT_CURSOR)?
    };
    let cutoff = current.saturating_sub(limits::SYNC_DELTA_MAX as u64);
    if cutoff == 0 {
        return Ok(0);
    }
    let mut events = CHAT_EVENTS.open_write(tx)?;
    let mut to_remove = Vec::new();
    for entry in events.range(..=cutoff)? {
        let (k, _) = entry?;
        to_remove.push(k.value());
        if to_remove.len() >= super::admission::CLEANUP_BATCH {
            break;
        }
    }
    for k in &to_remove {
        events.remove(*k)?;
    }
    Ok(to_remove.len() as u64)
}

/// How an SSE `ready` snapshot catches up chat history from the database read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncMode {
    /// Client had no usable `Last-Event-ID` or fell behind; client will fetch `GET /messages`.
    Reset,
    /// Every chat event strictly after the client's cursor, oldest first.
    Delta { events: Vec<SequencedEvent> },
}

/// One MVCC read for SSE `ready`: either a delta of missed events or a reset signal, paired with
/// the exact cursor of the snapshot.
pub struct SyncRead {
    pub cursor: u64,
    pub sync: SyncMode,
}

/// Maximum raw CBOR byte size of events replayed in one `SyncMode::Delta`; larger bursts fall
/// back to `SyncMode::Reset`.
const READY_DELTA_MAX_BYTES: usize = 4 * 1024 * 1024;

pub fn ready_sync(db: &Db, client_sync: Option<&SyncCursor>) -> Result<SyncRead, DbError> {
    let tx = db.read()?;
    let meta = tx.open_table(META)?;
    let current = read_meta_u64(&meta, META_NEXT_CURSOR)?;
    let settings = LOBBY_SETTINGS
        .get_read(&tx, SETTINGS_KEY)?
        .ok_or_else(|| DbError::Corrupt("missing lobby_settings row".into()))?;
    let instance = &settings.instance_id;

    if let Some(c) = client_sync
        && &c.instance_id == instance
        && c.cursor <= current
        && (current - c.cursor) <= limits::SYNC_DELTA_MAX as u64
    {
        let events_table = CHAT_EVENTS.open_read(&tx)?;
        let mut events = Vec::with_capacity((current - c.cursor) as usize);
        let mut total_bytes = 0usize;
        let mut delta_ok = true;
        if c.cursor < current {
            for entry in events_table.range((c.cursor + 1)..=current)? {
                let (k, v) = entry?;
                total_bytes = total_bytes.saturating_add(v.value().len());
                if total_bytes > READY_DELTA_MAX_BYTES {
                    delta_ok = false;
                    break;
                }
                match codec::decode::<ChatEvent>(v.value()) {
                    Ok(event) => events.push(SequencedEvent {
                        cursor: ChatCursor::new(k.value()),
                        event,
                    }),
                    Err(e) => {
                        warn!(cursor = k.value(), error = %e, "chat_events decode failed; falling back to reset");
                        delta_ok = false;
                        break;
                    }
                }
            }
        }
        if delta_ok {
            return Ok(SyncRead {
                cursor: current,
                sync: SyncMode::Delta { events },
            });
        }
    }

    Ok(SyncRead {
        cursor: current,
        sync: SyncMode::Reset,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Latest,
    Before(MessageId),
}

/// One page, ascending by id, with `has_more` and the MVCC snapshot's chat cursor.
pub fn page(db: &Db, page: Page, limit: u8) -> Result<MessagePage, DbError> {
    let tx = db.read()?;
    let meta = tx.open_table(META)?;
    let cursor = read_meta_u64(&meta, META_NEXT_CURSOR)?;
    let (messages, has_more) = read_page(&tx, page, limit)?;
    Ok(MessagePage {
        messages,
        has_more,
        cursor: ChatCursor::new(cursor),
    })
}

/// One non-deleted Message by id, for push wake-up hydration.
pub fn get(db: &Db, id: MessageId) -> Result<Option<Message>, DbError> {
    let tx = db.read()?;
    let messages_t = MESSAGES.open_read(&tx)?;
    let Some(row) = MESSAGES.get_in(&messages_t, id.get())? else {
        return Ok(None);
    };
    if row.deleted_at.is_some() {
        return Ok(None);
    }
    let users_t = USERS.open_read(&tx)?;
    let blobs_t = BLOBS.open_read(&tx)?;
    Ok(Some(hydrate_row(&row, &users_t, &blobs_t, &messages_t)?))
}

fn read_page(
    tx: &redb::ReadTransaction,
    page: Page,
    limit: u8,
) -> Result<(Vec<Message>, bool), DbError> {
    let messages_t = MESSAGES.open_read(tx)?;
    let users_t = USERS.open_read(tx)?;
    let blobs_t = BLOBS.open_read(tx)?;
    let want = usize::from(limit);
    let mut rows = Vec::with_capacity(want + 1);
    let iter = match page {
        Page::Latest => messages_t.range(..)?,
        Page::Before(id) => messages_t.range(..id.get())?,
    };
    for entry in iter.rev() {
        let (_, v) = entry?;
        let row: MessageRow = codec::decode(v.value())?;
        if row.deleted_at.is_some() {
            continue;
        }
        rows.push(row);
        if rows.len() > want {
            break;
        }
    }
    let has_more = rows.len() > want;
    rows.truncate(want);
    rows.reverse();
    let mut out = Vec::with_capacity(rows.len());
    for row in &rows {
        out.push(hydrate_row(row, &users_t, &blobs_t, &messages_t)?);
    }
    Ok((out, has_more))
}

/// Full-text search over active Messages, newest first, and whether older matches exist.
/// Splits the query on whitespace and requires every non-empty term containing an alphanumeric
/// character to match case-insensitively inside the Message content.
pub fn search(
    db: &Db,
    raw_query: &str,
    author: Option<&UserId>,
    before: Option<MessageId>,
    limit: u8,
) -> Result<MessagePage, DbError> {
    let tx = db.read()?;
    let meta = tx.open_table(META)?;
    let cursor = read_meta_u64(&meta, META_NEXT_CURSOR)?;
    let terms = search_terms(raw_query);
    if terms.is_empty() {
        return Ok(MessagePage {
            messages: Vec::new(),
            has_more: false,
            cursor: ChatCursor::new(cursor),
        });
    }
    let messages_t = MESSAGES.open_read(&tx)?;
    let users_t = USERS.open_read(&tx)?;
    let blobs_t = BLOBS.open_read(&tx)?;
    let want = usize::from(limit);
    let mut matched = Vec::with_capacity(want + 1);
    let iter = match before {
        Some(id) => messages_t.range(..id.get())?,
        None => messages_t.range(..)?,
    };
    for entry in iter.rev() {
        let (_, v) = entry?;
        let row: MessageRow = codec::decode(v.value())?;
        if row.deleted_at.is_some() || row.content.is_empty() {
            continue;
        }
        if let Some(a) = author
            && &row.author_id != a
        {
            continue;
        }
        let hay = row.content.to_lowercase();
        if terms.iter().all(|t| hay.contains(t.as_str())) {
            matched.push(row);
            if matched.len() > want {
                break;
            }
        }
    }
    let has_more = matched.len() > want;
    matched.truncate(want);
    let mut out = Vec::with_capacity(matched.len());
    for row in &matched {
        out.push(hydrate_row(row, &users_t, &blobs_t, &messages_t)?);
    }
    Ok(MessagePage {
        messages: out,
        has_more,
        cursor: ChatCursor::new(cursor),
    })
}

fn search_terms(raw: &str) -> Vec<String> {
    let mut terms = Vec::new();
    for term in raw.split_whitespace() {
        let clean: String = term
            .chars()
            .filter(|c| !c.is_control())
            .collect::<String>()
            .to_lowercase();
        if clean.chars().any(char::is_alphanumeric) {
            terms.push(clean);
        }
    }
    terms
}

fn hydrate_row(
    row: &MessageRow,
    users_t: &impl redb::ReadableTable<&'static str, &'static [u8]>,
    blobs_t: &impl redb::ReadableTable<&'static str, &'static [u8]>,
    messages_t: &impl redb::ReadableTable<i64, &'static [u8]>,
) -> Result<Message, DbError> {
    let id = row.id;
    let author = author_ref(users_t, &row.author_id)?;
    let mut attachments = Vec::with_capacity(row.attachment_ids.len());
    for blob_id in &row.attachment_ids {
        if let Some(blob) = BLOBS.get_in(blobs_t, blob_id.as_str())? {
            attachments.push(blobs::row_to_attachment(&blob));
        }
    }
    let reply_to = match row.reply_to {
        Some(target) => {
            let reply = match MESSAGES.get_in(messages_t, target.get())? {
                Some(ref r) if r.deleted_at.is_none() => ReplyRef {
                    id: target,
                    author: Some(author_ref(users_t, &r.author_id)?),
                    content: Some(truncate_snippet(
                        &r.content,
                        limits::REPLY_SNIPPET_MAX_CHARS,
                    )),
                    deleted: false,
                },
                _ => ReplyRef {
                    id: target,
                    author: None,
                    content: None,
                    deleted: true,
                },
            };
            Some(Box::new(reply))
        }
        None => None,
    };
    let nonce = Nonce::try_from(row.nonce.clone()).map_err(|e| DbError::Corrupt(e.to_string()))?;
    Ok(Message {
        id,
        author,
        content: row.content.clone(),
        attachments,
        reply_to,
        reactions: row.reactions.clone(),
        nonce,
        created_at: row.created_at,
        edited_at: row.edited_at,
    })
}

fn author_ref(
    users_t: &impl redb::ReadableTable<&'static str, &'static [u8]>,
    id: &UserId,
) -> Result<AuthorRef, DbError> {
    let user: UserRow = USERS
        .get_in(users_t, id.as_str())?
        .ok_or_else(|| DbError::Corrupt(format!("missing author {id}")))?;
    Ok(AuthorRef {
        id: user.id,
        username: user.username.as_str().to_owned(),
        avatar: user.avatar_blob_id,
        deactivated: user.deactivated_at.is_some(),
    })
}

fn truncate_snippet(text: &str, max_chars: usize) -> String {
    let single_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = single_line.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    let rest: &str = chars.as_str();
    if rest.is_empty() {
        return head;
    }
    let clean = trim_split_emote(&head, rest);
    format!("{clean}…")
}

/// If a character cap landed inside a `:name:` emote token, backs up to before the opening `:` so
/// reply previews never show a half-cut `:peepoGigg…`.
fn trim_split_emote<'a>(head: &'a str, rest: &str) -> &'a str {
    let is_emote_char = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    let Some(colon) = head.rfind(':') else {
        return head;
    };
    let head_tail = &head[colon + 1..];
    if !head_tail.chars().all(is_emote_char) {
        return head;
    }
    let rest_len = rest.find(|c| !is_emote_char(c)).unwrap_or(rest.len());
    let closes_emote =
        rest.as_bytes().get(rest_len) == Some(&b':') && (!head_tail.is_empty() || rest_len > 0);
    if closes_emote {
        head[..colon].trim_end()
    } else {
        head
    }
}
