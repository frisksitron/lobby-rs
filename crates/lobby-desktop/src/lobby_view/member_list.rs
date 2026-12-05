use std::{rc::Rc, time::Duration};

use gpui_kit::{
    Anchor, Animation, AnimationExt as _, AnyElement, App, AppContext as _, Context, Entity, Hsla,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Point, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window,
    base::{FocusTrapElement as _, POPUP_PRIORITY, Positioner},
    deferred, div, ease_out_quint,
    prelude::FluentBuilder as _,
    relative,
};
use lobby_client::{
    Intent, Issue, IssueKind, LobbyState, Phase, VoicePhase, Volume, copy, local_date,
};
use lobby_protocol::{Presence, UserId, VoiceState};

use super::{
    forward,
    members::{MemberList, MembersEvent, MembersPlace},
    own_card::{ChooserFailed, OwnCard, Renamed},
    voice_active,
};
use crate::components::{
    AvatarSize, MEMBER_CARD_PAD, MemberPanel, MemberPanelModel, MemberRow, MemberRowActions,
    MemberRowModel, OwnerAction, PanelActions, PanelStep, Rename, Sharer, Tile, WatchLine,
    member_row::{COMPACT_ROW_GAP, COMPACT_ROW_HEIGHT, COMPACT_ROW_PAD},
    picture, voice_box,
    voice_controls::voice_list_row,
};
use crate::scale::{device, u};
use crate::ui::{
    self, Skeleton,
    motion::{Reveal, Side},
};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MemberGroups {
    pub known: bool,
    pub in_voice: Vec<MemberRowModel>,
    pub online: Vec<MemberRowModel>,
    pub offline: Vec<MemberRowModel>,
}

impl MemberGroups {
    /// The signed-in Member's tile fills while their own share is on screen, which the Lobby
    /// view knows and the state does not.
    pub fn own_shown(mut self, shown: bool) -> Self {
        if shown
            && let Some(row) = self.in_voice.first_mut()
            && row.is_me
            && row.tile == Some(Tile::Rest)
        {
            row.tile = Some(Tile::OnScreen { switching: false });
        }
        self
    }

    fn rows(&self) -> impl Iterator<Item = &MemberRowModel> {
        self.in_voice
            .iter()
            .chain(&self.online)
            .chain(&self.offline)
    }
}

/// The tile of a share this person could show: one's own comes from this computer, a Member's
/// from the Watch the Session runs.
fn tile_of(state: &LobbyState, id: &UserId, is_me: bool, can_watch: bool) -> Tile {
    // First: joining Voice would not help.
    if lobby_client::watch_blocked().is_some() && !is_me {
        return Tile::Unavailable;
    }
    if !can_watch {
        return Tile::Faint;
    }
    if is_me {
        return Tile::Rest;
    }
    match state.share.watch.as_ref() {
        Some(w) if &w.sharer == id => Tile::OnScreen {
            switching: w.coming.is_some(),
        },
        Some(w) if w.coming.as_ref() == Some(id) => Tile::Coming,
        _ => Tile::Rest,
    }
}

/// The signed-in Member's own Voice state follows this client's Voice session, not the roster, so
/// once it ends their row shows that before the Lobby's word arrives. In a call, who speaks is
/// this client's own word, timed to what it plays.
pub fn shown_voice(state: &LobbyState, m: &lobby_protocol::Member) -> Option<VoiceState> {
    let is_me = state.me.as_ref() == Some(&m.id);
    let joining = || VoiceState {
        joining: true,
        muted: state.voice.muted,
        deafened: state.voice.deafened,
        speaking: false,
        screen_share: None,
    };
    match state.voice.phase {
        VoicePhase::Idle if is_me => None,
        VoicePhase::Joining if is_me => Some(joining()),
        VoicePhase::InVoice { .. } => m
            .voice
            .map(|v| VoiceState {
                speaking: state.voice.speaking.contains(&m.id),
                ..v
            })
            .or_else(|| is_me.then(joining)),
        _ => m.voice,
    }
}

