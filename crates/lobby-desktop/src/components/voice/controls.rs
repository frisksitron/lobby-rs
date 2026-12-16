use std::{cell::Cell, rc::Rc, time::Duration};

use gpui::{
    Anchor, Animation, AnimationExt as _, AnyElement, App, Bounds, Canvas, ClickEvent, ElementId,
    FontWeight, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, PathBuilder,
    Pixels, Styled as _, Window, canvas, deferred, div, point, prelude::FluentBuilder as _,
    relative,
};
use lobby_client::copy;

use super::bar::{ShareControl, VoiceBarActions, VoiceCall, VoiceFace, Waits, share_start_enabled};
use crate::components::{
    members::row::{
        COMPACT_ROW_GAP, COMPACT_ROW_HEIGHT, COMPACT_ROW_PAD, VOICE_SWAP_SHIFT, VOICE_TRANSITION,
        join_label_progress, join_ring_opacity, join_voice_row,
    },
    tokens::{AvatarSize, BODY_LINE_HEIGHT, BODY_TEXT_SIZE},
};
use crate::scale::{device, u};
use crate::ui::{
    self, ActiveTheme as _, ClickHandler, ElementExt as _, IconName, POPUP_PRIORITY, Positioner,
    Spinner, TestSupportExt as _,
    motion::{Reveal, Side, Transition, transition},
};

const CONTROLS_GAP: f32 = 2.;
const LEAVE_PILL_W: f32 = 78.;
const JOIN_HOVER_FADE: Duration = Duration::from_millis(120);
const NUDGE_RING_INSET: f32 = 2.;
const NUDGE_DURATION: Duration = Duration::from_millis(2400);
const NUDGE_BREATHS: f32 = 3.;
const HINT_RING_INSET: f32 = -3.;
const HINT_PULSE: Duration = Duration::from_millis(1800);
const CALLOUT_W: f32 = 244.;
const CALLOUT_PAD: f32 = 12.;
const CALLOUT_RADIUS: f32 = ui::overlay_radius(ui::BORDER + CALLOUT_PAD);
const CALLOUT_GAP: f32 = 10.;
const CALLOUT_MARGIN: f32 = 8.;
const BEAK_LEN: f32 = 7.;
const BEAK_SPAN: f32 = 14.;
const BEAK_OFFSET: f32 = 24.;

pub(crate) type DismissHandler = Rc<dyn Fn(&mut Window, &mut App)>;

fn leave_pill_width(active: f32) -> f32 {
    ui::BAR_CONTROL_H + (LEAVE_PILL_W - ui::BAR_CONTROL_H) * active
}

fn leave_label_progress(active: f32) -> f32 {
    ((active - 0.28) / 0.72).clamp(0., 1.)
}

/// Crossfades Phone -> PhoneOff inside a fixed slot so the call icon never moves during Join/Leave.
fn call_icon_crossfade(active: f32, show_phone: bool) -> impl IntoElement {
    let phone_opacity = (1. - active).clamp(0., 1.);
    div()
        .relative()
        .size(u(ui::ICON_SM))
        .flex_shrink_0()
        .when(show_phone && phone_opacity > 0.01, |d| {
            d.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .opacity(phone_opacity)
                    .child(key_icon(IconName::Phone)),
            )
        })
        .when(active > 0.01, |d| {
            d.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(active < 0.99, |d| d.opacity(active))
                    .child(key_icon(IconName::PhoneOff)),
            )
        })
}

/// Left-anchored interior of the Leave pill: the icon stays in a fixed square slot and "Leave"
/// stays anchored beside it so the pill reveals it left-to-right without clipping the "L".
fn leave_pill_content(active: f32, show_phone: bool) -> impl IntoElement {
    let label_t = leave_label_progress(active);
    div()
        .w_full()
        .min_w_0()
        .h_full()
        .overflow_hidden()
        .flex()
        .items_center()
        .child(
            div()
                .size(u(ui::BAR_CONTROL_H))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .child(call_icon_crossfade(active, show_phone)),
        )
        .child(
            div().flex_1().min_w_0().overflow_hidden().child(
                div()
                    .whitespace_nowrap()
                    .when(label_t < 1., |d| d.opacity(label_t))
                    .child("Leave"),
            ),
        )
}

