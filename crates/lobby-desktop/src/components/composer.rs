//! The composer's formatting menu: one compact button opening the Markdown constructs, each with
//! its shortcut. Constructs around the caret show as on. The Markdown itself comes from
//! `lobby_client::compose`.

use gpui_kit::{
    Anchor, App, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce,
    Styled as _, TestSupportExt as _, Window, assets::IconName, div, prelude::FluentBuilder as _,
};
use lobby_client::compose::Format;

use super::{Callback, ICON_SM};
use crate::kit::{
    ActiveTheme as _,
    menu::{DropdownMenu as _, PopupMenuItem},
};
use crate::scale::{device, u};
use crate::ui;

pub(crate) const COMPOSER_KEY_INSET: f32 = 5.;
pub(crate) const COMPOSER_KEY_HEIGHT: f32 = ui::DOCK_HEIGHT - 2. * COMPOSER_KEY_INSET;

pub(crate) fn composer_key(button: ui::Button, width: f32) -> ui::Button {
    button
        .w(u(width))
        .h(u(COMPOSER_KEY_HEIGHT))
        .px_0()
        .flex_shrink_0()
        .rounded(u(ui::filled_radius(
            crate::scale::CONTROL_RADIUS,
            COMPOSER_KEY_INSET,
        )))
}

pub fn format_icon(format: Format) -> IconName {
    match format {
        Format::Bold => IconName::Bold,
        Format::Italic => IconName::Italic,
        Format::Strike => IconName::Strikethrough,
        Format::Code => IconName::Code,
        Format::CodeBlock => IconName::SquareCode,
        Format::BulletList => IconName::List,
        Format::NumberedList => IconName::ListOrdered,
        Format::Quote => IconName::TextQuote,
        Format::Link => IconName::Link,
    }
}

pub fn format_id(format: Format) -> &'static str {
    match format {
        Format::Bold => "format-bold",
        Format::Italic => "format-italic",
        Format::Strike => "format-strike",
        Format::Code => "format-code",
        Format::CodeBlock => "format-code-block",
        Format::BulletList => "format-bullet-list",
        Format::NumberedList => "format-numbered-list",
        Format::Quote => "format-quote",
        Format::Link => "format-link",
    }
}

#[derive(IntoElement)]
pub struct FormatBar {
    on_format: Callback<Format>,
    active: Vec<Format>,
}

impl FormatBar {
    pub fn new(on_format: Callback<Format>) -> Self {
        Self {
            on_format,
            active: Vec::new(),
        }
    }

    pub fn active(mut self, active: Vec<Format>) -> Self {
        self.active = active;
        self
    }
}

impl RenderOnce for FormatBar {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let has_active = !self.active.is_empty();
        let on = self.on_format;
        let active = self.active;
        div().child(
            composer_key(
                ui::Button::new("format-menu")
                    .accessibility_label("Formatting")
                    .size(ui::Size::Bar)
                    .child(
                        div()
                            .text_size(u(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Aa"),
                    ),
                COMPOSER_KEY_HEIGHT,
            )
            .text_color(cx.theme().muted_foreground)
            .tooltip("Formatting")
            .selected(has_active)
            .dropdown_menu_with_anchor(Anchor::BottomRight, move |menu, window, cx| {
                let (muted, primary) = (cx.theme().muted_foreground, cx.theme().primary);
                Format::ALL
                    .into_iter()
                    .fold(menu.min_w(device(220., window)), |menu, f| {
                        let on = on.clone();
                        let lit = active.contains(&f);
                        menu.item(
                            PopupMenuItem::element(move |_, _| {
                                div()
                                    .id(format_id(f))
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        ui::Icon::new(format_icon(f))
                                            .size(u(ICON_SM))
                                            .when(lit, |i| i.text_color(primary)),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .text_sm()
                                            .when(lit, |d| d.font_weight(FontWeight::SEMIBOLD))
                                            .child(f.label()),
                                    )
                                    .child(div().text_xs().text_color(muted).child(f.shortcut()))
                                    .test_support()
                            })
                            .on_click(move |_, window, cx| on(f, window, cx)),
                        )
                    })
            }),
        )
    }
}