pub fn member_groups(state: &LobbyState) -> MemberGroups {
    let me = state.me.as_ref();
    let owner = state.owner();
    let can_watch = voice_active(state);
    let row = |m: &lobby_protocol::Member| {
        let voice = shown_voice(state, m);
        let sharing = voice.is_some() && state.share_of(&m.id).is_some();
        let is_me = Some(&m.id) == me;
        // One's own share is shown from this computer: the Lobby's word is not needed.
        let shows = voice.is_some()
            && if is_me {
                state.share.sharing.is_some()
            } else {
                sharing
            };
        MemberRowModel {
            id: m.id.clone(),
            name: m.username.to_string().into(),
            avatar: m.avatar.clone(),
            is_me,
            presence: m.presence,
            voice,
            sharing,
            tile: shows.then(|| tile_of(state, &m.id, is_me, can_watch)),
            owner: owner == Some(&m.id),
        }
    };
    let mut groups = MemberGroups {
        known: state.phase == Phase::Connected,
        ..MemberGroups::default()
    };
    for member in state.sidebar() {
        let row = row(member);
        if row.voice.is_some() {
            groups.in_voice.push(row);
        } else if !row.is_me && row.presence == Presence::Offline {
            groups.offline.push(row);
        } else {
            groups.online.push(row);
        }
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_viewers_row_follows_local_voice_before_the_roster_updates() {
        let me = UserId::random();
        let peer = UserId::random();
        let voice = VoiceState {
            joining: false,
            muted: false,
            deafened: false,
            speaking: false,
            screen_share: None,
        };
        let mut state = LobbyState {
            me: Some(me.clone()),
            ..LobbyState::default()
        };
        for (id, name) in [(me.clone(), "alice"), (peer.clone(), "bob")] {
            state.members.insert(
                id.clone(),
                lobby_protocol::Member {
                    id,
                    username: name.parse().unwrap(),
                    avatar: None,
                    created_at: lobby_protocol::UnixMs(0),
                    presence: Presence::Online,
                    voice: Some(voice),
                },
            );
        }
        let groups = member_groups(&state);
        assert_eq!(groups.online[0].id, me);
        assert_eq!(groups.online[0].voice, None);
        assert_eq!(groups.in_voice[0].id, peer);
        state.members.get_mut(&me).unwrap().voice = None;
        state.voice.phase = VoicePhase::Joining;
        let groups = member_groups(&state);
        assert!(groups.online.is_empty());
        assert!(groups.in_voice[0].voice.unwrap().joining);
        assert_eq!(
            groups.in_voice.iter().map(|m| &m.id).collect::<Vec<_>>(),
            [&me, &peer]
        );
    }
}

/// Whose share this person can show now, in the order of the member list: their own first, while
/// they share.
pub fn sharers(state: &LobbyState) -> Vec<Sharer> {
    member_groups(state)
        .in_voice
        .iter()
        .filter(|r| r.tile.is_some_and(|t| !t.faint()))
        .map(Sharer::of)
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct OpenPanel {
    pub user: UserId,
    pub step: PanelStep,
    /// Where the pointer was when the card was asked for: the card's top left corner.
    pub at: Point<Pixels>,
    /// Info-only card opened from a chat mention (name and member-since date only).
    pub compact: bool,
}

/// The card keeps this far from the window's edge.
const CARD_MARGIN: f32 = 8.;

const ROW_FADE: Duration = Duration::from_millis(220);

fn member_skeleton() -> Vec<AnyElement> {
    [0.62_f32, 0.48, 0.7]
        .into_iter()
        .map(|w| {
            div()
                .h(u(COMPACT_ROW_HEIGHT))
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(u(COMPACT_ROW_GAP))
                .px(u(COMPACT_ROW_PAD))
                .child(
                    Skeleton::new()
                        .size(u(AvatarSize::CompactRow.px()))
                        .rounded_full(),
                )
                .child(Skeleton::new().h(u(12.)).w(relative(w * 0.8)))
                .into_any_element()
        })
        .collect()
}

impl MemberList {
    pub(super) fn set_member_volume(
        &mut self,
        user: &UserId,
        volume: Volume,
        cx: &mut Context<Self>,
    ) {
        let Some(origin) = self.session.read(cx).origin().cloned() else {
            return;
        };
        self.lobbies.update(cx, |lobbies, cx| {
            lobbies.update_settings(|s| s.set_member_volume(&origin, user, volume), cx)
        });
        self.session.update(cx, |s, cx| {
            s.dispatch(
                Intent::MemberVolume {
                    user: user.clone(),
                    volume,
                },
                cx,
            )
        });
    }

    pub(super) fn command_owner(
        &mut self,
        user: &UserId,
        action: OwnerAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), crate::shell::Refused> {
        let state = self
            .session
            .read(cx)
            .state()
            .ok_or(crate::shell::Refused::Lobby)?;
        if !Self::owner_action_available(state, user) {
            return Err(crate::shell::Refused::State(
                "Only the owner can manage another Member.",
            ));
        }
        if self.member_panel.as_ref().is_none_or(|p| &p.user != user) {
            let size = window.viewport_size();
            let at = gpui_kit::point(size.width / 2., size.height / 2.);
            self.open_member_panel(user, at, window, cx);
        }
        self.ask_owner_action(Some(action), cx);
        Ok(())
    }

    fn owner_action_available(state: &LobbyState, user: &UserId) -> bool {
        state.is_owner() && state.me.as_ref() != Some(user) && state.members.contains_key(user)
    }

    pub(super) fn command_own(
        &mut self,
        id: crate::commands::Id,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), crate::shell::Refused> {
        let me = self
            .session
            .read(cx)
            .state()
            .and_then(|s| s.me.clone())
            .ok_or(crate::shell::Refused::Lobby)?;
        if self.member_panel.as_ref().is_none_or(|p| p.user != me) {
            let size = window.viewport_size();
            let at = gpui_kit::point(size.width / 2., size.height / 2.);
            self.open_member_panel(&me, at, window, cx);
        }
        let own = self.own_card(window, cx);
        own.update(cx, |o, cx| match id {
            crate::commands::Id::Rename => o.start_rename(window, cx),
            crate::commands::Id::PictureChange => o.change_picture(window, cx),
            crate::commands::Id::PictureRemove => o.remove_picture(cx),
            _ => {}
        });
        Ok(())
    }

    /// Records which rows appeared on a membership change, so scrolled-in rows never fade in.
    pub(super) fn track_entered(&mut self, groups: &MemberGroups, cx: &App) {
        let now = cx.background_executor().now();
        let had = !self.rows_shown.is_empty();
        self.rows_now.clear();
        for (in_voice, row) in groups.in_voice.iter().map(|r| (true, r)).chain(
            groups
                .online
                .iter()
                .chain(&groups.offline)
                .map(|r| (false, r)),
        ) {
            let key = MemberRow::key(&row.id, in_voice);
            if had && !row.is_me && !self.rows_shown.contains(&key) {
                self.rows_entered.insert(key.clone(), now);
            }
            self.rows_now.insert(key);
        }
        std::mem::swap(&mut self.rows_shown, &mut self.rows_now);
        self.rows_now.clear();
        self.rows_entered
            .retain(|_, at| now.duration_since(*at) < ROW_FADE * 2);
    }

    /// Before READY the list shows skeleton rows of the real size, like the feed's.
    pub(super) fn member_list(
        &mut self,
        groups: &MemberGroups,
        rest_window: std::ops::Range<usize>,
        voice_surface: Hsla,
        before_ready: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let sidebar = self.list_surface(cx);
        let radius = self.row_radius();
        let known = groups.known;
        let actions = self.member_row_actions(cx);
        let mut members: Vec<AnyElement> = Vec::new();
        let anyone = groups.rows().next().is_some();
        if !anyone && before_ready {
            self.rows_shown.clear();
            return member_skeleton();
        }
        if self.list_voice.is_some() || !groups.in_voice.is_empty() {
            // What a row in the box cuts out of it: the box's colour as it reads over the sheet.
            let in_box = sidebar.blend(voice_surface);
            let mut rows = Vec::new();
            if let Some(face) = self.list_voice.clone() {
                rows.push(voice_list_row(
                    "voice-list",
                    face,
                    &self.voice_actions,
                    radius,
                    window,
                    cx,
                ));
            }
            rows.extend(
                groups
                    .in_voice
                    .iter()
                    .map(|r| self.member_row(r, known, true, in_box, &actions, cx)),
            );
            members.push(voice_box(
                "voice-section",
                rows,
                voice_surface,
                radius,
                window,
                cx,
            ));
        }
        let rest_total = groups.online.len() + groups.offline.len();
        let start = rest_window.start.min(rest_total);
        let end = rest_window.end.min(rest_total);
        if start > 0 {
            members.push(
                div()
                    .h(u(start as f32 * COMPACT_ROW_HEIGHT))
                    .flex_shrink_0()
                    .into_any_element(),
            );
        }
        for r in groups
            .online
            .iter()
            .chain(&groups.offline)
            .skip(start)
            .take(end - start)
        {
            members.push(self.member_row(r, known, false, sidebar, &actions, cx));
        }
        if end < rest_total {
            members.push(
                div()
                    .h(u((rest_total - end) as f32 * COMPACT_ROW_HEIGHT))
                    .flex_shrink_0()
                    .into_any_element(),
            );
        }
        members
    }

    fn member_row_actions(&self, cx: &mut Context<Self>) -> MemberRowActions {
        let (open, watch, stop) = (cx.weak_entity(), cx.weak_entity(), cx.weak_entity());
        MemberRowActions {
            open: Rc::new(move |(user, at), window, cx| {
                let _ = open.update(cx, |v, cx| v.open_member_panel(&user, at, window, cx));
            }),
            watch: Rc::new(move |sharer, _, cx| {
                let _ = watch.update(cx, |_, cx| cx.emit(MembersEvent::Watch(sharer)));
            }),
            stop_watching: Rc::new(move |(), _, cx| {
                let _ = stop.update(cx, |_, cx| cx.emit(MembersEvent::StopWatching));
            }),
        }
    }

    fn member_row(
        &mut self,
        row: &MemberRowModel,
        known: bool,
        in_voice_group: bool,
        surface: Hsla,
        actions: &MemberRowActions,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = MemberRow::key(&row.id, in_voice_group);
        let image = picture(&self.images, row.avatar.as_ref(), cx);
        let element = MemberRow::new(row.clone(), known)
            .image(image)
            .in_voice_group(in_voice_group)
            .radius(self.row_radius())
            .beside_page(self.place == MembersPlace::Sidebar)
            .surface(surface)
            .open(self.member_panel.as_ref().is_some_and(|p| p.user == row.id))
            .actions(actions.clone())
            .into_any_element();
        let now = cx.background_executor().now();
        let fading = self
            .rows_entered
            .get(&key)
            .is_some_and(|at| now.duration_since(*at) < ROW_FADE * 2);
        if !fading {
            return element;
        }
        div()
            .id(SharedString::from(format!("row-in-{key}")))
            .flex_shrink_0()
            .child(element)
            .with_animation(
                SharedString::from(format!("row-fade-{key}")),
                Animation::new(ROW_FADE).with_easing(ease_out_quint()),
                |d, delta| d.opacity(0.2 + 0.8 * delta),
            )
            .into_any_element()
    }

    /// What the panel `open` shows for `row`, if it is the row it opened from.
    fn panel_model(
        &self,
        row: &MemberRowModel,
        open: &OpenPanel,
        cx: &App,
    ) -> Option<MemberPanelModel> {
        if open.user != row.id {
            return None;
        }
        let session = self.session.read(cx);
        let state = session.state()?;
        let own = self
            .own_card
            .as_ref()
            .filter(|_| row.is_me)
            .map(|o| o.read(cx));
        Some(MemberPanelModel {
            name: row.name.clone(),
            is_me: row.is_me,
            owner: row.owner,
            watch: WatchLine::of(row),
            dnd: session.dnd(),
            in_voice: row.voice.is_some_and(|v| !v.joining),
            email: own.and_then(|o| o.email(cx)).map(Into::into),
            has_picture: own.is_some_and(|o| o.has_picture(cx)),
            picture_busy: own.is_some_and(|o| o.picture_busy(cx)),
            rename: own.map_or(Rename::Idle, |o| o.rename(cx)),
            manage: Self::owner_action_available(state, &row.id),
            step: state
                .owner_acting
                .get(&row.id)
                .map_or(open.step, |action| PanelStep::Busy(*action)),
            since: state
                .members
                .get(&row.id)
                .map(|m| local_date(m.created_at))
                .unwrap_or_default()
                .into(),
        })
    }

    /// The open panel, for the automation model.
    pub fn open_panel_model(&self, cx: &App) -> Option<MemberPanelModel> {
        let open = self.member_panel.as_ref()?;
        let state = self.session.read(cx).state()?;
        let groups = self.groups(state);
        let row = groups.rows().find(|r| r.id == open.user)?;
        self.panel_model(row, open, cx)
    }

    /// Where the card's slider stands, in percent, for the automation model.
    pub fn open_panel_volume(&self, cx: &App) -> u16 {
        self.volume.read(cx).value().start().round() as u16
    }

    /// What is typed in the own card's name field, for the automation model.
    pub fn open_panel_typed(&self, cx: &App) -> Option<String> {
        self.own_card.as_ref().map(|own| own.read(cx).typed(cx))
    }

    /// The open Member Card, drawn at the pointer and above everything, whether the list is on
    /// screen or not. Escape closes it (the Lobby view catches the key wherever the focus is), and
    /// so does a press outside. Called on every frame, open or not: it fades out after it closes.
    pub(super) fn card_layer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let refocus = std::mem::take(&mut self.refocus_card);
        let reveal = Reveal::new("member-card", self.member_panel.is_some(), window, cx);
        if let Some(open) = &self.member_panel {
            self.card_drawn = Some(open.clone());
        } else if !reveal.is_drawn() {
            self.card_drawn = None;
        }
        let open = self.card_drawn.clone()?;
        let (user, at) = (open.user.clone(), open.at);
        let closing = reveal.is_closing();
        if refocus && !closing {
            window.focus(&self.card_focus, cx);
        }
        let state = self.session.read(cx).state()?;
        let groups = self.groups(state);
        let row = groups.rows().find(|r| r.id == user)?;
        let model = self.panel_model(row, &open, cx)?;
        let panel = MemberPanel::new(model).compact(open.compact);
        let panel = if open.compact {
            panel
        } else {
            let panel = match &self.own_card {
                Some(own) if row.is_me => panel.name_field(own.read(cx).field().clone()),
                _ if !row.is_me => panel.volume(self.volume.clone()),
                _ => panel,
            };
            panel.actions(self.card_actions(row, cx))
        };
        let card = div()
            .id("member-card")
            .test_support()
            .role(gpui_kit::Role::Dialog)
            .aria_label(row.name.clone())
            .when(!closing, |card| {
                card.track_focus(&self.card_focus)
                    .on_mouse_down_out(cx.listener(move |this, _, _, cx| {
                        this.close_member_panel(&user, cx);
                    }))
            });
        let card = ui::popover_surface(
            card,
            crate::components::member_panel::MEMBER_CARD_RADIUS,
            cx,
        )
        .p(u(MEMBER_CARD_PAD))
        .child(panel);
        let card: AnyElement = if closing {
            reveal.apply(card, Side::Top).into_any_element()
        } else {
            reveal
                .apply(card.focus_trap("member-card", &self.card_focus), Side::Top)
                .into_any_element()
        };
        Some(
            deferred(
                Positioner::corner(Anchor::TopLeft, at)
                    .margin(device(CARD_MARGIN, window))
                    .occlude()
                    .child(card),
            )
            .with_priority(POPUP_PRIORITY)
            .into_any_element(),
        )
    }

    fn card_actions(&self, row: &MemberRowModel, cx: &mut Context<Self>) -> PanelActions {
        let sharer = Sharer::of(row);
        PanelActions {
            watch: forward(cx, move |v: &mut Self, (), _, cx| {
                v.member_panel = None;
                cx.emit(MembersEvent::Watch(sharer.clone()));
                cx.notify();
            }),
            stop_watching: forward(cx, |v: &mut Self, (), _, cx| {
                v.member_panel = None;
                cx.emit(MembersEvent::StopWatching);
                cx.notify();
            }),
            reset_volume: forward(cx, |v: &mut Self, (), window, cx| {
                v.reset_open_member_volume(window, cx)
            }),
            set_dnd: forward(cx, |_: &mut Self, _, _, cx| {
                cx.emit(MembersEvent::Dnd);
            }),
            voice_stats: forward(cx, |v: &mut Self, (), _, cx| {
                v.member_panel = None;
                cx.emit(MembersEvent::VoiceStats);
                cx.notify();
            }),
            sign_out: forward(cx, |v: &mut Self, (), _, cx| {
                v.member_panel = None;
                cx.emit(MembersEvent::SignOut);
                cx.notify();
            }),
            ask: forward(cx, |v: &mut Self, action, window, cx| {
                match (action, v.member_panel.as_ref().map(|p| p.user.clone())) {
                    (Some(action), Some(user)) => {
                        let _ = v.command_owner(&user, action, window, cx);
                    }
                    _ => v.ask_owner_action(None, cx),
                }
            }),
            confirm: forward(cx, |v: &mut Self, action, window, cx| {
                v.confirm_owner_action(action, window, cx)
            }),
            start_rename: forward(cx, |v: &mut Self, (), window, cx| {
                let _ = v.command_own(crate::commands::Id::Rename, window, cx);
            }),
            save_rename: forward(cx, |v: &mut Self, (), window, cx| {
                if let Some(own) = v.own_card.clone() {
                    own.update(cx, |o, cx| o.save(window, cx));
                }
            }),
            change_picture: forward(cx, |v: &mut Self, (), window, cx| {
                let _ = v.command_own(crate::commands::Id::PictureChange, window, cx);
                v.member_panel = None;
                cx.notify();
            }),
            remove_picture: forward(cx, |v: &mut Self, (), window, cx| {
                let _ = v.command_own(crate::commands::Id::PictureRemove, window, cx);
            }),
        }
    }

    pub fn open_member_panel(
        &mut self,
        user: &UserId,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.member_panel.is_none() {
            self.card_return_focus = window
                .last_input_was_keyboard()
                .then(|| window.focused(cx))
                .flatten()
                .filter(|f| f != &self.card_focus);
        }
        self.member_panel = Some(OpenPanel {
            user: user.clone(),
            step: PanelStep::Actions,
            at,
            compact: false,
        });
        let is_me = self
            .session
            .read(cx)
            .state()
            .is_some_and(|s| s.me.as_ref() == Some(user));
        if is_me {
            let own = self.own_card(window, cx);
            own.update(cx, |o, cx| o.reopen(window, cx));
        } else {
            let saved = self.saved_volume(user, cx);
            self.show_volume(saved, window, cx);
        }
        window.focus(&self.card_focus, cx);
        cx.notify();
    }

    /// Opens the info-only Member Card (name and member-since date) from a chat mention click.
    pub fn open_mention_panel(
        &mut self,
        user: &UserId,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.member_panel.is_none() {
            self.card_return_focus = window
                .last_input_was_keyboard()
                .then(|| window.focused(cx))
                .flatten()
                .filter(|f| f != &self.card_focus);
        }
        self.member_panel = Some(OpenPanel {
            user: user.clone(),
            step: PanelStep::Actions,
            at,
            compact: true,
        });
        window.focus(&self.card_focus, cx);
        cx.notify();
    }

    fn own_card(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<OwnCard> {
        if let Some(own) = &self.own_card {
            return own.clone();
        }
        let session = self.session.clone();
        let own = cx.new(|cx| OwnCard::new(session, window, cx));
        cx.observe(&own, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&own, |this, _, _: &Renamed, _| this.refocus_card = true)
            .detach();
        cx.subscribe(&own, |_, _, _: &ChooserFailed, cx| {
            let issue = Issue::new(IssueKind::PictureFailed, copy::PICTURE_CHOOSER_FAILED);
            cx.emit(MembersEvent::Notify(issue));
        })
        .detach();
        self.own_card = Some(own.clone());
        own
    }

    /// Another card's press outside closes this one in the same click, before that card opens.
    fn close_member_panel(&mut self, user: &UserId, cx: &mut Context<Self>) {
        if self.member_panel.as_ref().is_some_and(|p| &p.user == user) {
            self.member_panel = None;
            cx.notify();
        }
    }

    fn saved_volume(&self, user: &UserId, cx: &App) -> Volume {
        self.session
            .read(cx)
            .origin()
            .map(|origin| self.lobbies.read(cx).settings().member_volume(origin, user))
            .unwrap_or_default()
    }

    /// The slider stands where the open Member's volume is; it sends no change for this.
    fn show_volume(&mut self, volume: Volume, window: &mut Window, cx: &mut Context<Self>) {
        let percent = f32::from(volume.percent());
        self.volume
            .update(cx, |slider, cx| slider.set_value(percent, window, cx));
    }

    /// The open Member plays at `volume` from now on, in this call and the next, on this device.
    pub(super) fn set_open_member_volume(&mut self, volume: Volume, cx: &mut Context<Self>) {
        let Some(user) = self.member_panel.as_ref().map(|p| p.user.clone()) else {
            return;
        };
        self.set_member_volume(&user, volume, cx);
    }

    fn reset_open_member_volume(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_volume(Volume::DEFAULT, window, cx);
        self.set_open_member_volume(Volume::DEFAULT, cx);
    }

    fn owner_acting(&self, user: &UserId, cx: &App) -> bool {
        self.session
            .read(cx)
            .state()
            .is_some_and(|s| s.owner_acting.contains_key(user))
    }

    pub fn ask_owner_action(&mut self, action: Option<OwnerAction>, cx: &mut Context<Self>) {
        let acting = self
            .member_panel
            .as_ref()
            .is_some_and(|p| self.owner_acting(&p.user, cx));
        if let Some(panel) = &mut self.member_panel
            && !acting
        {
            panel.step = action.map_or(PanelStep::Actions, PanelStep::Confirm);
            cx.notify();
        }
    }

    /// The panel shows Busy until the Lobby answers, also when closed and opened again; a refusal
    /// offers the actions again.
    pub fn confirm_owner_action(
        &mut self,
        action: OwnerAction,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(user) = self
            .member_panel
            .as_ref()
            .filter(|p| p.step == PanelStep::Confirm(action))
            .map(|p| p.user.clone())
        else {
            return;
        };
        if self.owner_acting(&user, cx) {
            return;
        }
        if let Some(panel) = &mut self.member_panel {
            panel.step = PanelStep::Actions;
        }
        self.session
            .update(cx, |s, cx| s.dispatch(Intent::Owner { user, action }, cx));
        cx.notify();
    }

    /// The Lobby accepted it: the panel it came from closes.
    pub(super) fn owner_acted(&mut self, user: &UserId) {
        if self.member_panel.as_ref().is_some_and(|p| &p.user == user) {
            self.member_panel = None;
        }
    }

    pub(super) fn keep_member_panel(&mut self, cx: &App) {
        let gone = self.member_panel.as_ref().is_some_and(|p| {
            self.session
                .read(cx)
                .state()
                .is_none_or(|s| !s.members.contains_key(&p.user))
        });
        if gone {
            self.member_panel = None;
        }
    }
}
