//! `Lobbies`: the Lobbies on this device as an entity backed by `lobby.redb`.
//!
//! Mutations update in-memory [`Persisted`] immediately and flush to [`ClientStore`] on the
//! background executor with a monotonic generation guard so the UI thread never blocks on an fsync
//! and an older background write can never overwrite a Quit flush or Sign Out clear. Rapid inputs
//! (`seen`, `settings` sliders, `window`, `node_sizes`, `unsent`) coalesce over [`SAVE_DEBOUNCE`],
//! and the Quit flow flushes synchronously ([`Lobbies::flush_now`]).

use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    path::PathBuf,
    time::Duration,
};

use gpui_kit::{Context, EventEmitter, Hsla, SharedString, Task};
use lobby_client::{
    ClientStore, Issue, Lobby, LobbyOrigin, PersistError, Persisted, SavedWindow, Settings,
    Upserted,
};
use lobby_protocol::{LobbyInfo, MessageId, NotificationLevel};
use tracing::{info, warn};

use crate::components::{
    SwitcherCurrent, SwitcherEntry, mark_color, mark_slots, shown_address, slot_color,
};

pub const SAVE_DEBOUNCE: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LobbiesEvent {
    SaveFailed(Issue),
    SettingsChanged,
}

pub struct Lobbies {
    store: ClientStore,
    state: Persisted,
    dirty: bool,
    generation: u64,
    pending_cache_clears: BTreeSet<LobbyOrigin>,
    save_timer: Option<Task<()>>,
    saving: Option<Task<()>>,
    /// Never written: the token store is the truth; this only lets the switcher say which Lobbies
    /// will ask for a Sign In.
    signed_in: HashSet<LobbyOrigin>,
    kept_file: Option<PathBuf>,
}

impl EventEmitter<LobbiesEvent> for Lobbies {}

impl Lobbies {
    pub fn new(store: ClientStore, state: Persisted) -> Self {
        Self {
            store,
            state,
            dirty: false,
            generation: 0,
            pending_cache_clears: BTreeSet::new(),
            save_timer: None,
            saving: None,
            signed_in: HashSet::new(),
            kept_file: None,
        }
    }

    pub fn with_startup(mut self, signed_in: HashSet<LobbyOrigin>, kept: Option<PathBuf>) -> Self {
        self.signed_in = signed_in;
        self.kept_file = kept;
        self
    }

    pub fn store(&self) -> &ClientStore {
        &self.store
    }

    pub fn kept_file(&self) -> Option<&PathBuf> {
        self.kept_file.as_ref()
    }

    pub fn is_signed_in(&self, origin: &LobbyOrigin) -> bool {
        self.signed_in.contains(origin)
    }

    pub fn set_signed_in(&mut self, origin: &LobbyOrigin, signed_in: bool, cx: &mut Context<Self>) {
        let changed = if signed_in {
            self.signed_in.insert(origin.clone())
        } else {
            self.signed_in.remove(origin)
        };
        if changed {
            cx.notify();
        }
    }

    pub fn color_of(&self, origin: &LobbyOrigin) -> Hsla {
        let lobbies = self.list();
        match lobbies.iter().position(|l| &l.origin == origin) {
            Some(ix) => slot_color(mark_slots(lobbies.iter().map(|l| l.origin.as_str()))[ix]),
            None => mark_color(origin.as_str()),
        }
    }

    /// The name the Lobby gave itself just now (`live`) when it has one, else the one saved.
    pub fn name_or<'a>(&'a self, origin: &LobbyOrigin, live: Option<&'a str>) -> Option<&'a str> {
        let named = |n: &&str| !n.trim().is_empty();
        live.filter(named)
            .or_else(|| self.get(origin).map(|l| l.name.as_str()).filter(named))
    }

    /// [`Self::name_or`], or the address when the Lobby never gave a name.
    pub fn display_name(&self, origin: &LobbyOrigin, live: Option<&str>) -> String {
        self.name_or(origin, live)
            .map_or_else(|| shown_address(origin).to_string(), str::to_owned)
    }

    /// The switcher's rows. With no current Lobby (the URL step) the last active one gets a muted
    /// dot, since its address is the one in the field.
    pub fn switcher_entries(&self, current: Option<&LobbyOrigin>) -> Vec<SwitcherEntry> {
        let lobbies = self.list();
        let slots = mark_slots(lobbies.iter().map(|l| l.origin.as_str()));
        let last = self.state.last_active.as_ref();
        lobbies
            .iter()
            .zip(slots)
            .map(|(l, slot)| SwitcherEntry {
                origin: l.origin.clone(),
                name: l.name.clone().into(),
                icon: l.icon.clone(),
                color: slot_color(slot),
                current: Some(&l.origin) == current,
                last_used: current.is_none() && Some(&l.origin) == last,
                signed_in: self.signed_in.contains(&l.origin),
            })
            .collect()
    }

