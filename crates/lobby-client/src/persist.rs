//! Client-persisted data shapes: Lobbies on this device, settings, window/panel layout, unsent
//! drafts, and `seen` markers. Stored in `<data_dir>/lobby.redb` via [`crate::ClientStore`].

use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::PathBuf,
};

use lobby_protocol::{BlobId, LobbyInfo, LobbyInstanceId, MessageId, NotificationLevel};
use serde::{Deserialize, Serialize};

use crate::{Issue, IssueKind, LobbyOrigin, Settings, copy};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Persisted {
    pub lobbies: Vec<Lobby>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_active: Option<LobbyOrigin>,
    /// The sizes the person dragged resizable panels to, keyed by panel id (`side` for the
    /// member sidebar), in whole design pixels (at a UI scale of 100%); clamped to the window
    /// when shown. A panel with no entry uses its default size.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub node_sizes: BTreeMap<String, u32>,
    /// The nodes the person put away, by id. One comes back at its size in `node_sizes`.
    /// Layout, not a setting: it belongs to this window.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub nodes_away: BTreeSet<String>,
    /// Where the main window was left. `None` is the default, centered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<SavedWindow>,
    #[serde(default, skip_serializing_if = "Settings::is_default")]
    pub settings: Settings,
    /// What was typed in each Lobby's composer and not sent, so a switch or a restart keeps it.
    /// Never holds an empty text.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub unsent: BTreeMap<LobbyOrigin, String>,
    /// The newest Message each Lobby's Member has had in front of them, so the feed can mark what
    /// arrived since on the next start or switch.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub seen: BTreeMap<LobbyOrigin, MessageId>,
    /// Per-Lobby notification level on this device. Absent means [`NotificationLevel::Mentions`].
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub notifications: BTreeMap<LobbyOrigin, NotificationLevel>,
    /// Whether the first-time system notification about closing to the tray has been shown.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tray_notice_shown: bool,
    /// Whether the first-time callout after closing one's own Screen Share preview has been shown.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub share_preview_hint_shown: bool,
}

/// The window's normal (not maximized) rectangle in logical pixels, as GPUI reports it, with
/// whether it was maximized and the display it was on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedWindow {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub maximized: bool,
    /// The display's stable id, not the number GPUI hands out for one run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<String>,
}

/// A Lobby this device has reached, keyed by its origin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lobby {
    pub origin: LobbyOrigin,
    pub instance_id: LobbyInstanceId,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<BlobId>,
    pub upload_max_bytes: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Upserted {
    Same,
    Added,
    Updated,
    /// The origin now answers with another `instanceId`: the Lobby was reset.
    Reset,
}

impl Upserted {
    pub fn changed(self) -> bool {
        self != Upserted::Same
    }
}

impl Persisted {
    pub fn upsert(&mut self, origin: &LobbyOrigin, info: &LobbyInfo) -> Upserted {
        let entry = Lobby {
            origin: origin.clone(),
            instance_id: info.instance_id.clone(),
            name: info.name.as_str().to_owned(),
            icon: info.icon.clone(),
            upload_max_bytes: info.upload_max_bytes,
            capabilities: info.capabilities.clone(),
        };
        match self.lobbies.iter_mut().find(|l| &l.origin == origin) {
            Some(known) if *known == entry => Upserted::Same,
            Some(known) => {
                let reset = known.instance_id != entry.instance_id;
                *known = entry;
                if reset {
                    // Message numbers start again in a reset Lobby.
                    self.seen.remove(origin);
                    Upserted::Reset
                } else {
                    Upserted::Updated
                }
            }
            None => {
                self.lobbies.push(entry);
                Upserted::Added
            }
        }
    }

    pub fn lobby(&self, origin: &LobbyOrigin) -> Option<&Lobby> {
        self.lobbies.iter().find(|l| &l.origin == origin)
    }

    pub fn notification_level(&self, origin: &LobbyOrigin) -> NotificationLevel {
        self.notifications.get(origin).copied().unwrap_or_default()
    }