/// The top row of the Voice box in the member list: Join Voice while idle, or Leave Voice in the
/// call icon's spot balanced by a grouped Mute, Deafen and Share Screen pill while connecting or
/// In Voice.
pub(crate) fn voice_list_row(
    motion_key: impl Into<ElementId>,
    face: VoiceFace,
    actions: &VoiceBarActions,
    share_hint: Option<DismissHandler>,
    radius: f32,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let motion_key = motion_key.into();
    let in_voice = !matches!(face, VoiceFace::Join(_));
    let active = transition(
        (motion_key.clone(), "face"),
        if in_voice { 1_f32 } else { 0. },
        Transition::new(VOICE_TRANSITION),
        window,
        cx,
    )
    .clamp(0., 1.);
    // Hold back Join Voice's hover wash until the purple Voice box finishes shrinking back into
    // the top row, so the box stays one solid colour while animating up.
    let join_hover = transition(
        (motion_key.clone(), "join-hover"),
        if !in_voice && active <= 0.05 {
            1_f32
        } else {
            0.
        },
        Transition::new(JOIN_HOVER_FADE),
        window,
        cx,
    )
    .clamp(0., 1.);
    let join_hover = if active > 0.05 { 0. } else { join_hover };
    // Center Leave Voice on the same column as Join Voice's phone ring and mirror that inset on
    // the right for the Mute / Deafen / Share Screen pill.
    let ring_size = AvatarSize::CompactRow.px();
    let half = (ui::BAR_CONTROL_H - ring_size) / 2.;
    let edge_pad = COMPACT_ROW_PAD - half;
    let well = ui::voice_control_well();
    let pill_w = leave_pill_width(active);
    let well_bg = well.alpha(well.a * (active * 1.5).clamp(0., 1.));
    let (mute, deafen, share, nudges) = match face {
        VoiceFace::Join(join) => {
            let row = join_voice_row(join, radius, active, join_hover, cx)
                .on_click(single_clicks_only(&actions.join));
            if active <= 0.01 {
                return row.into_any_element();
            }
            // Mirror the Join animation in reverse: collapse the Leave pill into the stationary
            // phone icon, dissolving any danger click tint back into the dark well while Join
            // Voice rises back in.
            let theme = cx.theme();
            let danger_t = ((active - 0.35) / 0.65).clamp(0., 1.);
            let ghost_bg = well_bg.blend(theme.button_danger.alpha(danger_t * 0.85));
            let ghost_fg = if danger_t > 0.3 {
                theme.button_danger_foreground
            } else {
                theme.secondary_foreground
            };
            let ghost_leave = div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(u(edge_pad))
                .flex()
                .items_center()
                .child(
                    div()
                        .w(u(pill_w))
                        .h(u(ui::BAR_CONTROL_H))
                        .rounded_full()
                        .bg(ghost_bg)
                        .overflow_hidden()
                        .text_sm()
                        .line_height(relative(1.25))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(ghost_fg)
                        .child(leave_pill_content(active, false)),
                );
            let ghost_controls = div()
                .absolute()
                .top_0()
                .bottom_0()
                .right(u(edge_pad))
                .flex()
                .items_center()
                .opacity(active)
                .child(
                    div()
                        .h(u(ui::BAR_CONTROL_H))
                        .rounded_full()
                        .bg(well)
                        .flex()
                        .items_center()
                        .gap(u(CONTROLS_GAP))
                        .children(
                            [IconName::Mic, IconName::Headphones, IconName::ScreenShare].map(
                                |icon| {
                                    div()
                                        .size(u(ui::BAR_CONTROL_H))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_color(cx.theme().foreground)
                                        .child(key_icon(icon))
                                },
                            ),
                        ),
                );
            return div()
                .relative()
                .w_full()
                .child(row)
                .child(ghost_leave)
                .child(ghost_controls)
                .into_any_element();
        }
        VoiceFace::Connecting => {
            let [m, d, s] = connecting_keys();
            (m, d, Some(s), 0)
        }
        VoiceFace::Controls { voice, waits } => {
            let press = ui::PressLink::new((motion_key, "deafen-press"), window, cx);
            let (m, d, s) = voice_keys(&voice, waits, actions, &press, cx);
            (m, d, s, voice.mute_nudges)
        }
    };
    let ring_opacity = join_ring_opacity(active);
    let ghost_ring = (ring_opacity > 0.01).then(|| {
        div()
            .absolute()
            .left(u(COMPACT_ROW_PAD))
            .top(u((COMPACT_ROW_HEIGHT - ring_size) / 2.))
            .size(u(ring_size))
            .rounded_full()
            .border_1()
            .border_dashed()
            .border_color(ui::voice_join_ring(cx))
            .opacity(ring_opacity)
    });
    let join_label_t = join_label_progress(active);
    let ghost_join_label = (join_label_t > 0.01).then(|| {
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .left(u(COMPACT_ROW_PAD + ring_size + COMPACT_ROW_GAP))
            .flex()
            .items_center()
            .text_size(u(BODY_TEXT_SIZE))
            .line_height(u(BODY_LINE_HEIGHT))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(cx.theme().foreground)
            .child(
                div()
                    .relative()
                    .top(u(VOICE_SWAP_SHIFT * (1. - join_label_t)))
                    .opacity(join_label_t)
                    .child("Join Voice"),
            )
    });
    let leave = div()
        .w(u(pill_w))
        .h(u(ui::BAR_CONTROL_H))
        .rounded_full()
        .bg(well_bg)
        .flex_shrink_0()
        .child(leave_key(actions, active, cx));
    let controls = div()
        .h(u(ui::BAR_CONTROL_H))
        .rounded_full()
        .bg(well)
        .flex()
        .items_center()
        .gap(u(CONTROLS_GAP))
        .when(active < 1., |d| d.opacity(active))
        .child(mute_slot(mute, nudges, cx))
        .child(deafen)
        .children(share.map(|s| share_slot(s, share_hint, window, cx)));
    div()
        .id("voice-controls")
        .debug_selector(|| "voice-controls".into())
        .relative()
        .w_full()
        .h(u(COMPACT_ROW_HEIGHT))
        .px(u(edge_pad))
        .flex()
        .items_center()
        .justify_between()
        .children(ghost_ring)
        .children(ghost_join_label)
        .child(leave)
        .child(controls)
        .test_support()
        .into_any_element()
}

