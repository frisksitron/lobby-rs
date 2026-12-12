//! The title bar's update control. Downloading, the pill is its own progress bar; downloaded, it
//! becomes the primary Restart to update; failed, it offers another try. There is no close
//! button: it goes away once the app runs the update.

use gpui_kit::{
    App, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, assets::IconName,
    div, prelude::FluentBuilder as _, relative,
};
use lobby_client::{copy, update::UpdateStatus};

use super::BarButton;
use crate::components::{BAR_CONTROL_H, Callback, ICON_SM};
use crate::kit::ActiveTheme as _;
use crate::scale::u;
use crate::ui::{self, Icon};

/// Room for "100%", so the pill keeps its width as the number grows.
const PERCENT_W: f32 = 30.;
const RETRY_ICON_W: f32 = 24.;

#[derive(IntoElement)]
pub struct UpdatePill {
    status: UpdateStatus,
    wide: bool,
    icon_only: bool,
    on_restart: Callback<()>,
    on_retry: Callback<()>,
}

impl UpdatePill {
    pub fn new(
        status: UpdateStatus,
        wide: bool,
        on_restart: Callback<()>,
        on_retry: Callback<()>,
    ) -> Self {
        Self {
            status,
            wide,
            icon_only: false,
            on_restart,
            on_retry,
        }
    }

    pub(crate) fn icon_only(mut self, icon_only: bool) -> Self {
        self.icon_only = icon_only;
        self
    }
}

impl RenderOnce for UpdatePill {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        match self.status {
            UpdateStatus::Current(_) => div().into_any_element(),
            UpdateStatus::Downloading {
                version,
                received,
                total,
            } => {
                let done = if total == 0 {
                    0.
                } else {
                    (received as f32 / total as f32).clamp(0., 1.)
                };
                let tip: SharedString =
                    copy::update_downloading(&version.to_string(), received, total).into();
                div()
                    .id("update-progress")
                    .debug_selector(|| "update-progress".into())
                    .occlude()
                    .relative()
                    .overflow_hidden()
                    .h(u(BAR_CONTROL_H))
                    .role(Role::ProgressIndicator)
                    .aria_label(tip.clone())
                    .when_else(
                        self.icon_only,
                        |el| el.w(u(BAR_CONTROL_H)).justify_center(),
                        |el| el.px_2(),
                    )
                    .rounded(u(crate::scale::CONTROL_RADIUS))
                    .bg(theme.secondary)
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .tooltip(move |_, cx| ui::tooltip(tip.clone(), cx))
                    // Clip a full-pill rounded quad horizontally: GPUI's overflow_hidden clips to
                    // a rectangle, so a plain partial-width quad pokes out of the pill's corners.
                    .when(done > 0.001, |el| {
                        el.child(
                            div()
                                .absolute()
                                .left_0()
                                .top_0()
                                .h_full()
                                .w(relative(done))
                                .overflow_hidden()
                                .child(
                                    div()
                                        .absolute()
                                        .left_0()
                                        .top_0()
                                        .w(relative(1. / done))
                                        .h_full()
                                        .rounded(u(crate::scale::CONTROL_RADIUS))
                                        .bg(theme.foreground.opacity(0.08)),
                                ),
                        )
                    })
                    .child(Icon::new(IconName::ArrowDown).size(u(ICON_SM)))
                    .when(self.wide && !self.icon_only, |el| {
                        el.child(copy::UPDATING_LABEL)
                    })
                    .when(!self.icon_only, |el| {
                        el.child(
                            div()
                                .w(u(PERCENT_W))
                                .text_right()
                                .text_color(theme.foreground)
                                .child(format!("{:.0}%", (done * 100.).floor())),
                        )
                    })
                    .test_support()
                    .into_any_element()
            }
            UpdateStatus::Ready { version, .. } => {
                let on_restart = self.on_restart;
                let label = if self.wide {
                    copy::UPDATE_RESTART
                } else {
                    copy::UPDATE_RESTART_SHORT
                };
                let button = ui::Button::new("update-restart")
                    .debug_selector(|| "update-restart".into())
                    .variant(ui::Variant::Main)
                    .size(ui::Size::Bar)
                    .on_chrome()
                    .accessibility_label(copy::UPDATE_RESTART)
                    .when_else(
                        self.icon_only,
                        |b| b.icon(IconName::RotateCw),
                        |b| b.label(label),
                    )
                    .tooltip(copy::update_ready(&version.to_string()))
                    .on_click(move |_, window, cx| on_restart((), window, cx));
                BarButton::slot(button, None).into_any_element()
            }
            UpdateStatus::Failed { version, .. } => {
                let on_retry = self.on_retry;
                let button = ui::Button::new("update-retry")
                    .debug_selector(|| "update-retry".into())
                    .size(ui::Size::Bar)
                    .icon(IconName::CircleAlert)
                    .accessibility_label(copy::UPDATE_FAILED)
                    .map(|b| {
                        if self.wide && !self.icon_only {
                            b.label(copy::UPDATE_FAILED)
                        } else {
                            b.w(u(RETRY_ICON_W))
                        }
                    })
                    .tooltip(copy::update_failed(&version.to_string()))
                    .on_click(move |_, window, cx| on_retry((), window, cx));
                BarButton::slot(button, None).into_any_element()
            }
        }
    }
}
