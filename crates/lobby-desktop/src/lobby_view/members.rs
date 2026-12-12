use gpui_kit::{
    AnyElement, App, AppContext as _, Bounds, Context, Corners, Div, Entity, EventEmitter,
    FocusHandle, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render,
    ScrollHandle, StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _,
    Window,
    base::{
        FocusTrapElement as _, Scrollbar, ScrollbarMode,
        slider::{SliderEvent, SliderState},
    },
    canvas, div, fill,
    prelude::FluentBuilder as _,
    px,
};
use lobby_client::{Issue, LobbyState, UiEffect, Volume};

use super::member_list::{MemberGroups, OpenPanel, member_groups};
use super::member_motion::MemberMotion;
use super::place::FOLDED_SHEET_W;
use crate::appearance;
use crate::components::VoiceBarActions;
use crate::components::voice::VoiceFace;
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
const SHEET_ROW_RADIUS: f32 = crate::scale::CONTROL_RADIUS;
const SCROLL_THUMB_W: f32 = 4.;
const SCROLL_THUMB_INSET: f32 = (SURFACE_PAD - SCROLL_THUMB_W) / 2.;
/// Vertical room inside the scrolling member list so the 3 px focus ring is never clipped at the
/// top (Join Voice / Voice controls) or bottom (last Member row).
pub(super) const RING_PAD: f32 = 4.;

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
    /// Where keyboard focus lived before the narrow Members sheet opened.
    sheet_return_focus: Option<FocusHandle>,
    pub member_panel: Option<OpenPanel>,
    /// The card as last drawn open, which it shows while it fades out.
    pub(super) card_drawn: Option<OpenPanel>,
    /// The open card holds the focus, so Escape reaches it.
    pub(super) card_focus: FocusHandle,
    /// Where keyboard focus lived before the Member Card opened (e.g. the row button).
    pub(super) card_return_focus: Option<FocusHandle>,
    /// The one slider of the open Member Card, pointed at that Member when it opens.
    pub(super) volume: Entity<SliderState>,
    /// Unified-slot motion state for the Voice backdrop and Member rows.
    pub(super) motion: MemberMotion,
    /// The Lobby view shows this Member's own share, which the state does not know: their row
    /// says Watching.
    own_shown: bool,
    /// Guided-tour callout on Stop sharing, shown the first time the Member closes their preview.
    pub(super) share_hint: bool,
    cached_groups: Option<MemberGroups>,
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
        let members_topic = session.read(cx).members_topic();
        let subscriptions = vec![
            cx.subscribe(&volume, |this, _, ev: &SliderEvent, cx| {
                if let SliderEvent::Change(value) = ev {
                    this.set_open_member_volume(Volume::new(value.start().round() as u16), cx);
                }
            }),
            cx.observe(&volume, |_, _, cx| cx.notify()),
            cx.observe(&images, |_, _, cx| cx.notify()),
            cx.observe(&members_topic, |this, _, cx| {
                this.keep_member_panel(cx);
                this.cached_groups = None;
                cx.notify();
            }),
            cx.observe(&lobbies, |this, _, cx| {
                // Only an open Member Card reads saved per-member volumes from Lobbies.
                if this.member_panel.is_some() {
                    cx.notify();
                }
            }),
            cx.subscribe(&session, |this, _, ev: &SessionUiEvent, cx| {
                let mut closed = false;
                for effect in &ev.0.0 {
                    if let UiEffect::OwnerActed { user } = effect {
                        let had = this.member_panel.is_some();
                        this.owner_acted(user);
                        closed |= had && this.member_panel.is_none();
                    }
                }
                if closed {
                    cx.notify();
                }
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
            sheet_return_focus: None,
            member_panel: None,
            card_drawn: None,
            card_focus: cx.focus_handle(),
            card_return_focus: None,
            volume,
            motion: MemberMotion::new(cx.background_executor().now()),
            own_shown: false,
            share_hint: false,
            cached_groups: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn set_own_shown(&mut self, own_shown: bool, cx: &mut Context<Self>) {
        if self.own_shown != own_shown {
            self.own_shown = own_shown;
            self.cached_groups = None;
            cx.notify();
        }
    }

    pub fn show_share_hint(&mut self, cx: &mut Context<Self>) {
        if !self.share_hint {
            self.share_hint = true;
            cx.notify();
        }
    }

    pub fn dismiss_share_hint(&mut self, cx: &mut Context<Self>) {
        if self.share_hint {
            self.share_hint = false;
            cx.notify();
        }
    }

    pub fn groups(&self, state: &LobbyState) -> MemberGroups {
        member_groups(state).own_shown(self.own_shown)
    }

    fn ensure_groups(&mut self, cx: &App) -> Option<(MemberGroups, bool)> {
        let session = self.session.read(cx);
        let state = session.state()?;
        let before_ready = state.me.is_none();
        let groups = match &self.cached_groups {
            Some(cached) => cached.clone(),
            None => {
                let built = member_groups(state).own_shown(self.own_shown);
                self.cached_groups = Some(built.clone());
                built
            }
        };
        Some((groups, before_ready))
    }

    /// Open, the sheet holds the focus so Escape folds it from anywhere; folded, focus returns to
    /// the control that opened it (or the composer when none was focused).
    pub fn set_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.open == open {
            return;
        }
        self.open = open;
        if open {
            self.sheet_return_focus = window
                .last_input_was_keyboard()
                .then(|| window.focused(cx))
                .flatten()
                .filter(|f| f != &self.focus);
            window.focus(&self.focus, cx);
        } else {
            self.member_panel = None;
            self.card_return_focus = None;
            let restore = self
                .sheet_return_focus
                .take()
                .filter(|_| window.last_input_was_keyboard());
            if let Some(back) = restore {
                window.focus(&back, cx);
            } else {
                cx.emit(MembersEvent::Folded);
            }
        }
        cx.notify();
    }

    /// Escape closes the open card, then (in the unfolded sheet) the sheet. The keyboard goes back
    /// to where the card took it from.
    pub fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.member_panel.is_none() {
            self.set_open(false, window, cx);
            return;
        }
        self.member_panel = None;
        if let Some(back) = self.card_return_focus.take() {
            window.focus(&back, cx);
        } else if self.open {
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
        let Some((groups, before_ready)) = self.ensure_groups(cx) else {
            return gpui_kit::Empty.into_any_element();
        };
        let top_pad = if chrome { RING_PAD } else { SURFACE_PAD };
        let members = self.member_list(&groups, ui::voice_group(), before_ready, window, cx);
        let edge = cx.theme().border;
        let chrome_bg = self.list_surface(cx);
        let cap_h = device_in(RING_PAD, cx);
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
                    .when(chrome, |d| d.mt(u(-RING_PAD)))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .on_hover(cx.listener(|this, hovered, _, cx| {
                        this.list_hovered = *hovered;
                        cx.notify();
                    }))
                    .px(u(SURFACE_PAD))
                    .pt(u(top_pad))
                    .pb(u(RING_PAD))
                    .flex()
                    .flex_col()
                    .gap(u(crate::components::members::MEMBER_ROW_GAP))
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
                            if chrome {
                                let mut cap = bounds;
                                cap.origin.y -= cap_h;
                                cap.size.height = cap_h;
                                window.paint_quad(fill(cap, chrome_bg));
                            }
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
        .child({
            let sheet = div()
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
                ));
            if open {
                sheet.focus_trap("members-sheet", focus).into_any_element()
            } else {
                sheet.into_any_element()
            }
        })
}
