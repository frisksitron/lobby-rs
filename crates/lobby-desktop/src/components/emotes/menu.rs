//! Floating `:emote...` autocomplete menu above the composer, showing live 7TV emote previews
//! alongside each `:name:` (same interaction model as `components::composer::mention_menu`).

use gpui_kit::{
    App, Corners, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    SharedString, Styled as _, TestSupportExt as _, div, prelude::FluentBuilder as _,
};
use lobby_protocol::Emote;

use super::images::{EmotePictureOf, EmoteSlot, emote_box, synced_emote_img};
use crate::components::{Callback, tokens::BORDER};
use crate::kit::ActiveTheme as _;
use crate::scale::u;
use crate::ui::Surface;

const WIDTH: f32 = 250.;
const PAD: f32 = 4.;
const ROW_H: f32 = 30.;
const PREVIEW_H: f32 = 22.;
const PREVIEW_SLOT_W: f32 = 44.;
const RADIUS: f32 = crate::ui::overlay_radius(BORDER + PAD);

/// The sheet over matching `emotes`, the `selected` one highlighted.
pub fn emote_menu(
    emotes: &[Emote],
    selected: usize,
    load: &EmotePictureOf,
    on_pick: Callback<usize>,
    cx: &mut App,
) -> impl IntoElement {
    let (fg, muted, hover, active, placeholder) = {
        let theme = cx.theme();
        (
            theme.foreground,
            theme.muted_foreground,
            theme.accent,
            theme.secondary_active,
            theme.secondary.opacity(0.45),
        )
    };
    let item_radius = crate::ui::nested_radius(RADIUS, BORDER + PAD);
    let rows: Vec<_> = emotes
        .iter()
        .enumerate()
        .map(|(i, emote)| {
            let on_pick = on_pick.clone();
            let (w, h) = emote_box(emote.width, emote.height, PREVIEW_H);
            let w = w.min(PREVIEW_SLOT_W);
            let slot = load(&emote.seven_tv_id, cx);
            let preview = match slot {
                EmoteSlot::Ready(texture) => div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(u(w))
                    .h(u(h))
                    .child(synced_emote_img(texture)),
                EmoteSlot::Loading | EmoteSlot::Failed => div()
                    .w(u(w))
                    .h(u(h))
                    .rounded(u(item_radius))
                    .bg(placeholder),
            };
            div()
                .id(SharedString::from(format!("emote-ac-{}", emote.name)))
                .test_support()
                .flex()
                .items_center()
                .gap(u(8.))
                .h(u(ROW_H))
                .px(u(6.))
                .rounded(u(item_radius))
                .text_sm()
                .text_color(fg)
                .cursor_pointer()
                .when_else(
                    i == selected,
                    |d| d.bg(active),
                    |d| d.hover(move |d| d.bg(hover)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .w(u(PREVIEW_SLOT_W))
                        .h(u(PREVIEW_H))
                        .child(preview),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(format!(":{}:", emote.name)),
                )
                .when(emote.animated, |d| {
                    d.child(
                        div()
                            .flex_shrink_0()
                            .text_xs()
                            .text_color(muted)
                            .child("GIF"),
                    )
                })
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    cx.stop_propagation();
                    on_pick(i, window, cx);
                })
        })
        .collect();
    Surface::Menu
        .div(Corners::all(RADIUS), cx)
        .id("emote-menu")
        .test_support()
        .w(u(WIDTH))
        .p(u(PAD))
        .flex()
        .flex_col()
        .children(rows)
}