    /// Sets this device's notification level for `origin`. Returns `true` when it changed.
    pub fn set_notification_level(
        &mut self,
        origin: &LobbyOrigin,
        level: NotificationLevel,
    ) -> bool {
        if self.notification_level(origin) == level {
            return false;
        }
        if level == NotificationLevel::default() {
            self.notifications.remove(origin);
        } else {
            self.notifications.insert(origin.clone(), level);
        }
        true
    }

    /// A Lobby the Member left: it is no longer on this device, and not where it restarts.
    /// `false` if it was not saved.
    pub fn remove(&mut self, origin: &LobbyOrigin) -> bool {
        let before = self.lobbies.len();
        self.lobbies.retain(|l| &l.origin != origin);
        self.unsent.remove(origin);
        self.seen.remove(origin);
        self.notifications.remove(origin);
        if self.last_active.as_ref() == Some(origin) {
            self.last_active = None;
        }
        self.lobbies.len() != before
    }

    pub fn restore_target(&self) -> Option<&Lobby> {
        self.last_active
            .as_ref()
            .and_then(|origin| self.lobby(origin))
            .or_else(|| self.lobbies.first())
    }

    /// A legacy hand-edited file may list an origin twice; the first entry wins.
    pub(crate) fn normalize(&mut self) {
        let mut seen = std::collections::HashSet::new();
        self.lobbies.retain(|l| seen.insert(l.origin.clone()));
        self.settings.normalize();
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PersistError {
    #[error("state store was not valid and was moved to {}: {cause}", moved_to.display())]
    Corrupt { moved_to: PathBuf, cause: String },
    #[error("cannot read the state store: {0}")]
    Read(#[source] io::Error),
    #[error("cannot write the state store: {0}")]
    Write(#[source] io::Error),
}

impl PersistError {
    /// The notification for the person. None of them expire by themselves: they explain why the
    /// Lobbies look the way they do.
    pub fn issue(&self) -> Issue {
        let (kind, message) = match self {
            PersistError::Corrupt { moved_to, .. } => {
                let name = moved_to.file_name().map_or_else(
                    || moved_to.display().to_string(),
                    |n| n.to_string_lossy().into_owned(),
                );
                (IssueKind::StateCorrupt, copy::state_corrupt(&name))
            }
            PersistError::Read(_) => (
                IssueKind::StateReadFailed,
                copy::STATE_NOT_LOADED.to_owned(),
            ),
            PersistError::Write(_) => (
                IssueKind::StateWriteFailed,
                copy::STATE_WRITE_FAILED.to_owned(),
            ),
        };
        Issue::new(kind, message)
    }
}

#[cfg(test)]
mod tests {
    use lobby_protocol::PROTOCOL_VERSION;

    use super::*;
    use crate::HttpPolicy;

    fn origin(s: &str) -> LobbyOrigin {
        LobbyOrigin::parse(s, HttpPolicy::LoopbackOnly).unwrap()
    }

    fn info(name: &str, instance: &str) -> LobbyInfo {
        LobbyInfo {
            instance_id: instance.parse().unwrap(),
            name: name.into(),
            icon: Some("blb_0123456789abcdef01234567".parse().unwrap()),
            upload_max_bytes: 10 * 1024 * 1024,
            magic_code_sends: 3,
            join_requests_enabled: true,
            set_up: true,
            owner: None,
            protocol_version: PROTOCOL_VERSION,
            server_version: "0.2.6".into(),
            capabilities: Vec::new(),
        }
    }

    const A: &str = "lby_aaaaaaaaaaaaaaaaaaaaaaaa";

    #[test]
    fn a_lobby_the_member_left_is_gone_and_the_app_restarts_in_the_next_one() {
        let (one, two) = (origin("https://one.example"), origin("https://two.example"));
        let mut state = Persisted::default();
        state.upsert(&one, &info("One", A));
        state.upsert(&two, &info("Two", "lby_bbbbbbbbbbbbbbbbbbbbbbbb"));
        state.last_active = Some(one.clone());
        assert!(state.remove(&one));
        assert!(
            !state.remove(&one),
            "a second time there is nothing to remove"
        );
        assert_eq!(state.last_active, None);
        assert_eq!(state.restore_target().map(|l| &l.origin), Some(&two));
        assert!(state.remove(&two));
        assert!(state.restore_target().is_none());
    }
}
