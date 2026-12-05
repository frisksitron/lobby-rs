use std::{
    collections::{HashMap, HashSet},
    time::Instant,
};

use gpui_kit::{
    AnyElement, App, AppContext as _, Bounds, Context, Corners, Div, Entity, EventEmitter,
    FocusHandle, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    TestSupportExt as _, Window,
    base::{
        Scrollbar, ScrollbarMode,
        slider::{SliderEvent, SliderState},
    },
    canvas, div, fill,
    prelude::FluentBuilder as _,
    px,
};
use lobby_client::{Issue, LobbyState, UiEffect, Volume};

use super::member_list::{MemberGroups, OpenPanel, member_groups};
use super::own_card::OwnCard;
use super::place::FOLDED_SHEET_W;
use crate::appearance;
use crate::components::VoiceBarActions;
use crate::components::voice_bar::VoiceFace;
use crate::kit::ActiveTheme as _;
use crate::scale::{device_in, u};
use crate::ui::{
    self, Surface,
    motion::{Reveal, Side},
};
use crate::{
    components::{ISLAND_GAP, MediaImages, SURFACE_PAD, Sharer},
    lobbies::Lobbies,
    session_entity::{SessionEntity, SessionUiEvent},
};

const SHEET_RADIUS: f32 = ui::overlay_radius(ui::BORDER + SURFACE_PAD);
const SHEET_ROW_RADIUS: f32 = ui::filled_radius(SHEET_RADIUS, ui::BORDER + SURFACE_PAD);
const SCROLL_THUMB_W: f32 = 4.;
const SCROLL_THUMB_INSET: f32 = (SURFACE_PAD - SCROLL_THUMB_W) / 2.;

/// Where the Lobby view has the member list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MembersPlace {
    /// Docked on the left on window chrome.
    Sidebar,
    /// Put away: nothing of it is drawn except an open Member Card.
    Away,
    /// Narrow window: the title bar's button unfolds it as a sheet over the body.
    Sheet,
}

/// What a row or the Member Card asks of the Lobby view.
pub enum MembersEvent {
    Watch(Sharer),
    StopWatching,
    VoiceStats,
    SignOut,
    Dnd,
    /// Something the Member should know, from a card.
    Notify(Issue),
    /// The unfolded sheet went away: the composer takes the focus back.
    Folded,
    /// Escape closed a card, so the keyboard goes back to the composer.
    CardClosed,
}

pub struct MemberList {
    pub(super) session: Entity<SessionEntity>,
    pub(super) lobbies: Entity<Lobbies>,
    /// The Lobby view's pictures, which the rows draw avatars from.
    pub(super) images: Entity<MediaImages>,
    /// Set by the Lobby view as it lays the body out. Every change of it comes with new bounds
    /// for this view or with a window refresh, so it renders again with it.
    pub(super) place: MembersPlace,
    pub(super) list_voice: Option<VoiceFace>,
    pub(super) voice_actions: VoiceBarActions,
    /// The unfolded sheet is out.
    open: bool,
    scroll: ScrollHandle,
    list_hovered: bool,
    focus: FocusHandle,
    pub member_panel: Option<OpenPanel>,
    /// The card as last drawn open, which it shows while it fades out.
    pub(super) card_drawn: Option<OpenPanel>,
    /// The open card holds the focus, so Escape reaches it.
    pub(super) card_focus: FocusHandle,
    /// The signed-in Member's name field and picture picker, made the first time their own card
    /// opens and kept, so a picker outlives the card.
    pub(super) own_card: Option<Entity<OwnCard>>,
    /// The name field went away with a Save, so the next frame puts the focus on the card.
    pub(super) refocus_card: bool,
    /// The one slider of the open Member Card, pointed at that Member when it opens.
    pub(super) volume: Entity<SliderState>,
    pub(super) rows_now: HashSet<SharedString>,
    /// Member rows drawn last frame, by key; a row not among them arrived in its group.
    pub(super) rows_shown: HashSet<SharedString>,
    pub(super) rows_entered: HashMap<SharedString, Instant>,
    /// The Lobby view shows this Member's own share, which the state does not know: their row
    /// says Watching.
    own_shown: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<MembersEvent> for MemberList {}

impl MemberList {
    pub(super) fn row_radius(&self) -> f32 {
        match self.place {
            MembersPlace::Sheet => SHEET_ROW_RADIUS,
            MembersPlace::Sidebar | MembersPlace::Away => ui::PAGE_RADIUS,
        }
    }

