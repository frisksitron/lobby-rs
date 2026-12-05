use std::time::Duration;

use gpui_kit::{
    Animation, AnimationExt as _, AnyElement, App, ClickEvent, ElementId, InteractiveElement as _,
    IntoElement, ParentElement as _, Styled as _, TestSupportExt as _, Window,
    assets::IconName,
    base::{Transition, transition},
    div,
    prelude::FluentBuilder as _,
};

use super::member_row::{
    COMPACT_ROW_HEIGHT, COMPACT_ROW_PAD, VOICE_SWAP_SHIFT, VOICE_TRANSITION, join_voice_row,
};
use super::tokens::AvatarSize;
use super::voice_bar::{VoiceCall, VoiceFace, share_start_enabled};
use super::{ShareControl, VoiceBarActions, Waits, auth::ClickHandler};
use crate::kit::ActiveTheme as _;
use crate::scale::u;
use crate::ui::{self, Spinner};

const CONTROLS_GAP: f32 = 2.;
const NUDGE_RING_INSET: f32 = 2.;
const NUDGE_DURATION: Duration = Duration::from_millis(2400);
const NUDGE_BREATHS: f32 = 3.;

/// The top row of the Voice box in the member list: Join Voice while idle, or Leave Voice in the
/// call icon's spot balanced by a grouped Mute, Deafen and Share Screen pill while connecting or
/// In Voice.
pub(crate) fn voice_list_row(
    motion_key: impl Into<ElementId>,
    face: VoiceFace,
    actions: &VoiceBarActions,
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
    let ([mute, deafen, share], nudges) = match face {
        VoiceFace::Join(join) => {
            return join_voice_row(join, radius, 1. - active, cx)
                .on_click(single_clicks_only(&actions.join))
                .into_any_element();
        }
        VoiceFace::Connecting => (connecting_keys(), 0),
        VoiceFace::Controls { voice, waits } => {
            let press = ui::PressLink::new((motion_key, "deafen-press"), window, cx);
            (
                voice_keys(&voice, waits, actions, &press, cx),
                voice.mute_nudges,
            )
        }
    };
    // Center Leave Voice on the same column as Join Voice's phone ring and the avatars below,
    // and mirror that inset on the right for the Mute / Deafen / Share Screen pill.
    let half = (ui::BAR_CONTROL_H - AvatarSize::CompactRow.px()) / 2.;
    let edge_pad = COMPACT_ROW_PAD - half;
    let well = ui::voice_control_well();
    let leave = div()
        .rounded_full()
        .bg(well)
        .flex_shrink_0()
        .child(leave_key(actions, cx));
    let controls = div()
        .h(u(ui::BAR_CONTROL_H))
        .rounded_full()
        .bg(well)
        .flex()
        .items_center()
        .gap(u(CONTROLS_GAP))
        .when(active < 1., |d| {
            d.relative()
                .top(u(VOICE_SWAP_SHIFT * (1. - active)))
                .opacity(0.2 + 0.8 * active)
        })
        .child(mute_slot(mute, nudges, cx))
        .child(deafen)
        .child(share);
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

fn leave_key(actions: &VoiceBarActions, cx: &App) -> ui::Button {
    let theme = cx.theme();
    key("voice-leave")
        .icon(key_icon(IconName::PhoneOff))
        .accessibility_label("Leave Voice")
        .tooltip("Leave Voice")
        .hover_bg(theme.button_danger)
        .hover_fg(theme.button_danger_foreground)
        .active_bg(theme.button_danger_active)
        .on_click(single_clicks_only(&actions.leave))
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
) -> [ui::Button; 3] {
    let unmute_wait = waits.unmute;
    let VoiceCall {
        muted,
        deafened,
        ref share,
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
    let share_key = share_button(share, reconnecting, actions, cx)
        .when(waits.share && matches!(share, ShareControl::Off), |b| {
            b.disabled(true)
        })
        .toggled(!matches!(share, ShareControl::Off));
    [mute, deafen, share_key]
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