    pub fn switcher_current(&self, origin: &LobbyOrigin, name: Option<&str>) -> SwitcherCurrent {
        let name: SharedString = self
            .name_or(origin, name)
            .unwrap_or_default()
            .to_owned()
            .into();
        SwitcherCurrent {
            name,
            origin: origin.clone(),
            icon: self.get(origin).and_then(|l| l.icon.clone()),
            color: self.color_of(origin),
        }
    }

    pub fn persisted(&self) -> &Persisted {
        &self.state
    }

    pub fn list(&self) -> &[Lobby] {
        &self.state.lobbies
    }

    pub fn get(&self, origin: &LobbyOrigin) -> Option<&Lobby> {
        self.state.lobby(origin)
    }

    fn mark_dirty(&mut self) {
        self.dirty = true;
        self.generation = self.store.next_device_gen();
    }

    pub fn upsert(
        &mut self,
        origin: &LobbyOrigin,
        info: &LobbyInfo,
        cx: &mut Context<Self>,
    ) -> Upserted {
        let upserted = self.state.upsert(origin, info);
        match upserted {
            Upserted::Same => {}
            Upserted::Reset => {
                info!(lobby = %origin, instance = %info.instance_id.as_str(), "the Lobby was reset");
                self.pending_cache_clears.insert(origin.clone());
                self.mark_dirty();
                cx.notify();
                self.save_now(cx);
            }
            Upserted::Added | Upserted::Updated => {
                info!(lobby = %origin, name = %info.name, ?upserted, "lobby saved");
                self.mark_dirty();
                cx.notify();
                self.save_now(cx);
            }
        }
        upserted
    }

    /// A Lobby the Member left: gone from the switcher and from `lobby.redb`, never restored.
    pub fn remove(&mut self, origin: &LobbyOrigin, cx: &mut Context<Self>) {
        self.signed_in.remove(origin);
        if self.state.remove(origin) {
            info!(lobby = %origin, "lobby removed");
            self.pending_cache_clears.insert(origin.clone());
            self.mark_dirty();
            cx.notify();
            self.save_now(cx);
        }
    }

    pub fn set_last_active(&mut self, origin: &LobbyOrigin, cx: &mut Context<Self>) {
        if self.state.last_active.as_ref() != Some(origin) {
            self.state.last_active = Some(origin.clone());
            self.mark_dirty();
            cx.notify();
            self.save_now(cx);
        }
    }

    /// What was typed in the Lobby's composer and not sent.
    pub fn unsent(&self, origin: &LobbyOrigin) -> Option<&str> {
        self.state.unsent.get(origin).map(String::as_str)
    }

    /// The composer's text, kept per Lobby so a switch or a restart does not lose it. Empty text
    /// clears it.
    pub fn set_unsent(&mut self, origin: &LobbyOrigin, text: &str, cx: &mut Context<Self>) {
        let changed = if text.is_empty() {
            self.state.unsent.remove(origin).is_some()
        } else if self.unsent(origin) == Some(text) {
            false
        } else {
            self.state.unsent.insert(origin.clone(), text.to_owned());
            true
        };
        if changed {
            self.mark_dirty();
            // No view draws the unsent map: only the composer reads it on open.
            self.save_soon(cx);
        }
    }

    /// The newest Message the Member has had in front of them in this Lobby.
    pub fn seen(&self, origin: &LobbyOrigin) -> Option<MessageId> {
        self.state.seen.get(origin).copied()
    }

    /// Only moves forward: reading an older page, or a Lobby that reloads, never takes it back.
    pub fn set_seen(&mut self, origin: &LobbyOrigin, newest: MessageId, cx: &mut Context<Self>) {
        if self.seen(origin).is_none_or(|seen| seen < newest) {
            self.state.seen.insert(origin.clone(), newest);
            self.mark_dirty();
            // No view draws `seen`: only the feed reads it when opening a Lobby.
            self.save_soon(cx);
        }
    }

    /// What one Member saw is not what the next person to sign in on this device saw.
    pub fn forget_seen(&mut self, origin: &LobbyOrigin, cx: &mut Context<Self>) {
        if self.state.seen.remove(origin).is_some() {
            self.mark_dirty();
            self.save_soon(cx);
        }
    }

    /// The sizes the person dragged layout nodes to, by node id, in design pixels.
    pub fn node_sizes(&self) -> &BTreeMap<String, u32> {
        &self.state.node_sizes
    }

    pub fn node_size(&self, id: &str) -> Option<f32> {
        self.state.node_sizes.get(id).map(|size| *size as f32)
    }

    /// `None` gives the node back the size the layout has for it. Saved in whole pixels, so a
    /// drag's sub-pixel moves write nothing new.
    pub fn set_node_size(&mut self, id: &str, size: Option<f32>, cx: &mut Context<Self>) {
        let size = size.map(|s| s.round().max(0.) as u32);
        if self.state.node_sizes.get(id).copied() == size {
            return;
        }
        match size {
            Some(size) => self.state.node_sizes.insert(id.to_owned(), size),
            None => self.state.node_sizes.remove(id),
        };
        self.mark_dirty();
        cx.notify();
        self.save_soon(cx);
    }

    /// The layout nodes the person put away, by node id.
    pub fn nodes_away(&self) -> &BTreeSet<String> {
        &self.state.nodes_away
    }

