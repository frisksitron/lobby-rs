//! The Lobby view's body: the optional docked member sidebar (cached as [`Sidebar`] with its
//! drag-to-resize edge) beside Lobby's rounded chat page (viewer, feed and composer).

use std::rc::Rc;

use gpui::{
    AnyElement, AnyView, App, AppContext as _, Context, Div, Empty, Entity,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement, Pixels, Point, Render,
    SharedString, StatefulInteractiveElement as _, StyleRefinement, Styled, WeakEntity, Window,
    deferred, div, prelude::FluentBuilder as _, px,
};

use super::place::{COLLAPSE_SLACK, MembersAt, Placed, Room, SIDE_ID, SIDEBAR_MIN, place};
use super::{
    LobbyView, MembersPlace, Viewing,
    members::{MemberList, RING_PAD},
};
use crate::components::{BORDER, ContentColumn, SURFACE_PAD, SURFACE_RADIUS};
use crate::scale::{design_viewport, u, window_scale};
use crate::ui::{
    ActiveTheme as _, InteractiveElementExt as _, PAGE_INSET, PAGE_RADIUS, PAGE_TOP_INSET,
    TestSupportExt as _,
    motion::{Transition, transition},
    nested_radius, page,
};

const EDGE_PILL_W: f32 = 3.;
const EDGE_HIT_W: f32 = 6.;

/// What the body render hands to the chat page.
pub(super) struct Parts {
    /// The empty feed, drawn in place of the rows.
    pub placeholder: Option<AnyElement>,
    pub typing: Option<SharedString>,
    pub scale: f32,
}

/// The sidebar's right edge under the pointer. What is dragged is the Lobby view's [`Grab`].
#[derive(Clone)]
pub(super) struct SidebarDrag;

impl Render for SidebarDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// Where a drag of the sidebar edge began: pointer X in window pixels, starting width and max
/// width in design pixels.
#[derive(Debug, Clone, Copy)]
pub(super) struct Grab {
    pointer_x: f32,
    width: f32,
    max_width: f32,
}

#[derive(Clone)]
pub(super) struct Hands {
    pub lobby: WeakEntity<LobbyView>,
    pub members: Entity<MemberList>,
}

/// Cached wrapper around the docked member sidebar and its resize handle, so feed frames replay
/// the sidebar without re-rendering every member row.
pub(super) struct Sidebar {
    hands: Hands,
    edge_hovered: bool,
    edge_pressed: bool,
}

impl Sidebar {
    pub fn new(hands: Hands) -> Self {
        Self {
            hands,
            edge_hovered: false,
            edge_pressed: false,
        }
    }

    /// The drag handle on the sidebar's right edge: nothing at rest, and a pill that grows with
    /// the pointer's hold on it.
    fn edge(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let dragging = self.edge_pressed && cx.has_active_drag();
        let (length, opacity) = if dragging {
            (44., 0.9)
        } else if self.edge_pressed {
            (28., 0.6)
        } else if self.edge_hovered {
            (20., 0.35)
        } else {
            (0., 0.)
        };
        let motion = cx.theme().motion.clone();
        let easing = motion.easing_move;
        let policy = Transition::new(motion.duration_fast).ease(move |t| easing.eval(t));
        let length = transition("sidebar-edge-length", length, policy.clone(), window, cx);
        let opacity = transition("sidebar-edge-opacity", opacity, policy, window, cx).clamp(0., 1.);
        let pill = div()
            .flex_none()
            .rounded_full()
            .bg(cx.theme().muted_foreground)
            .opacity(opacity)
            .w(px(EDGE_PILL_W)) // px: drawn across a hairline
            .h(px(length)) // px: drawn along a hairline
            .ml(px((1. - EDGE_PILL_W) / 2.)); // px: centred on the hairline
        let line = div()
            .flex_none()
            .flex()
            .items_center()
            .w(px(1.)) // px: hairline
            .h_full()
            .when(length > 0.5, |line| line.child(deferred(pill)));
        let (grabbed, reset) = (self.hands.lobby.clone(), self.hands.lobby.clone());
        let band = div()
            .id("sidebar-edge")
            // Block pointer hit-testing from reaching the right `ChromeDrag` gutter underneath,
            // otherwise dragging the resize handle starts a window move instead of `SidebarDrag`.
            .occlude()
            .w(px(EDGE_HIT_W)) // px: fixed pointer grab strip on the sidebar edge
            .h_full()
            .flex()
            .items_center()
            .justify_end()
            .cursor_col_resize()
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if this.edge_hovered != *hovered {
                    this.edge_hovered = *hovered;
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if !this.edge_pressed {
                        this.edge_pressed = true;
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.edge_pressed {
                        this.edge_pressed = false;
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.edge_pressed {
                        this.edge_pressed = false;
                        cx.notify();
                    }
                }),
            )
            .on_drag(SidebarDrag, move |drag, _, window, cx| {
                let _ = grabbed.update(cx, |v, cx| v.grab_sidebar(window, cx));
                cx.new(|_| drag.clone())
            })
            .on_double_click(move |_, _, cx| {
                let _ = reset.update(cx, |v, cx| v.reset_sidebar(cx));
            })
            .child(line)
            .test_support();
        let inset = u(SURFACE_RADIUS);
        div()
            .absolute()
            .right_0()
            .top(inset)
            .bottom(inset)
            .child(band)
            .into_any_element()
    }
}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let members = AnyView::from(self.hands.members.clone())
            .cached(StyleRefinement::default().flex_1().min_w_0().min_h_0());
        let edge = self.edge(window, cx);
        div()
            .id("members")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .children(crate::ui::chrome_gutters(
                SURFACE_PAD,
                0.,
                SURFACE_PAD,
                RING_PAD,
            ))
            .child(members)
            .child(edge)
            .test_support()
    }
}

