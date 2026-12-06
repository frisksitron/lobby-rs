//! One Member's row in the member list. The name starts at the same place as marks come and go.
//! A right-click opens their Member Card at the pointer.

use std::{cell::Cell, rc::Rc, time::Duration};

use gpui_kit::{
    AnyElement, App, Bounds, ElementId, FontWeight, Hsla, ImageSource, InteractiveElement as _,
    IntoElement, MouseButton, ParentElement as _, Pixels, Point, RenderOnce, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window,
    assets::IconName,
    base::{ElementExt as _, Transition, transition},
    div, point,
    prelude::FluentBuilder as _,
};
use lobby_protocol::{BlobId, Presence, UserId, VoiceState};

use super::{
    Callback, Sharer, Tile, TilePress, WatchTile,
    banner::{banner_rim, right_fade_banner},
    member_avatar::presence_badge_on,
    tokens::{AvatarSize, BODY_LINE_HEIGHT, BODY_TEXT_SIZE, BORDER, ICON_MD},
    truncated_text,
    voice_bar::Join,
};
use crate::kit::ActiveTheme as _;
use crate::scale::u;
use crate::ui::{self, Icon, Surface};

/// Matches the 8 px horizontal avatar inset (26 px avatar + 2 × 8 px = 42 px) so avatars, VAD
/// speaking rings, and 28 px Voice controls keep identical horizontal and vertical margins.
pub(crate) const COMPACT_ROW_HEIGHT: f32 = 42.;
/// Breathing room between stacked Member cards and the Voice box so banner rims never touch.
pub(crate) const MEMBER_ROW_GAP: f32 = 4.;
/// Vertical stride of one row plus its trailing gap, used by virtualization and layout checks.
pub(crate) const MEMBER_ROW_STRIDE: f32 = COMPACT_ROW_HEIGHT + MEMBER_ROW_GAP;
pub(crate) const MEMBER_INSET: f32 = ui::PAGE_INSET;
/// The page's border reads as chrome, so it counts toward the trailing gap.
pub(crate) const MEMBER_TRAILING_INSET: f32 = ui::PAGE_INSET - BORDER;
pub(crate) const COMPACT_ROW_PAD: f32 = MEMBER_INSET - ui::SURFACE_PAD;
pub(crate) const COMPACT_ROW_GAP: f32 = 11.;

const MARK_GAP: f32 = 4.;
const DOT_SIZE: f32 = 8.;
const BANNER_ROW_GAP: f32 = 8.;
/// Tight ease-out for the Voice box resizing and swapping between Join Voice and controls.
pub(crate) const VOICE_TRANSITION: Duration = Duration::from_millis(220);
/// Subtle vertical travel as Join Voice clears out on join and rises back in on leave.
pub(crate) const VOICE_SWAP_SHIFT: f32 = 5.;

/// Dashed ring opacity during the Join <-> Leave morph (`active = 0` idle, `1` in Voice).
pub(crate) fn join_ring_opacity(active: f32) -> f32 {
    (1. - active * 1.6).clamp(0., 1.)
}

/// Progress of the "Join Voice" label (`1` visible at rest, `0` cleared before "Leave" arrives).
pub(crate) fn join_label_progress(active: f32) -> f32 {
    ((0.42 - active) / 0.42).clamp(0., 1.)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberRowModel {
    pub id: UserId,
    pub name: SharedString,
    pub avatar: Option<BlobId>,
    pub is_me: bool,
    pub presence: Presence,
    pub voice: Option<VoiceState>,
    /// The Lobby says they share; the Member card's sentence says so.
    pub sharing: bool,
    /// The tile at the row's end, for a share this person could show.
    pub tile: Option<Tile>,
    pub owner: bool,
}

/// The box around the Members who are In Voice, in `surface`. The painted fill and rim follow
/// height changes on a short ease-out while the layout bounds stay exact.
pub fn voice_box(
    motion_key: impl Into<ElementId>,
    rows: Vec<AnyElement>,
    surface: Hsla,
    radius: f32,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let radius = u(radius);
    let target_h = if rows.is_empty() {
        0.
    } else {
        rows.len() as f32 * COMPACT_ROW_HEIGHT + (rows.len() - 1) as f32 * MEMBER_ROW_GAP
    };
    let anim_h = transition(
        (motion_key.into(), "height"),
        target_h,
        Transition::new(VOICE_TRANSITION),
        window,
        cx,
    );
    let backdrop = div()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .h(u(anim_h))
        .rounded(radius)
        .bg(surface)
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded(radius)
                .border_1()
                .border_color(gpui_kit::white().opacity(0.08)),
        );
    div()
        .id("voice-section")
        .debug_selector(|| "voice-section".into())
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap(u(MEMBER_ROW_GAP))
        .relative()
        .rounded(radius)
        .child(backdrop)
        .children(rows)
        .test_support()
        .into_any_element()
}

