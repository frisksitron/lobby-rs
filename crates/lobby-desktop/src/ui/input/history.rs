//! Undo/Redo history with pause-based coalescing.
//!
//! Consecutive single-direction edits (inserts with inserts, deletes with deletes) coalesce into
//! one undo step when separated by at most `group_interval` (default 500 ms). Explicit edits such
//! as paste, cut, or programmatic replacement flush the current group.

use std::time::{Duration, Instant};

/// Default pause that starts a new undo group.
pub const DEFAULT_UNDO_GROUP_INTERVAL: Duration = Duration::from_millis(500);

/// Maximum number of undo steps retained per field.
const DEFAULT_HISTORY_LIMIT: usize = 200;

/// Kind of edit recorded in [`UndoHistory`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditKind {
    Insert,
    Delete,
    Other,
}

/// Complete text and selection snapshot captured before or after an edit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistorySnapshot {
    pub text: String,
    pub anchor: usize,
    pub head: usize,
}

#[derive(Debug, Clone)]
struct UndoEntry {
    before: HistorySnapshot,
    after: HistorySnapshot,
    kind: EditKind,
    timestamp: Instant,
    sealed: bool,
}

/// Bounded undo/redo stack with pause-based coalescing.
#[derive(Debug, Clone)]
pub struct UndoHistory {
    undo_stack: Vec<UndoEntry>,
    redo_stack: Vec<UndoEntry>,
    group_interval: Duration,
    max_entries: usize,
}

impl Default for UndoHistory {
    fn default() -> Self {
        Self::new(DEFAULT_UNDO_GROUP_INTERVAL)
    }
}

impl UndoHistory {
    pub fn new(group_interval: Duration) -> Self {
        Self {
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            group_interval,
            max_entries: DEFAULT_HISTORY_LIMIT,
        }
    }

    pub fn set_group_interval(&mut self, interval: Duration) {
        self.group_interval = interval;
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    /// Closes the latest undo group so the next edit always starts a fresh undo entry.
    pub fn flush_group(&mut self) {
        if let Some(top) = self.undo_stack.last_mut() {
            top.sealed = true;
        }
    }

    /// Records an edit from `before` to `after` occurring at `now`.
    pub fn record(
        &mut self,
        before: HistorySnapshot,
        after: HistorySnapshot,
        kind: EditKind,
        now: Instant,
    ) {
        if before.text == after.text {
            return;
        }
        self.redo_stack.clear();

        let can_coalesce = matches!(kind, EditKind::Insert | EditKind::Delete)
            && self.undo_stack.last().is_some_and(|top| {
                !top.sealed
                    && top.kind == kind
                    && now.saturating_duration_since(top.timestamp) <= self.group_interval
                    && top.after.head == before.head
                    && before.anchor == before.head
            });

        if can_coalesce {
            if let Some(top) = self.undo_stack.last_mut() {
                top.after = after;
                top.timestamp = now;
            }
            return;
        }

        self.undo_stack.push(UndoEntry {
            before,
            after,
            kind,
            timestamp: now,
            sealed: kind == EditKind::Other,
        });
        if self.undo_stack.len() > self.max_entries {
            self.undo_stack.remove(0);
        }
    }

    /// Pops the latest undo step, pushes it to the redo stack, and returns the snapshot to restore.
    pub fn undo(&mut self) -> Option<HistorySnapshot> {
        let mut entry = self.undo_stack.pop()?;
        entry.sealed = true;
        let restore = entry.before.clone();
        self.redo_stack.push(entry);
        Some(restore)
    }

    /// Pops the latest redo step, pushes it back to the undo stack, and returns its snapshot.
    pub fn redo(&mut self) -> Option<HistorySnapshot> {
        let mut entry = self.redo_stack.pop()?;
        entry.sealed = true;
        let restore = entry.after.clone();
        self.undo_stack.push(entry);
        Some(restore)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap(text: &str, pos: usize) -> HistorySnapshot {
        HistorySnapshot {
            text: text.to_owned(),
            anchor: pos,
            head: pos,
        }
    }

    #[test]
    fn coalesces_within_interval_and_splits_after_pause() {
        let mut h = UndoHistory::new(Duration::from_millis(500));
        let t0 = Instant::now();
        h.record(snap("", 0), snap("a", 1), EditKind::Insert, t0);
        h.record(
            snap("a", 1),
            snap("ab", 2),
            EditKind::Insert,
            t0 + Duration::from_millis(200),
        );
        // Pause longer than 500ms starts a new group.
        h.record(
            snap("ab", 2),
            snap("abc", 3),
            EditKind::Insert,
            t0 + Duration::from_millis(800),
        );

        assert_eq!(h.undo(), Some(snap("ab", 2)));
        assert_eq!(h.undo(), Some(snap("", 0)));
        assert_eq!(h.undo(), None);
        assert_eq!(h.redo(), Some(snap("ab", 2)));
        assert_eq!(h.redo(), Some(snap("abc", 3)));
        assert_eq!(h.redo(), None);
    }

    #[test]
    fn separates_insert_delete_and_explicit_edits() {
        let mut h = UndoHistory::new(Duration::from_millis(500));
        let t0 = Instant::now();
        h.record(snap("", 0), snap("hi", 2), EditKind::Insert, t0);
        h.record(
            snap("hi", 2),
            snap("h", 1),
            EditKind::Delete,
            t0 + Duration::from_millis(50),
        );
        h.record(
            snap("h", 1),
            snap("hello", 5),
            EditKind::Other,
            t0 + Duration::from_millis(100),
        );
        h.record(
            snap("hello", 5),
            snap("hello!", 6),
            EditKind::Insert,
            t0 + Duration::from_millis(120),
        );

        assert_eq!(h.undo(), Some(snap("hello", 5)));
        assert_eq!(h.undo(), Some(snap("h", 1)));
        assert_eq!(h.undo(), Some(snap("hi", 2)));
        assert_eq!(h.undo(), Some(snap("", 0)));
    }
}