impl LobbyView {
    /// Where the built-in layout puts the sidebar and chat page in this window, now.
    pub fn placed(&self, window: &Window, cx: &App) -> Placed {
        let (width, height) = design_viewport(window);
        let scale = window_scale(window);
        let lobbies = self.lobbies.read(cx);
        place(&Room {
            width,
            height,
            scale,
            saved_sidebar: lobbies.node_size(SIDE_ID),
            sidebar_away: lobbies.nodes_away().contains(SIDE_ID),
            viewer: matches!(self.viewing, Viewing::Panel(_)),
        })
    }

    pub(super) fn place_member_list(
        &mut self,
        placed: &Placed,
        list_voice: Option<crate::components::voice::VoiceFace>,
        cx: &mut Context<Self>,
    ) {
        let members = match placed.members {
            MembersAt::OnScreen { .. } => MembersPlace::Sidebar,
            MembersAt::Away => MembersPlace::Away,
            MembersAt::Sheet => MembersPlace::Sheet,
        };
        let list = self.members.read(cx);
        if list.place != members || list.list_voice != list_voice {
            self.members.update(cx, |m, cx| {
                m.place = members;
                m.list_voice = list_voice;
                cx.notify();
            });
        }
    }

    /// The docked sidebar (when on screen) beside the rounded chat page.
    pub(super) fn body_content(
        &mut self,
        body: Div,
        placed: &Placed,
        parts: &mut Parts,
        cx: &mut Context<Self>,
    ) -> Div {
        let sidebar = match placed.members {
            MembersAt::OnScreen { width, .. } => Some(
                AnyView::from(self.sidebar.clone())
                    .cached(StyleRefinement::default().flex_none().w(u(width)).h_full()),
            ),
            MembersAt::Away | MembersAt::Sheet => None,
        };
        let column = ContentColumn::in_page(placed.main_width);
        let has_viewer = matches!(self.viewing, Viewing::Panel(_));
        let viewer = has_viewer.then(|| {
            let inset = PAGE_TOP_INSET;
            let radius = nested_radius(PAGE_RADIUS, inset + BORDER / parts.scale);
            let panel = self.viewer_panel(
                column.width() - 2. * inset,
                placed.viewer_height,
                placed.viewer_room,
                parts.scale,
                radius,
                cx,
            );
            div()
                .flex_none()
                .px(u(column.margin() + inset))
                .children(panel)
        });
        let (feed, jump_pill) = match parts.placeholder.take() {
            Some(placeholder) => (placeholder, None),
            None => {
                if self.feed.read(cx).column != column {
                    self.feed.update(cx, |f, _| f.column = column);
                }
                let feed_ref = &self.feed.read(cx).feed;
                let pill_state = (!feed_ref.at_bottom(cx)).then(|| feed_ref.unseen());
                self.last_jump_pill = pill_state;
                let jump = pill_state.map(|unseen| {
                    let lobby = cx.weak_entity();
                    let on_jump: crate::components::FeedAction = Rc::new(move |window, cx| {
                        let _ = lobby.update(cx, |v, cx| {
                            v.command(crate::commands::Id::FeedLatest, window, cx)
                        });
                    });
                    crate::components::Feed::jump_pill(unseen, on_jump, column, cx)
                });
                let feed = AnyView::from(self.feed.clone())
                    .cached(StyleRefinement::default().size_full())
                    .into_any_element();
                (feed, jump)
            }
        };
        let search_open = self.search.read(cx).is_open();
        let search_bar = search_open.then(|| {
            div()
                .flex_none()
                .px(u(column.visible_inset()))
                .pt(u(PAGE_TOP_INSET))
                .pb(u(6.))
                .child(self.search.clone())
        });
        let feed_area = self
            .feed_area(feed, jump_pill, parts.typing.take(), column)
            .flex_1()
            .min_w_0()
            .min_h_0();
        let composer = div()
            .flex_none()
            .px(u(column.visible_inset()))
            .child(self.composer.clone());
        let chat_page = page(cx)
            .id("lobby-page")
            .debug_selector(|| "lobby-page".into())
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .pb(u(PAGE_INSET))
            .when(has_viewer, |p| p.pt(u(PAGE_TOP_INSET)))
            .children(viewer)
            .children(search_bar)
            .child(feed_area)
            .child(composer)
            .test_support();
        body.flex_row().children(sidebar).child(chat_page)
    }