#[derive(Clone)]
pub struct MemberRowActions {
    /// The Member whose card a right-click asked for, and where the pointer was.
    pub open: Callback<(UserId, Point<Pixels>)>,
    pub watch: Callback<Sharer>,
    pub stop_watching: Callback<()>,
}

fn row_button(id: impl Into<ElementId>, radius: f32) -> ui::Button {
    ui::Button::new(id)
        .rounded(u(radius))
        .w_full()
        // Keep the speaking ring inside the button's content clip.
        .h(u(COMPACT_ROW_HEIGHT))
        .px_0()
        .justify_start()
}

pub(crate) fn join_voice_row(
    join: Join,
    radius: f32,
    active: f32,
    hover_alpha: f32,
    cx: &App,
) -> ui::Button {
    let avatar = AvatarSize::CompactRow.px();
    let ring_opacity = join_ring_opacity(active);
    let phone_opacity = (1. - active).clamp(0., 1.);
    let label_t = join_label_progress(active);
    let ink = if join == Join::Ready {
        cx.theme().foreground
    } else {
        ui::chrome_secondary()
    };
    let hover_ink = cx.theme().secondary_foreground;
    row_button("voice-join", radius)
        .debug_selector(|| "voice-join".into())
        .accessibility_label("Join Voice")
        .disabled(join != Join::Ready)
        .when(hover_alpha < 1., |b| {
            b.hover_bg(hover_ink.opacity(0.06 * hover_alpha))
                .active_bg(hover_ink.opacity(0.10 * hover_alpha))
        })
        .when_some(join.tooltip(), ui::Button::tooltip)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .px(u(COMPACT_ROW_PAD))
                .gap(u(COMPACT_ROW_GAP))
                .text_size(u(BODY_TEXT_SIZE))
                .line_height(u(BODY_LINE_HEIGHT))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(ink)
                .child(
                    div()
                        .relative()
                        .size(u(avatar))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(ring_opacity > 0.01, |d| {
                            d.child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .rounded_full()
                                    .border_1()
                                    .border_dashed()
                                    .border_color(ui::voice_join_ring(cx))
                                    .when(ring_opacity < 0.99, |r| r.opacity(ring_opacity)),
                            )
                        })
                        .when(phone_opacity > 0.01, |d| {
                            d.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .when(phone_opacity < 0.99, |p| p.opacity(phone_opacity))
                                    .child(Icon::new(IconName::Phone).size(u(ui::ICON_SM))),
                            )
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .when(label_t < 1., |d| {
                            d.relative()
                                .top(u(VOICE_SWAP_SHIFT * (1. - label_t)))
                                .opacity(label_t)
                        })
                        .child(truncated_text("join-voice-label", "Join Voice".into())),
                ),
        )
}

#[derive(IntoElement)]
pub struct MemberRow {
    model: MemberRowModel,
    known: bool,
    in_voice_group: bool,
    radius: f32,
    beside_page: bool,
    surface: Option<Hsla>,
    /// Their card is open: the row keeps the wash a hover gives it.
    open: bool,
    actions: Option<MemberRowActions>,
    image: Option<ImageSource>,
}