    pub(super) fn list_surface(&self, cx: &App) -> Hsla {
        let chrome = Surface::Sheet.ink(cx);
        if self.place == MembersPlace::Sheet {
            chrome.alpha(1.)
        } else {
            chrome
        }
    }

    pub fn new(
        session: Entity<SessionEntity>,
        lobbies: Entity<Lobbies>,
        images: Entity<MediaImages>,
        voice_actions: VoiceBarActions,
        cx: &mut Context<Self>,
    ) -> Self {
        let volume = cx.new(|_| {
            SliderState::new()
                .min(0.)
                .max(f32::from(Volume::MAX_PERCENT))
                .step(1.)
                .default_value(f32::from(Volume::DEFAULT.percent()))
        });
        let subscriptions = vec![
            cx.subscribe(&volume, |this, _, ev: &SliderEvent, cx| {
                if let SliderEvent::Change(value) = ev {
                    this.set_open_member_volume(Volume::new(value.start().round() as u16), cx);
                }
            }),
            cx.observe(&volume, |_, _, cx| cx.notify()),
            cx.observe(&images, |_, _, cx| cx.notify()),
            cx.observe(&session, |this, _, cx| {
                this.keep_member_panel(cx);
                cx.notify();
            }),
            cx.observe(&lobbies, |_, _, cx| cx.notify()),
            cx.subscribe(&session, |this, _, ev: &SessionUiEvent, cx| {
                for effect in &ev.0.0 {
                    if let UiEffect::OwnerActed { user } = effect {
                        this.owner_acted(user);
                    }
                }
                cx.notify();
            }),
        ];
        Self {
            session,
            lobbies,
            images,
            place: MembersPlace::Away,
            list_voice: None,
            voice_actions,
            open: false,
            scroll: ScrollHandle::new(),
            list_hovered: false,
            focus: cx.focus_handle(),
            member_panel: None,
            card_drawn: None,
            card_focus: cx.focus_handle(),
            own_card: None,
            refocus_card: false,
            volume,
            rows_now: HashSet::new(),
            rows_shown: HashSet::new(),
            rows_entered: HashMap::new(),
            own_shown: false,
            _subscriptions: subscriptions,
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn set_own_shown(&mut self, own_shown: bool, cx: &mut Context<Self>) {
        if self.own_shown != own_shown {
            self.own_shown = own_shown;
            cx.notify();
        }
    }

    pub fn groups(&self, state: &LobbyState) -> MemberGroups {
        member_groups(state).own_shown(self.own_shown)
    }

    /// Open, the sheet holds the focus so Escape folds it from anywhere; folded, the composer gets
    /// it back.
    pub fn set_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.open == open {
            return;
        }
        self.open = open;
        if open {
            window.focus(&self.focus, cx);
        } else {
            self.member_panel = None;
            cx.emit(MembersEvent::Folded);
        }
        cx.notify();
    }

    /// Escape cancels a rename in the open card first, then closes the card, then (in the unfolded
    /// sheet) the sheet. The keyboard goes back to where the card took it from.
    pub fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.member_panel.is_none() {
            self.set_open(false, window, cx);
            return;
        }
        let mine = self
            .session
            .read(cx)
            .state()
            .is_some_and(|s| s.me.as_ref() == self.member_panel.as_ref().map(|p| &p.user));
        if let Some(own) = self
            .own_card
            .clone()
            .filter(|o| mine && o.read(cx).is_editing())
        {
            own.update(cx, |o, cx| o.cancel_rename(window, cx));
            window.focus(&self.card_focus, cx);
            return;
        }
        self.member_panel = None;
        if self.open {
            window.focus(&self.focus, cx);
        } else {
            cx.emit(MembersEvent::CardClosed);
        }
        cx.notify();
    }

    /// A page over the Lobby covers the card, so it goes.
    pub fn close_card(&mut self, cx: &mut Context<Self>) {
        if self.member_panel.take().is_some() {
            cx.notify();
        }
    }

