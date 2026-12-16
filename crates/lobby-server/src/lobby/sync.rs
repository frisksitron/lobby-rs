//! Recent chat event ring buffer for topping up SSE `register_sse` snapshots without gaps, plus
//! in-memory scrubbing that mirrors `db::messages` on edits and deletes.

use std::collections::VecDeque;

use lobby_protocol::{ChatCursor, ChatEvent, ReadySync, SequencedEvent};

use crate::db::messages::{SyncMode, SyncRead};

/// Recent chat events held in memory so `register_sse` can top up any events committed during the
/// brief window between reading the DB snapshot and registering the SSE connection.
pub(super) const RECENT_EVENTS_MAX: usize = 512;

pub(super) struct RecentEvents {
    cursor: u64,
    /// Highest cursor evicted from `events` (or the startup cursor); any `sync.cursor` below this
    /// cannot be topped up from RAM without a gap.
    floor: u64,
    events: VecDeque<SequencedEvent>,
}

impl RecentEvents {
    pub(super) fn new(seed_cursor: u64) -> Self {
        Self {
            cursor: seed_cursor,
            floor: seed_cursor,
            events: VecDeque::new(),
        }
    }

    #[cfg(test)]
    pub(super) fn cursor(&self) -> u64 {
        self.cursor
    }

    pub(super) fn is_stale(&self, sync_cursor: u64) -> bool {
        self.cursor > sync_cursor && sync_cursor < self.floor
    }

    pub(super) fn push(&mut self, ev: SequencedEvent) {
        let cursor = ev.cursor.get();
        self.cursor = self.cursor.max(cursor);
        scrub_recent_events(&mut self.events, &ev.event);
        if self.events.len() == RECENT_EVENTS_MAX
            && let Some(evicted) = self.events.pop_front()
        {
            self.floor = self.floor.max(evicted.cursor.get());
        }
        self.events.push_back(ev);
    }

    /// Combines a DB `SyncRead` with any events committed in RAM since that snapshot, returning
    /// `(ready_cursor, ready_sync, replay_events, replay_through)`.
    pub(super) fn resolve_sync(
        &self,
        sync: SyncRead,
    ) -> (u64, ReadySync, Vec<SequencedEvent>, u64) {
        let mut trailing = Vec::new();
        if self.cursor > sync.cursor {
            for ev in &self.events {
                if ev.cursor.get() > sync.cursor {
                    trailing.push(ev.clone());
                }
            }
        }
        let ready_cursor = self.cursor.max(sync.cursor);
        let (ready_sync, replay_events, replay_through) = match sync.sync {
            SyncMode::Delta { mut events }
                if events.len() + trailing.len() <= lobby_protocol::limits::SYNC_DELTA_MAX =>
            {
                events.extend(trailing);
                (
                    ReadySync::Delta {
                        through: ChatCursor::new(ready_cursor),
                    },
                    events,
                    ready_cursor,
                )
            }
            _ => (ReadySync::Reset, Vec::new(), 0),
        };
        (ready_cursor, ready_sync, replay_events, replay_through)
    }
}

/// Mirrors `db::messages` scrubbing inside `RecentEvents` so edited/deleted text cannot cross the
/// wire via the `register_sse` top-up window after being scrubbed on disk.
fn scrub_recent_events(recent: &mut VecDeque<SequencedEvent>, incoming: &ChatEvent) {
    match incoming {
        ChatEvent::Edited {
            message_id,
            content,
            edited_at,
        } => {
            recent.retain(|ev| {
                !matches!(&ev.event, ChatEvent::Edited { message_id: mid, .. } if mid == message_id)
            });
            for ev in recent.iter_mut() {
                if let ChatEvent::Created { message } = &mut ev.event
                    && message.id == *message_id
                {
                    message.content.clone_from(content);
                    message.edited_at = Some(*edited_at);
                }
            }
        }
        ChatEvent::Deleted { message_id } => {
            recent.retain(|ev| match &ev.event {
                ChatEvent::Created { message } => message.id != *message_id,
                ChatEvent::Edited {
                    message_id: mid, ..
                }
                | ChatEvent::ReactionSet {
                    message_id: mid, ..
                } => mid != message_id,
                ChatEvent::Deleted { .. } | ChatEvent::Unknown => true,
            });
            for ev in recent.iter_mut() {
                if let ChatEvent::Created { message } = &mut ev.event
                    && let Some(reply) = message.reply_to.as_mut()
                    && reply.id == *message_id
                {
                    reply.author = None;
                    reply.content = None;
                    reply.deleted = true;
                }
            }
        }
        ChatEvent::Created { .. } | ChatEvent::ReactionSet { .. } | ChatEvent::Unknown => {}
    }
}