fn key(id: &'static str) -> ui::Button {
    ui::Button::new(id)
        .debug_selector(move || id.into())
        .variant(ui::Variant::Quiet)
        .size(ui::Size::Bar)
        .p_0()
        .w(u(ui::BAR_CONTROL_H))
        .h(u(ui::BAR_CONTROL_H))
        .rounded_full()
        .hover_bg(ui::voice_control_hover())
        .active_bg(ui::voice_control_active())
}

fn leave_key(actions: &VoiceBarActions, active: f32, cx: &App) -> ui::Button {
    let theme = cx.theme();
    ui::Button::new("voice-leave")
        .debug_selector(|| "voice-leave".into())
        .variant(ui::Variant::Quiet)
        .size(ui::Size::Bar)
        .p_0()
        .w_full()
        .h(u(ui::BAR_CONTROL_H))
        .rounded_full()
        .accessibility_label("Leave Voice")
        .tooltip("Leave Voice")
        .hover_bg(theme.button_danger)
        .hover_fg(theme.button_danger_foreground)
        .active_bg(theme.button_danger_active)
        .on_click(single_clicks_only(&actions.leave))
        .child(leave_pill_content(active, true))
}

fn key_icon(icon: IconName) -> ui::Icon {
    ui::Icon::new(icon).size(u(ui::ICON_SM))
}

fn connecting_keys() -> [ui::Button; 3] {
    [
        key("voice-mute")
            .icon(key_icon(IconName::Mic))
            .accessibility_label("Mute")
            .tooltip("Mute"),
        key("voice-deafen")
            .icon(key_icon(IconName::Headphones))
            .accessibility_label("Deafen")
            .tooltip("Deafen"),
        key("share-screen")
            .icon(key_icon(IconName::ScreenShare))
            .accessibility_label("Share Screen")
            .tooltip("Share Screen"),
    ]
    .map(|b| b.disabled(true).toggled(false))
}

