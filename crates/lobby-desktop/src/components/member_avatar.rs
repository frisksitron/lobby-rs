//! A Member's avatar with a ring while they speak, dimming while their Voice connects, and
//! the presence badge. Idle has a crescent, Do Not Disturb a bar, and offline can show a ring.

use gpui_kit::{
    AnyElement, App, ElementId, Hsla, ImageSource, IntoElement, ParentElement as _, RenderOnce,
    SharedString, Styled as _, Window, base::spring, div, prelude::FluentBuilder as _,
};
use lobby_protocol::{Presence, VoiceState};

use super::{
    Avatar,
    tokens::{AvatarSize, idle_color},
};
use crate::kit::ActiveTheme as _;
use crate::scale::u;
use crate::ui::motion;

const SPEAKING_RING: f32 = 1.5;
const SPEAKING_GAP: f32 = 1.5;
const PRESENCE_RING: f32 = 2.;
const BADGE_SIZE: f32 = 8.;
const BADGE_REACH: f32 = 3.;

fn presence_badge_on(
    presence: Presence,
    known: bool,
    size: f32,
    background: Hsla,
    cx: &App,
) -> Option<AnyElement> {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let (idle, dnd) = if known {
        (idle_color(theme), theme.red)
    } else {
        (muted, muted)
    };
    let colours = crate::ui::contrast::colours(cx);
    let bar = if known {
        colours.dnd_bar
    } else {
        colours.cached_dnd_bar
    };
    let base = || {
        div()
            .size(u(size))
            .flex_shrink_0()
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
    };
    Some(match presence {
        Presence::Online => return None,
        Presence::Idle => base()
            .bg(idle)
            .relative()
            .child(
                div()
                    .size(u(size * 0.55))
                    .rounded_full()
                    .bg(background)
                    .absolute()
                    .top_0()
                    .right_0(),
            )
            .into_any_element(),
        Presence::Dnd => base()
            .bg(dnd)
            .child(
                div()
                    .w(u((size * 0.55).round()))
                    .h(u((size * 0.18).max(1.5)))
                    .rounded_full()
                    .bg(bar),
            )
            .into_any_element(),
        Presence::Offline => base()
            .border(u(1.5))
            .border_color(colours.offline_ring)
            .bg(background)
            .into_any_element(),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AvatarState {
    pub presence: Option<Presence>,
    pub known: bool,
    pub voice: Option<VoiceState>,
}

#[derive(IntoElement)]
pub struct MemberAvatar {
    id: ElementId,
    name: SharedString,
    state: AvatarState,
    image: Option<ImageSource>,
    surface: Option<Hsla>,
}

impl MemberAvatar {
    pub fn new(
        id: impl Into<ElementId>,
        name: impl Into<SharedString>,
        state: AvatarState,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            state,
            image: None,
            surface: None,
        }
    }

    pub fn image(mut self, image: Option<ImageSource>) -> Self {
        self.image = image;
        self
    }

    pub fn surface(mut self, color: Hsla) -> Self {
        self.surface = Some(color);
        self
    }
}

impl RenderOnce for MemberAvatar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let surface = self.surface.unwrap_or(theme.background);
        let speaking_color = theme.success;
        let voice = self.state.voice;
        // Speaking is live; the last known one would ring for nobody.
        let speaking =
            self.state.known && voice.is_some_and(|v| v.speaking && !v.muted && !v.joining);
        let ring = spring(
            (self.id.clone(), "ring"),
            if speaking { 1. } else { 0. },
            motion::QUICK,
            window,
            cx,
        );
        let joining = voice.is_some_and(|v| v.joining);
        let offline = self.state.known && self.state.presence == Some(Presence::Offline);
        let badge = self
            .state
            .presence
            .filter(|p| *p != Presence::Offline)
            .and_then(|p| presence_badge_on(p, self.state.known, BADGE_SIZE, surface, cx));
        let size = AvatarSize::CompactRow;
        let outer = size.px();
        let reach = SPEAKING_RING + SPEAKING_GAP;
        div()
            .relative()
            .flex_shrink_0()
            .size(u(outer))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .when(joining, |d| d.opacity(0.45))
                    .when(offline, |d| d.opacity(0.5))
                    .when(!self.state.known, |d| d.opacity(0.55))
                    .child(
                        Avatar::member(self.name.clone())
                            .size(size)
                            .image(self.image),
                    ),
            )
            .when(ring > 0., |d| {
                d.child(
                    div()
                        .absolute()
                        .top(u(-reach))
                        .left(u(-reach))
                        .size(u(outer + 2. * reach))
                        .rounded_full()
                        .border(u(SPEAKING_RING))
                        .border_color(speaking_color)
                        .opacity(ring)
                        .child(
                            div()
                                .size_full()
                                .rounded_full()
                                .border(u(SPEAKING_GAP))
                                .border_color(surface),
                        ),
                )
            })
            .children(badge.map(|badge| {
                div()
                    .absolute()
                    .bottom(u(-BADGE_REACH))
                    .right(u(-BADGE_REACH))
                    .p(u(PRESENCE_RING))
                    .rounded_full()
                    .bg(surface)
                    .child(badge)
            }))
    }
}
