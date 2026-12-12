//! Unified autocomplete state for `@mention` and `:emote` popups in the composer.
//!
//! Both triggers share the same keyboard navigation (Up/Down/Tab/Enter/Esc), dismissal at a
//! trigger offset, and open-state tracking, with `@mention` taking precedence when active.

use gpui_kit::Keystroke;
use lobby_client::{
    LobbyState,
    compose::{self, EmoteQuery, MentionQuery, MentionTarget},
};
use lobby_protocol::Emote;

#[derive(Default)]
struct PopupSlot {
    pick: usize,
    /// Trigger byte offset that Esc closed: stays closed until the caret leaves that trigger.
    dismissed: Option<usize>,
    /// Drawn on the last render, so a change event re-renders when it closes.
    open: bool,
}

impl PopupSlot {
    fn sync_trigger(&mut self, trigger: Option<usize>) -> bool {
        self.pick = 0;
        if trigger != self.dismissed {
            self.dismissed = None;
        }
        self.open || trigger.is_some()
    }

    fn move_pick(&mut self, delta: isize, len: usize) {
        if len == 0 {
            self.pick = 0;
            return;
        }
        let next = if delta > 0 {
            (self.pick + 1) % len
        } else {
            (self.pick + len - 1) % len
        };
        self.pick = next;
    }
}

pub(super) enum Offer {
    Mention(MentionQuery, Vec<MentionTarget>),
    Emote(EmoteQuery, Vec<Emote>),
}

impl Offer {
    fn trigger_start(&self) -> usize {
        match self {
            Self::Mention(q, _) => q.range.start,
            Self::Emote(q, _) => q.range.start,
        }
    }

    fn len(&self) -> usize {
        match self {
            Self::Mention(_, m) => m.len(),
            Self::Emote(_, m) => m.len(),
        }
    }

    fn complete(&self, value: &str, pick: usize) -> compose::Edit {
        match self {
            Self::Mention(query, matches) => {
                let target = &matches[pick.min(matches.len() - 1)];
                compose::complete_mention(value, query, target)
            }
            Self::Emote(query, matches) => {
                let emote = &matches[pick.min(matches.len() - 1)];
                compose::complete_emote(value, query, emote)
            }
        }
    }
}

pub(super) enum KeyAction {
    Ignored,
    Notify,
    Complete(compose::Edit),
}

#[derive(Default)]
pub(super) struct CompletionPopup {
    mention: PopupSlot,
    emote: PopupSlot,
}

impl CompletionPopup {
    pub(super) fn is_mention_open(&self) -> bool {
        self.mention.open
    }

    pub(super) fn is_emote_open(&self) -> bool {
        self.emote.open
    }

    /// Updates trigger dismissal after text or cursor changes. Returns `true` if a popup was open
    /// or a trigger is active (so the composer should re-render).
    pub(super) fn on_text_changed(&mut self, value: &str, cursor: usize) -> bool {
        let at = compose::mention_query(value, cursor).map(|q| q.range.start);
        let colon = compose::emote_query(value, cursor).map(|q| q.range.start);
        let mention_dirty = self.mention.sync_trigger(at);
        let emote_dirty = self.emote.sync_trigger(colon);
        mention_dirty || emote_dirty
    }

    /// Resolves the active autocomplete offer at `cursor`, if any.
    pub(super) fn offer(&self, value: &str, cursor: usize, state: &LobbyState) -> Option<Offer> {
        if let Some(offer) = self.mention_offer(value, cursor, state) {
            return Some(offer);
        }
        self.emote_offer(value, cursor, state)
    }

    /// Records which popup was rendered on this frame.
    pub(super) fn record_open(&mut self, offer: Option<&Offer>) {
        self.mention.open = matches!(offer, Some(Offer::Mention(..)));
        self.emote.open = matches!(offer, Some(Offer::Emote(..)));
    }

    pub(super) fn pick_for(&self, offer: &Offer) -> usize {
        let pick = match offer {
            Offer::Mention(..) => self.mention.pick,
            Offer::Emote(..) => self.emote.pick,
        };
        pick.min(offer.len().saturating_sub(1))
    }

    /// Handles Tab, Enter, Esc and Up/Down while a popup is open.
    pub(super) fn handle_key(
        &mut self,
        keystroke: &Keystroke,
        value: &str,
        cursor: usize,
        state: &LobbyState,
    ) -> KeyAction {
        let m = keystroke.modifiers;
        if m.control || m.alt || m.platform || m.shift {
            return KeyAction::Ignored;
        }
        let Some(offer) = self.offer(value, cursor, state) else {
            return KeyAction::Ignored;
        };
        let len = offer.len();
        let trigger = offer.trigger_start();
        let slot = self.slot_mut(&offer);
        match keystroke.key.as_str() {
            "tab" | "enter" => {
                let edit = offer.complete(value, slot.pick);
                slot.pick = 0;
                KeyAction::Complete(edit)
            }
            "escape" => {
                slot.dismissed = Some(trigger);
                KeyAction::Notify
            }
            "down" => {
                slot.move_pick(1, len);
                KeyAction::Notify
            }
            "up" => {
                slot.move_pick(-1, len);
                KeyAction::Notify
            }
            _ => KeyAction::Ignored,
        }
    }

    /// Completes the item clicked at `index` in the currently open popup.
    pub(super) fn pick_at(
        &mut self,
        index: usize,
        value: &str,
        cursor: usize,
        state: &LobbyState,
    ) -> Option<compose::Edit> {
        let offer = self.offer(value, cursor, state)?;
        let edit = offer.complete(value, index);
        self.slot_mut(&offer).pick = 0;
        Some(edit)
    }

    fn slot_mut(&mut self, offer: &Offer) -> &mut PopupSlot {
        match offer {
            Offer::Mention(..) => &mut self.mention,
            Offer::Emote(..) => &mut self.emote,
        }
    }

    fn mention_offer(&self, value: &str, cursor: usize, state: &LobbyState) -> Option<Offer> {
        let query = compose::mention_query(value, cursor)?;
        if self.mention.dismissed == Some(query.range.start) {
            return None;
        }
        let members = state.members.values().map(|m| &m.username);
        let matches = compose::mention_matches(&query.typed, members);
        (!matches.is_empty()).then_some(Offer::Mention(query, matches))
    }

    fn emote_offer(&self, value: &str, cursor: usize, state: &LobbyState) -> Option<Offer> {
        let query = compose::emote_query(value, cursor)?;
        if self.emote.dismissed == Some(query.range.start) {
            return None;
        }
        let matches = compose::emote_matches(&query.typed, state.emotes.values());
        (!matches.is_empty()).then_some(Offer::Emote(query, matches))
    }
}