fn single_clicks_only(
    action: &ClickHandler,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let action = action.clone();
    move |event, window, cx| {
        if event.click_count() < 2 {
            action(event, window, cx);
        }
    }
}

fn voice_keys(
    voice: &VoiceCall,
    waits: Waits,
    actions: &VoiceBarActions,
    deafen_press: &ui::PressLink,
    cx: &App,
) -> (ui::Button, ui::Button, Option<ui::Button>) {
    let unmute_wait = waits.unmute;
    let VoiceCall {
        muted,
        deafened,
        ref share,
        can_share,
        reconnecting,
        ..
    } = *voice;
    let theme = cx.theme();
    let danger_fill = |b: ui::Button| {
        b.bg(theme.button_danger)
            .text_color(theme.button_danger_foreground)
            .hover_bg(theme.button_danger_hover)
            .active_bg(theme.button_danger_active)
    };
    let mute = key("voice-mute")
        .accessibility_label(if muted { "Unmute" } else { "Mute" })
        .icon(key_icon(if muted {
            IconName::MicOff
        } else {
            IconName::Mic
        }))
        .when(muted, danger_fill)
        .toggled(muted)
        .disabled(muted && unmute_wait)
        .tooltip(match (muted, unmute_wait) {
            (true, true) => "You can unmute again in a moment",
            (true, false) if deafened => "Unmute and undeafen",
            (true, false) => "Unmute",
            (false, _) => "Mute",
        })
        .when(!muted, |b| b.pressed_with(deafen_press))
        .on_click(single_clicks_only(&actions.mute));
    let deafen = key("voice-deafen")
        .accessibility_label(if deafened { "Undeafen" } else { "Deafen" })
        .icon(key_icon(if deafened {
            IconName::HeadphoneOff
        } else {
            IconName::Headphones
        }))
        .when(deafened, danger_fill)
        .toggled(deafened)
        .disabled(deafened && unmute_wait)
        .tooltip(match (deafened, unmute_wait) {
            (true, true) => "You can undeafen again in a moment",
            (true, false) => "Undeafen",
            (false, _) => "Deafen",
        })
        .presses(deafen_press)
        .on_click(single_clicks_only(&actions.deafen));
    let share_key = can_share.then(|| {
        share_button(share, reconnecting, actions, cx)
            .when(waits.share && matches!(share, ShareControl::Off), |b| {
                b.disabled(true)
            })
            .toggled(!matches!(share, ShareControl::Off))
    });
    (mute, deafen, share_key)
}

fn share_button(
    share: &ShareControl,
    reconnecting: bool,
    actions: &VoiceBarActions,
    cx: &App,
) -> ui::Button {
    const DROPPED: &str = "The connection dropped. Getting Voice back…";
    let theme = cx.theme();
    let spinner = || Spinner::new().size(u(ui::ICON_XS));
    let stop = || {
        key("share-stop")
            .accessibility_label("Stop sharing")
            .text_color(theme.link)
            .on_click(single_clicks_only(&actions.stop_share))
    };
    match share {
        ShareControl::Off if reconnecting => key("voice-reconnecting")
            .accessibility_label("Reconnecting")
            .child(spinner())
            .disabled(true)
            .tooltip(DROPPED),
        ShareControl::Starting { source } | ShareControl::Live { source } if reconnecting => stop()
            .child(spinner())
            .tooltip(format!("{DROPPED} Click to stop sharing {source}.")),
        ShareControl::Off => {
            let b = key("share-screen")
                .accessibility_label("Share Screen")
                .icon(key_icon(IconName::ScreenShare));
            if share_start_enabled(share, reconnecting) {
                b.tooltip("Share Screen")
                    .on_click(single_clicks_only(&actions.share))
            } else {
                b.disabled(true)
                    .tooltip(lobby_client::share_blocked().unwrap().to_string())
            }
        }
        ShareControl::Starting { source } => stop()
            .child(spinner())
            .tooltip(format!("Starting {source}. Click to stop.")),
        ShareControl::Live { source } => stop()
            .icon(key_icon(IconName::ScreenShare))
            .bg(theme.button_primary)
            .text_color(theme.button_primary_foreground)
            .hover_bg(theme.button_primary_hover)
            .active_bg(theme.button_primary_active)
            .tooltip(format!(
                "Everyone in Voice can watch {source}. Click to stop."
            )),
    }
}