    /// The scrollable member list: on window chrome in the docked sidebar, or padded inside the
    /// folded sheet's rounded corners.
    fn list(&mut self, chrome: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let session = self.session.read(cx);
        let Some(state) = session.state() else {
            return gpui_kit::Empty.into_any_element();
        };
        let groups = self.groups(state);
        let before_ready = state.me.is_none();
        let members = self.member_list(&groups, ui::voice_group(), before_ready, window, cx);
        let edge = cx.theme().border;
        let edge_scroll = self.scroll.clone();
        let track = device_in(SURFACE_PAD, cx);
        let thumb = device_in(SCROLL_THUMB_W, cx);
        let inset = device_in(SCROLL_THUMB_INSET, cx);
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .when(!chrome, |d| d.pb(u(SURFACE_PAD)))
            .child(
                div()
                    .id("member-list")
                    .debug_selector(|| "member-list".into())
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .on_hover(cx.listener(|this, hovered, _, cx| {
                        this.list_hovered = *hovered;
                        cx.notify();
                    }))
                    .px(u(SURFACE_PAD))
                    .when(!chrome, |d| d.pt(u(SURFACE_PAD)))
                    .flex()
                    .flex_col()
                    .children(members)
                    .when(chrome, |list| {
                        list.child(ui::ChromeDrag::new(
                            "below-member-rows",
                            div().flex_1().min_h_0(),
                        ))
                    })
                    .test_support(),
            )
            .child(
                div().absolute().inset_0().child(
                    Scrollbar::vertical(&self.scroll)
                        .mode(if self.list_hovered {
                            ScrollbarMode::Always
                        } else {
                            ScrollbarMode::Scrolling
                        })
                        .styles(|styles| {
                            styles
                                .track(|s| s.width(track))
                                .thumb(|s| s.width(thumb).inset(inset).radius(thumb / 2.))
                        }),
                ),
            )
            .child(
                canvas(
                    |_, _, _| (),
                    move |mut bounds: Bounds<Pixels>, (), window, _| {
                        if edge_scroll.offset().y < Pixels::ZERO {
                            bounds.size.height = px(ui::BORDER); // px: fixed hairline
                            window.paint_quad(fill(bounds, edge));
                        }
                    },
                )
                .absolute()
                .top_0()
                .left(u(SURFACE_PAD))
                .right(u(SURFACE_PAD)),
            )
            .into_any_element()
    }

    /// The unfolded member sheet in a narrow window.
    fn sheet(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + gpui_kit::Styled + use<> {
        Surface::Sheet
            .div(Corners::all(SHEET_RADIUS), cx)
            .bg(self.list_surface(cx))
            .id("members")
            .relative()
            .flex()
            .flex_col()
            .child(self.list(false, window, cx))
            .test_support()
    }
}

impl Render for MemberList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let card = self.card_layer(window, cx);
        match self.place {
            MembersPlace::Away => div().children(card).into_any_element(),
            MembersPlace::Sidebar => div()
                .relative()
                .size_full()
                .flex()
                .flex_col()
                .child(self.list(true, window, cx))
                .children(card)
                .into_any_element(),
            MembersPlace::Sheet => {
                // Sampled while folded too: opening then starts from folded, not open at once.
                let reveal = Reveal::sheet("members-sheet", self.open, window, cx);
                if !reveal.is_drawn() {
                    return div().children(card).into_any_element();
                }
                let panel = self
                    .sheet(window, cx)
                    .w(u(FOLDED_SHEET_W))
                    .h_full()
                    .flex_shrink_0()
                    .into_any_element();
                let members = cx.weak_entity();
                unfolded_sheet(reveal, panel, &self.focus, cx, move |window, cx| {
                    let _ = members.update(cx, |this, cx| this.set_open(false, window, cx));
                })
                .children(card)
                .into_any_element()
            }
        }
    }
}

/// The member sheet unfolded over the body: `panel` at the left, below the title bar by
/// the body's inset all round, over the dimmed window, which folds it on
/// a press. It slides in from the edge and fades with `reveal`. Folding, the sheet takes no
/// presses and the dimmed window lets them through.
pub fn unfolded_sheet(
    reveal: Reveal,
    panel: AnyElement,
    focus: &FocusHandle,
    cx: &App,
    on_fold: impl Fn(&mut Window, &mut App) + 'static,
) -> Div {
    let open = !reveal.is_closing();
    let shown = reveal.opacity();
    div()
        .relative()
        .size_full()
        .child(
            div()
                .id("members-backdrop")
                .test_support()
                .absolute()
                .inset_0()
                .bg(appearance::overlay(cx))
                .when(shown < 1., |d| d.opacity(shown))
                .when(open, |d| {
                    d.on_click(move |_, window, cx| on_fold(window, cx))
                }),
        )
        .child(
            div()
                .id("members-sheet")
                .role(gpui_kit::Role::Dialog)
                .aria_label("Members")
                .when(open, |d| d.track_focus(focus))
                .absolute()
                .top(u(ISLAND_GAP))
                .left(u(ISLAND_GAP))
                .bottom(u(ISLAND_GAP))
                .child(reveal.apply(
                    div().h_full().when(open, |d| d.occlude()).child(panel),
                    Side::Left,
                )),
        )
}