    pub fn set_node_away(&mut self, id: &str, away: bool, cx: &mut Context<Self>) {
        let changed = if away {
            self.state.nodes_away.insert(id.to_owned())
        } else {
            self.state.nodes_away.remove(id)
        };
        if changed {
            self.mark_dirty();
            cx.notify();
            self.save_now(cx);
        }
    }

    pub fn settings(&self) -> &Settings {
        &self.state.settings
    }

    pub fn notification_level(&self, origin: &LobbyOrigin) -> NotificationLevel {
        self.state.notification_level(origin)
    }

    pub fn set_notification_level(
        &mut self,
        origin: &LobbyOrigin,
        level: NotificationLevel,
        cx: &mut Context<Self>,
    ) {
        if self.state.set_notification_level(origin, level) {
            self.mark_dirty();
            cx.notify();
            self.save_now(cx);
        }
    }

    pub fn tray_notice_shown(&self) -> bool {
        self.state.tray_notice_shown
    }

    pub fn mark_tray_notice_shown(&mut self, cx: &mut Context<Self>) {
        if !self.state.tray_notice_shown {
            self.state.tray_notice_shown = true;
            self.mark_dirty();
            self.save_now(cx);
        }
    }

    pub fn share_preview_hint_shown(&self) -> bool {
        self.state.share_preview_hint_shown
    }

    pub fn mark_share_preview_hint_shown(&mut self, cx: &mut Context<Self>) {
        if !self.state.share_preview_hint_shown {
            self.state.share_preview_hint_shown = true;
            self.mark_dirty();
            self.save_now(cx);
        }
    }

    /// The one way a setting changes: what the Shell shows follows the event, and `lobby.redb`
    /// commits on the background executor after [`SAVE_DEBOUNCE`] (coalescing slider drags).
    pub fn update_settings(&mut self, edit: impl FnOnce(&mut Settings), cx: &mut Context<Self>) {
        let mut settings = self.state.settings.clone();
        edit(&mut settings);
        settings.normalize();
        if settings != self.state.settings {
            self.state.settings = settings;
            self.mark_dirty();
            cx.notify();
            cx.emit(LobbiesEvent::SettingsChanged);
            self.save_soon(cx);
        }
    }

    pub fn set_window(&mut self, window: SavedWindow, cx: &mut Context<Self>) {
        if self.state.window.as_ref() != Some(&window) {
            self.state.window = Some(window);
            self.mark_dirty();
            // No view shows where the window is, so a move redraws nothing.
            self.save_soon(cx);
        }
    }

    /// Waits for [`SAVE_DEBOUNCE`] without another change, so a window/sidebar/slider drag or a
    /// burst of arriving Messages writes once on the background executor.
    fn save_soon(&mut self, cx: &mut Context<Self>) {
        let timer = cx.background_executor().timer(SAVE_DEBOUNCE);
        self.save_timer = Some(cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |lobbies, cx| lobbies.save_now(cx));
        }));
    }

    /// Durably persists the latest snapshot on the background executor. If another write is
    /// already in flight, waits for it to finish and then writes the newer snapshot.
    fn save_now(&mut self, cx: &mut Context<Self>) {
        self.save_timer = None;
        if !self.dirty || self.saving.is_some() {
            return;
        }
        let generation = self.generation;
        let snapshot = self.state.clone();
        let clears: Vec<LobbyOrigin> = std::mem::take(&mut self.pending_cache_clears)
            .into_iter()
            .collect();
        self.dirty = false;
        let store = self.store.clone();
        let write = cx.background_executor().spawn(async move {
            let res = store.save_persisted(generation, &snapshot, &clears);
            (res, clears)
        });
        self.saving = Some(cx.spawn(async move |this, cx| {
            let (res, clears) = write.await;
            let _ = this.update(cx, |lobbies, cx| {
                lobbies.saving = None;
                if let Err(e) = res {
                    warn!(error = %e, "cannot save the Lobbies");
                    lobbies.dirty = true;
                    lobbies.pending_cache_clears.extend(clears);
                    cx.emit(LobbiesEvent::SaveFailed(e.issue()));
                } else if lobbies.dirty && lobbies.save_timer.is_none() {
                    lobbies.save_now(cx);
                }
            });
        }));
    }

    /// Synchronous durable flush for the Quit flow. Stamps a fresh generation so any background
    /// write still in flight is discarded by [`ClientStore::save_persisted`], and promotes any
    /// non-durable cache writes via [`ClientStore::sync_durable`].
    pub fn flush_now(&mut self) -> Result<(), PersistError> {
        self.save_timer = None;
        if self.dirty || self.saving.is_some() {
            let generation = self.store.next_device_gen();
            self.generation = generation;
            let clears: Vec<LobbyOrigin> = self.pending_cache_clears.iter().cloned().collect();
            self.store
                .save_persisted(generation, &self.state, &clears)?;
            self.dirty = false;
            self.pending_cache_clears.clear();
        } else {
            self.store.sync_durable()?;
        }
        Ok(())
    }
}