    fn grab_sidebar(&mut self, window: &Window, cx: &App) {
        let placed = self.placed(window, cx);
        self.grab = match placed.members {
            MembersAt::OnScreen { width, max_width } => Some(Grab {
                pointer_x: f32::from(window.mouse_position().x),
                width,
                max_width,
            }),
            MembersAt::Away | MembersAt::Sheet => None,
        };
    }

    pub(super) fn drag_sidebar(
        &mut self,
        pointer: Point<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(grab) = self.grab else {
            return;
        };
        let moved = (f32::from(pointer.x) - grab.pointer_x) / window_scale(window);
        let wanted = grab.width + moved;
        self.resize_sidebar(wanted, grab.max_width, COLLAPSE_SLACK, cx);
    }

    /// Collapses the sidebar once asked to be under [`SIDEBAR_MIN`] by more than `slack` (keeping
    /// its last width for when it comes back); otherwise clamps to `SIDEBAR_MIN..=max_width`.
    fn resize_sidebar(&mut self, wanted: f32, max_width: f32, slack: f32, cx: &mut Context<Self>) {
        self.lobbies.update(cx, |lobbies, cx| {
            if wanted + slack < SIDEBAR_MIN {
                lobbies.set_node_away(SIDE_ID, true, cx);
            } else {
                let width = wanted.clamp(SIDEBAR_MIN, max_width);
                lobbies.set_node_size(SIDE_ID, Some(width), cx);
                lobbies.set_node_away(SIDE_ID, false, cx);
            }
        });
    }

    fn reset_sidebar(&mut self, cx: &mut Context<Self>) {
        self.lobbies.update(cx, |lobbies, cx| {
            lobbies.set_node_size(SIDE_ID, None, cx);
            lobbies.set_node_away(SIDE_ID, false, cx);
        });
    }

    /// Moves the sidebar's right edge by `toward_right` design pixels. Stepping past the minimum
    /// puts the sidebar away; stepping right brings it back.
    pub(super) fn step_members(
        &mut self,
        toward_right: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        match self.placed(window, cx).members {
            MembersAt::OnScreen { width, max_width } => {
                self.resize_sidebar(width + toward_right, max_width, 0., cx);
            }
            MembersAt::Away if toward_right > 0. => self.bring_members_back(cx),
            MembersAt::Away | MembersAt::Sheet => {}
        }
    }

    pub(super) fn bring_members_back(&mut self, cx: &mut Context<Self>) {
        self.lobbies
            .update(cx, |lobbies, cx| lobbies.set_node_away(SIDE_ID, false, cx));
    }
}