fn mute_slot(mute: ui::Button, nudges: u32, cx: &App) -> impl IntoElement {
    let ring = (nudges > 0 && !cx.reduce_motion()).then(|| {
        div()
            .absolute()
            .inset(u(NUDGE_RING_INSET))
            .rounded_full()
            .border_2()
            .border_color(cx.theme().danger)
            .with_animation(
                ("mute-nudge", nudges as usize),
                Animation::new(NUDGE_DURATION),
                |ring, delta| {
                    ring.opacity((delta * std::f32::consts::PI * NUDGE_BREATHS).sin().abs())
                },
            )
    });
    div()
        .relative()
        .flex()
        .items_center()
        .flex_shrink_0()
        .child(mute)
        .children(ring)
}

fn share_slot(
    share: ui::Button,
    hint: Option<DismissHandler>,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement {
    let stop_bounds = window
        .use_keyed_state("share-stop-bounds", cx, |_, _| {
            Rc::new(Cell::new(None::<Bounds<Pixels>>))
        })
        .read(cx)
        .clone();
    let show_hint = hint.is_some();
    let reveal = Reveal::new("share-stop-hint", show_hint, window, cx);
    let ring = show_hint.then(|| {
        let base = div()
            .absolute()
            .inset(u(HINT_RING_INSET))
            .rounded_full()
            .border_2()
            .border_color(cx.theme().ring);
        if cx.reduce_motion() {
            base.into_any_element()
        } else {
            base.with_animation(
                "share-hint-pulse",
                Animation::new(HINT_PULSE).repeat(),
                |ring, delta| {
                    let pulse = (delta * std::f32::consts::PI).sin();
                    ring.opacity(0.25 + 0.75 * pulse)
                },
            )
            .into_any_element()
        }
    });
    let callout = (reveal.is_drawn())
        .then(|| stop_bounds.get())
        .flatten()
        .map(|bounds| share_callout(bounds, reveal, hint, window, cx));
    div()
        .id("share-slot")
        .relative()
        .flex()
        .items_center()
        .flex_shrink_0()
        .on_prepaint(move |bounds, _, _| stop_bounds.set(Some(bounds)))
        .child(share)
        .children(ring)
        .children(callout)
}

fn share_callout(
    bounds: Bounds<Pixels>,
    reveal: Reveal,
    on_dismiss: Option<DismissHandler>,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let (fill, fg, rim) = (
        theme.primary,
        theme.primary_foreground,
        theme.ring.opacity(0.7),
    );
    let margin = device(CALLOUT_MARGIN, window);
    let place_right = window.viewport_size().width - bounds.right()
        >= device(CALLOUT_W + BEAK_LEN + CALLOUT_GAP + CALLOUT_MARGIN, window);
    let (at, side, callout) = if place_right {
        let at = point(
            bounds.right() + device(CALLOUT_GAP, window),
            bounds.center().y - device(BEAK_OFFSET, window),
        );
        let beak = beak_canvas(true, fill, rim, window)
            .absolute()
            .left(u(-BEAK_LEN))
            .top(u(BEAK_OFFSET - BEAK_SPAN / 2.))
            .w(u(BEAK_LEN))
            .h(u(BEAK_SPAN));
        let card = callout_card(fill, fg, rim, on_dismiss);
        (at, Side::Left, div().relative().child(card).child(beak))
    } else {
        let at = point(
            (bounds.center().x - device(CALLOUT_W / 2., window)).max(margin),
            bounds.bottom() + device(CALLOUT_GAP, window),
        );
        let beak_x = (bounds.center().x - at.x - device(BEAK_SPAN / 2., window))
            .max(device(CALLOUT_RADIUS, window));
        let beak = beak_canvas(false, fill, rim, window)
            .absolute()
            .top(u(-BEAK_LEN))
            .left(beak_x)
            .w(u(BEAK_SPAN))
            .h(u(BEAK_LEN));
        let card = callout_card(fill, fg, rim, on_dismiss);
        (at, Side::Top, div().relative().child(card).child(beak))
    };
    deferred(
        Positioner::corner(Anchor::TopLeft, at)
            .margin(margin)
            .occlude()
            .child(reveal.apply(callout, side)),
    )
    .with_priority(POPUP_PRIORITY)
    .into_any_element()
}

fn callout_card(
    fill: Hsla,
    fg: Hsla,
    rim: Hsla,
    on_dismiss: Option<DismissHandler>,
) -> impl IntoElement {
    let dismiss = ui::Button::new("share-hint-dismiss")
        .debug_selector(|| "share-hint-dismiss".into())
        .size(ui::Size::Bar)
        .bg(fg)
        .text_color(fill)
        .hover_bg(fg.opacity(0.9))
        .hover_fg(fill)
        .active_bg(fg.opacity(0.82))
        .label(copy::GOT_IT)
        .when_some(on_dismiss, |btn, dismiss| {
            btn.on_click(move |_, window, cx| dismiss(window, cx))
        });
    div()
        .id("share-stop-hint")
        .debug_selector(|| "share-stop-hint".into())
        .w(u(CALLOUT_W))
        .p(u(CALLOUT_PAD))
        .rounded(u(CALLOUT_RADIUS))
        .bg(fill)
        .border_1()
        .border_color(rim)
        .shadow_lg()
        .flex()
        .flex_col()
        .gap(u(8.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(u(6.))
                .child(
                    ui::Icon::new(IconName::ScreenShare)
                        .size(u(ui::ICON_SM))
                        .text_color(fg)
                        .flex_shrink_0(),
                )
                .child(
                    div()
                        .text_size(u(BODY_TEXT_SIZE))
                        .line_height(u(BODY_LINE_HEIGHT))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(fg)
                        .child(copy::SHARE_STILL_RUNNING_TITLE),
                ),
        )
        .child(
            div()
                .text_xs()
                .line_height(u(17.))
                .text_color(fg.opacity(0.9))
                .child(copy::SHARE_STILL_RUNNING_BODY),
        )
        .child(div().flex().justify_end().child(dismiss))
        .test_support()
}

/// Paints the callout's directional pointer triangle, overlapping the card border so there is no
/// seam between the beak and the card.
fn beak_canvas(points_left: bool, fill: Hsla, rim: Hsla, window: &Window) -> Canvas<()> {
    let overlap = device(1.5, window);
    let edge = device(1., window);
    canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, (), window, _| {
            let [tip, a, b, a_in, b_in] = if points_left {
                let x_base = bounds.right() + overlap;
                [
                    point(bounds.left(), bounds.center().y),
                    point(bounds.right(), bounds.top()),
                    point(bounds.right(), bounds.bottom()),
                    point(x_base, bounds.top()),
                    point(x_base, bounds.bottom()),
                ]
            } else {
                let y_base = bounds.bottom() + overlap;
                [
                    point(bounds.center().x, bounds.top()),
                    point(bounds.left(), bounds.bottom()),
                    point(bounds.right(), bounds.bottom()),
                    point(bounds.left(), y_base),
                    point(bounds.right(), y_base),
                ]
            };
            let mut body = PathBuilder::fill();
            body.move_to(tip);
            body.line_to(a);
            body.line_to(a_in);
            body.line_to(b_in);
            body.line_to(b);
            body.close();
            if let Ok(path) = body.build() {
                window.paint_path(path, fill);
            }
            let mut stroke = PathBuilder::stroke(edge);
            stroke.move_to(a);
            stroke.line_to(tip);
            stroke.line_to(b);
            if let Ok(path) = stroke.build() {
                window.paint_path(path, rim);
            }
        },
    )
}
