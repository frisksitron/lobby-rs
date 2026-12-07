//! Chat feed folding: single-cursor `CHAT_EVENT`s, `ReadySync::{Snapshot, Delta}`, history pages,
//! pending-send settlement, and reaction updates.

use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    sync::Arc,
};

use lobby_protocol::{
    ChatEvent, Message, MessageId, MessagePage, Reaction, ReadySync, SequencedEvent, SyncCursor,
    UserId,
};

use super::{Applied, History, LobbyState, Older, Shared};

/// Whether there is history before the oldest Message of `page`, as the page says.
fn older_after(page: &MessagePage) -> Older {
    if page.has_more {
        Older::Available
    } else {
        Older::Beginning
    }
}

fn apply_reaction(reactions: &mut Vec<Reaction>, user_id: &UserId, emoji: &str, active: bool) {
    if active {
        if let Some(group) = reactions.iter_mut().find(|r| r.emoji == emoji) {
            if !group.users.contains(user_id) {
                group.users.push(user_id.clone());
            }
        } else {
            reactions.push(Reaction {
                emoji: emoji.to_owned(),
                users: vec![user_id.clone()],
            });
        }
    } else if let Some(pos) = reactions.iter().position(|r| r.emoji == emoji) {
        reactions[pos].users.retain(|u| u != user_id);
        if reactions[pos].users.is_empty() {
            reactions.remove(pos);
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct ChatChanges {
    pub upserted: BTreeSet<MessageId>,
    pub deleted: BTreeSet<MessageId>,
}

impl ChatChanges {
    pub fn extend(&mut self, other: ChatChanges) {
        for id in &other.deleted {
            self.upserted.remove(id);
        }
        self.upserted.extend(other.upserted);
        self.deleted.extend(other.deleted);
    }
}

impl LobbyState {
    /// Folds READY's chat sync (`Snapshot` or `Delta`) into the feed and advances `cursor`.
    /// Returns the nonces of pending sends settled by this sync, any newly created Messages, and
    /// the exact Message ids mutated/deleted for persistence.
    pub fn apply_ready_sync(
        &mut self,
        cursor: u64,
        sync: &ReadySync,
    ) -> (Vec<String>, Vec<Message>, ChatChanges) {
        match sync {
            ReadySync::Snapshot { page } => {
                // A new map, not clear(): clearing the shared one would copy it first.
                self.chat = Shared::default();
                self.older = older_after(page);
                let settled = self.merge_page(page);
                self.cursor = cursor;
                self.history = History::Loaded;
                (settled, page.messages.clone(), ChatChanges::default())
            }
            ReadySync::Delta { events } => {
                let mut settled = Vec::new();
                let mut created = Vec::new();
                let mut all_changes = ChatChanges::default();
                for ev in events {
                    let is_new = ev.cursor > self.cursor;
                    let (applied, changes) = self.apply_chat_event(ev);
                    if let Applied::Confirmed { nonce } = applied {
                        settled.push(nonce);
                    }
                    if is_new && let ChatEvent::Created { message } = &ev.event {
                        created.push((**message).clone());
                    }
                    all_changes.extend(changes);
                }
                self.cursor = self.cursor.max(cursor);
                self.history = History::Loaded;
                (settled, created, all_changes)
            }
        }
    }

    /// Folds one ordered `SequencedEvent` (live or from `ReadySync::Delta`) into the feed.
    /// Always checks pending sends by nonce before the cursor guard so duplicate-nonce replays
    /// (carrying their original cursor) still settle the sender's pending send.
    pub fn apply_chat_event(&mut self, ev: &SequencedEvent) -> (Applied, ChatChanges) {
        if ev.cursor <= self.cursor {
            if let ChatEvent::Created { message } = &ev.event
                && let Some(nonce) = self.settle_pending(std::slice::from_ref(message)).pop()
            {
                return (Applied::Confirmed { nonce }, ChatChanges::default());
            }
            return (Applied::Nothing, ChatChanges::default());
        }
        self.cursor = ev.cursor;
        self.fold_chat_event(&ev.event)
    }

    /// Replays buffered events (keyed and ordered by cursor) whose cursor is newer than an
    /// in-flight older page's MVCC snapshot cursor over the Messages that page just inserted, so
    /// stale pages never undo an edit or resurrect a deleted Message.
    pub fn replay_over_older(
        &mut self,
        buffered: &BTreeMap<u64, ChatEvent>,
        page_cursor: u64,
        page_ids: &HashSet<MessageId>,
    ) {
        for (_, event) in buffered.range(page_cursor.saturating_add(1)..) {
            let targets_page = match event {
                ChatEvent::Created { .. } => false,
                ChatEvent::Edited { message_id, .. }
                | ChatEvent::Deleted { message_id }
                | ChatEvent::ReactionSet { message_id, .. } => page_ids.contains(message_id),
            };
            if targets_page {
                let _ = self.fold_chat_event(event);
            }
        }
    }

    fn fold_chat_event(&mut self, event: &ChatEvent) -> (Applied, ChatChanges) {
        match event {
            ChatEvent::Created { message } => {
                self.typing.remove(&message.author.id);
                self.insert_message(message);
                let applied = match self.settle_pending(std::slice::from_ref(message)).pop() {
                    Some(nonce) => Applied::Confirmed { nonce },
                    None => Applied::Nothing,
                };
                let mut changes = ChatChanges::default();
                changes.upserted.insert(message.id);
                (applied, changes)
            }
            ChatEvent::Edited {
                message_id,
                content,
                edited_at,
            } => {
                let mut changes = ChatChanges::default();
                if let Some(m) = self.chat.get_mut(message_id) {
                    let msg = Arc::make_mut(m);
                    if msg.content != *content || msg.edited_at != Some(*edited_at) {
                        msg.content.clone_from(content);
                        msg.edited_at = Some(*edited_at);
                        self.chat_changes += 1;
                    }
                    changes.upserted.insert(*message_id);
                }
                (Applied::Nothing, changes)
            }
            ChatEvent::Deleted { message_id } => {
                let affected = self.remove_message(*message_id);
                let mut changes = ChatChanges::default();
                changes.upserted.extend(affected);
                changes.deleted.insert(*message_id);
                (Applied::Nothing, changes)
            }
            ChatEvent::ReactionSet {
                message_id,
                user_id,
                emoji,
                active,
            } => {
                let mut changes = ChatChanges::default();
                if let Some(m) = self.chat.get_mut(message_id) {
                    let msg = Arc::make_mut(m);
                    let before = msg.reactions.clone();
                    apply_reaction(&mut msg.reactions, user_id, emoji, *active);
                    if msg.reactions != before {
                        self.chat_changes += 1;
                    }
                    changes.upserted.insert(*message_id);
                }
                (Applied::Nothing, changes)
            }
        }
    }

    /// The persisted chat cursor sent on IDENTIFY so READY returns only the delta since.
    /// Returns `None` if deletions emptied the loaded feed while older history still exists, so
    /// reconnect requests a fresh `Snapshot` instead of stranding on an empty feed.
    pub fn sync_cursor(&self) -> Option<SyncCursor> {
        if self.history != History::Loaded
            || (self.chat.is_empty() && self.older == Older::Available)
        {
            return None;
        }
        Some(SyncCursor {
            instance_id: self.lobby.as_ref()?.instance_id.clone(),
            cursor: self.cursor,
        })
    }

    /// Returns the nonces of the sends the page settled.
    pub fn merge_older(&mut self, page: &MessagePage) -> Vec<String> {
        let settled = self.merge_page(page);
        self.older = older_after(page);
        settled
    }

    /// Idempotent by id. Returns the nonces of the sends the page settled.
    pub fn merge_page(&mut self, page: &MessagePage) -> Vec<String> {
        for m in &page.messages {
            self.insert_message(m);
        }
        self.settle_pending(&page.messages)
    }

    fn insert_message(&mut self, m: &Message) {
        let mut m = m.clone();
        // A page can be read before a rename, new avatar, or removal that the roster already has.
        if let Some(member) = self.members.get(&m.author.id) {
            m.author.username = member.username.to_string();
            m.author.avatar = member.avatar.clone();
            if self.lobby.is_some() {
                m.author.deactivated = false;
            }
        } else if self.lobby.is_some() {
            m.author.deactivated = true;
        }
        if let Some(reply) = m.reply_to.as_mut()
            && let Some(author) = reply.author.as_mut()
            && let Some(member) = self.members.get(&author.id)
        {
            author.username = member.username.to_string();
            author.avatar = member.avatar.clone();
        }
        // Read first: a write to the shared Messages copies them, so only a change writes.
        match self.chat.get(&m.id) {
            Some(old) if **old == m => {}
            Some(_) => {
                self.chat.insert(m.id, Arc::new(m));
                self.chat_changes += 1;
            }
            None => {
                self.chat.insert(m.id, Arc::new(m));
            }
        }
    }

    fn remove_message(&mut self, id: MessageId) -> Vec<MessageId> {
        if self.chat.contains_key(&id) {
            self.chat.remove(&id);
            self.chat_changes += 1;
        }
        let affected: Vec<MessageId> = self
            .chat
            .iter()
            .filter_map(|(&mid, m)| {
                m.reply_to
                    .as_ref()
                    .is_some_and(|r| r.id == id && !r.deleted)
                    .then_some(mid)
            })
            .collect();
        for &mid in &affected {
            if let Some(m) = self.chat.get_mut(&mid)
                && let Some(reply) = Arc::make_mut(m).reply_to.as_mut()
            {
                reply.author = None;
                reply.content = None;
                reply.deleted = true;
                self.chat_changes += 1;
            }
        }
        affected
    }

    /// Drops this Member's pending sends that `messages` carry and returns their nonces. The
    /// Lobby keys a send by author and nonce, so another Member's Message with the same nonce
    /// settles nothing.
    fn settle_pending(&mut self, messages: &[Message]) -> Vec<String> {
        let mut settled = Vec::new();
        let me = self.me.as_ref();
        self.pending.retain(|p| {
            let carried = messages
                .iter()
                .any(|m| Some(&m.author.id) == me && m.nonce == p.nonce);
            if carried {
                settled.push(p.nonce.clone());
            }
            !carried
        });
        settled
    }
}