impl MemberRow {
    pub fn new(model: MemberRowModel, known: bool) -> Self {
        Self {
            model,
            known,
            in_voice_group: false,
            radius: ui::PAGE_RADIUS,
            beside_page: false,
            surface: None,
            open: false,
            actions: None,
            image: None,
        }
    }

    /// The Member's banner picture, once it is decoded.
    pub fn image(mut self, image: Option<ImageSource>) -> Self {
        self.image = image;
        self
    }

    pub fn in_voice_group(mut self, in_voice_group: bool) -> Self {
        self.in_voice_group = in_voice_group;
        self
    }

    pub(crate) fn radius(mut self, radius: f32) -> Self {
        self.radius = radius;
        self
    }

    pub(crate) fn beside_page(mut self, beside_page: bool) -> Self {
        self.beside_page = beside_page;
        self
    }

    pub fn surface(mut self, color: Hsla) -> Self {
        self.surface = Some(color);
        self
    }

    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    pub fn actions(mut self, actions: MemberRowActions) -> Self {
        self.actions = Some(actions);
        self
    }

    pub fn key(id: &UserId, in_voice_group: bool) -> SharedString {
        format!("{id}{}", in_voice_group as u8).into()
    }
}

impl RenderOnce for MemberRow {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let row = self.model;
        let in_voice_group = self.in_voice_group;
        let theme = cx.theme();
        let (fg, muted, danger) = (theme.foreground, ui::chrome_secondary(), theme.danger);
        let surface = self.surface.unwrap_or_else(|| Surface::Sheet.ink(cx));
        let key = Self::key(&row.id, in_voice_group);
        let dimmed = row.presence == Presence::Offline;
        let voice_shown = in_voice_group || row.is_me;
        let voice = row.voice.filter(|_| voice_shown);
        let speaking = self.known && voice.is_some_and(|v| v.speaking && !v.muted && !v.joining);
        let joining = voice.is_some_and(|v| v.joining);
        let has_banner = self.image.is_some();
        let dot = if in_voice_group {
            div()
                .size(u(DOT_SIZE))
                .flex_shrink_0()
                .rounded_full()
                .when(joining, |d| d.opacity(0.45))
                .bg(if speaking {
                    theme.success
                } else {
                    gpui_kit::white().opacity(0.30)
                })
                .into_any_element()
        } else {
            presence_badge_on(row.presence, self.known, DOT_SIZE, surface, cx)
                .unwrap_or_else(|| div().size(u(DOT_SIZE)).flex_shrink_0().into_any_element())
        };
        let rim = if speaking {
            Some(theme.success.opacity(0.90))
        } else if has_banner {
            Some(gpui_kit::white().opacity(0.08))
        } else {
            None
        };
        let show_voice_marks = !row.is_me;
        let mic = voice.filter(|v| show_voice_marks && v.muted).map(|_| {
            div()
                .id(SharedString::from(format!("muted-{}", row.id)))
                .flex()
                .child(
                    Icon::new(IconName::MicOff)
                        .size(u(ICON_MD))
                        .text_color(danger),
                )
                .debug_selector({
                    let name = row.name.clone();
                    move || format!("member-muted-{name}")
                })
                .tooltip(|_, cx| ui::tooltip("Muted", cx))
        });
        let deafened = voice.filter(|v| show_voice_marks && v.deafened).map(|_| {
            div()
                .id(SharedString::from(format!("deafened-{}", row.id)))
                .flex()
                .child(
                    Icon::new(IconName::HeadphoneOff)
                        .size(u(ICON_MD))
                        .text_color(danger),
                )
                .tooltip(|_, cx| ui::tooltip("Deafened", cx))
        });
        let has_status = mic.is_some() || deafened.is_some();
        let tile = row.tile.filter(|_| in_voice_group).map(|tile| {
            let tile = WatchTile::new(format!("watch-{}", row.name), tile, Sharer::of(&row));
            match self.actions.clone() {
                Some(a) => tile.on_press(Rc::new(move |press, window, cx| match press {
                    TilePress::Show(sharer) => (a.watch)(sharer, window, cx),
                    TilePress::Stop => (a.stop_watching)((), window, cx),
                })),
                None => tile,
            }
        });
        let name_id = SharedString::from(format!("name-{key}"));
        let has_tile = tile.is_some();
        let trailing_pad = if self.beside_page || has_tile {
            MEMBER_TRAILING_INSET - ui::SURFACE_PAD
        } else {
            COMPACT_ROW_PAD
        };
        let tile_spacer = has_tile.then(|| div().w(u(ui::BAR_CONTROL_H)).flex_shrink_0());
        let status_width = (usize::from(deafened.is_some()) + usize::from(mic.is_some())) as f32
            * (ICON_MD + MARK_GAP);
        let content = div()
            .relative()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .px(u(COMPACT_ROW_PAD + 2.))
            .when(self.beside_page || has_tile, |d| {
                d.pr(u(MEMBER_TRAILING_INSET - ui::SURFACE_PAD))
            })
            .child(
                div()
                    .flex_shrink_0()
                    .debug_selector({
                        let name = row.name.clone();
                        move || format!("member-avatar-{name}")
                    })
                    .child(dot),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .ml(u(BANNER_ROW_GAP))
                    .text_size(u(BODY_TEXT_SIZE))
                    .line_height(u(BODY_LINE_HEIGHT))
                    .font_weight(if has_banner {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(if dimmed || !self.known { muted } else { fg })
                    .child(truncated_text(name_id, row.name.clone()).debug_selector({
                        let name = row.name.clone();
                        move || format!("member-name-{name}")
                    })),
            )
            .when(has_tile || has_status, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .gap(u(MARK_GAP))
                        .ml(u(MARK_GAP))
                        .children(tile_spacer)
                        .children(deafened)
                        .children(mic),
                )
            });
        // WatchTile sits as a sibling of the row button (never nested inside it) so ARIA roles
        // stay valid and keyboard activation of Watch never opens the Member Card.
        let tile_overlay = tile.map(|tile| {
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .right(u(trailing_pad + status_width))
                .flex()
                .items_center()
                .child(tile)
        });
        let name = row.name.clone();
        let id = row.id.clone();
        let drawn = Rc::new(Cell::new(Bounds::<Pixels>::default()));
        let banner_surface = Surface::Sheet.ink(cx);
        let trigger = row_button(
            SharedString::from(format!("member-row-btn-{key}")),
            self.radius,
        )
        .relative()
        .accessibility_label(if row.is_me {
            format!("{name} (you)")
        } else {
            name.to_string()
        })
        .when(self.open, |b| b.bg(fg.opacity(0.09)))
        .selected(self.open)
        .when_some(self.actions.as_ref(), |b, actions| {
            let open = actions.open.clone();
            let id = id.clone();
            let drawn = drawn.clone();
            b.on_click(move |ev, window, cx| {
                let at = if ev.is_keyboard() {
                    let b = drawn.get();
                    point(b.right(), b.center().y)
                } else {
                    ev.position()
                };
                open((id.clone(), at), window, cx);
            })
        })
        .when_some(self.image, |b, img| {
            b.child(right_fade_banner(
                img,
                banner_surface,
                self.radius,
                dimmed || !self.known,
            ))
        })
        .child(content)
        .when_some(rim, |b, color| b.child(banner_rim(self.radius, color)));
        let prepaint_bounds = drawn.clone();
        div()
            .id(SharedString::from(format!("member-{name}")))
            .debug_selector(move || format!("member-row-{name}"))
            .relative()
            .w_full()
            .flex_shrink_0()
            .on_prepaint(move |bounds, _, _| prepaint_bounds.set(bounds))
            .child(trigger)
            .children(tile_overlay)
            .when_some(self.actions, |d, actions| {
                d.on_mouse_down(MouseButton::Right, move |ev, window, cx| {
                    (actions.open)((id.clone(), ev.position), window, cx)
                })
            })
            .test_support()
    }
}
