//! The OS's word that something in the `custom` folder changed, as one signal. Lobby's own writes
//! into the folder do not count, or each of them would cause another pass.

use std::{path::Path, sync::Arc, time::Duration};

use notify::{
    Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher as _, event::ModifyKind,
};
use tokio::sync::Notify;

use super::GUIDE_FILE;
use crate::commands::keys::KEYS_CHECKED_FILE;

/// How long the folder stays quiet before the files are read: one save is several events.
pub const SETTLE: Duration = Duration::from_millis(100);
/// How often the files are read with no word of a change. It covers an event the OS lost, and a
/// report that was deleted.
pub const CHECK_EVERY: Duration = Duration::from_secs(10);
/// How often they are read when the folder cannot be watched. A save shows within a second.
pub const POLL_EVERY: Duration = Duration::from_millis(500);

/// Dropping this stops the watch.
pub struct FolderWatch {
    _watcher: RecommendedWatcher,
}

impl FolderWatch {
    /// Starts watching `root`. A change that is not Lobby's own wakes `changed`, which keeps one
    /// wake-up for any number of changes before it is taken.
    pub fn start(root: &Path, changed: Arc<Notify>) -> notify::Result<FolderWatch> {
        let mut watcher = notify::recommended_watcher(move |event: notify::Result<Event>| {
            if matters(&event) {
                changed.notify_one();
            }
        })?;
        watcher.watch(root, RecursiveMode::NonRecursive)?;
        Ok(FolderWatch { _watcher: watcher })
    }
}

/// An error says events may have been lost, so it counts. Looking at a file is not a change.
fn matters(event: &notify::Result<Event>) -> bool {
    let Ok(event) = event else {
        return true;
    };
    let touched = match event.kind {
        EventKind::Access(_) => return false,
        EventKind::Modify(ModifyKind::Name(_)) => false,
        EventKind::Modify(_) => true,
        _ => false,
    };
    // Windows says a folder was touched whenever a file in it was made or renamed, and the file's
    // own event says what happened: Lobby's own reports would wake it again.
    let nothing_new = |path: &Path| is_ours(path) || (touched && path.is_dir());
    event.paths.is_empty() || !event.paths.iter().all(|path| nothing_new(path))
}

/// Whether Lobby writes `path`: the guide, a report, or the part of a report on its way.
fn is_ours(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let name = name.strip_suffix(".part").unwrap_or(name);
    [GUIDE_FILE, KEYS_CHECKED_FILE].contains(&name)
}
