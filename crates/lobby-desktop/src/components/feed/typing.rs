//! The floating typing indicator shown over the foot of the chat feed.

use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, App, Empty, InteractiveElement as _, IntoElement,
    ParentElement as _, RenderOnce, SharedString, Styled as _, Window, div,
    prelude::FluentBuilder as _, pulsating_between,
};

use super::{AVATAR_GAP, ContentColumn, feed_chip};
use crate::{
    components::PULSE_FPS,
    scale::u,
    ui::{
        ActiveTheme as _, TestSupportExt as _,
        motion::{self, spring},
    },
};

/// Who is typing, floating over the feed's foot. It fades in and out on [`motion::QUICK`] and keeps
/// its words while it fades out. Draw it on every frame of its view, typing or not.
#[derive(IntoElement)]
pub struct TypingLine {
    line: Option<SharedString>,
    column: ContentColumn,
}

impl TypingLine {
    pub fn new(line: Option<SharedString>, column: ContentColumn) -> Self {
        Self { line, column }
    }
}

impl RenderOnce for TypingLine {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let last = window.use_keyed_state("typing-line-last", cx, |_, _| None::<SharedString>);
        if self.line.is_some() && *last.read(cx) != self.line {
            last.update(cx, |last, _| last.clone_from(&self.line));
        }
        let target = if self.line.is_some() { 1. } else { 0. };
        let shown = spring("typing-line-shown", target, motion::QUICK, window, cx);
        let Some(line) = last.read(cx).clone().filter(|_| shown > 0.) else {
            return Empty.into_any_element();
        };
        let muted = cx.theme().muted_foreground;
        let dot = |i: usize| {
            let pulse = pulsating_between(0.25, 1.);
            // The offset goes on the time, before the pulse: added after, it wrapped from full to
            // dim in one frame.
            let offset = (2 - i) as f32 / 3.;
            div().size(u(4.)).rounded_full().bg(muted).with_animation(
                ("typing-dot", i),
                Animation::new(Duration::from_millis(1200))
                    .repeat()
                    .with_max_fps(PULSE_FPS),
                move |d, t| d.opacity(pulse((t + offset) % 1.)),
            )
        };
        div()
            .id("typing-line")
            .absolute()
            .bottom_0()
            .left_0()
            .right_0()
            .h(u(self.column.foot_room()))
            .px(u(self.column.visible_inset()))
            .flex()
            .items_center()
            .text_xs()
            .text_color(muted)
            .when(shown < 1., |d| d.opacity(shown))
            .child(
                feed_chip()
                    .flex()
                    .items_center()
                    .min_w_0()
                    .gap(u(AVATAR_GAP))
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(u(3.))
                            .children((0..3).map(dot)),
                    )
                    .child(div().min_w_0().truncate().child(line)),
            )
            .test_support()
            .into_any_element()
    }
}
