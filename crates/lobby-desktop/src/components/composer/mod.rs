//! The composer's formatting menu: one compact button opening the Markdown constructs, each with
//! its shortcut. Constructs around the caret show as on. The Markdown itself comes from
//! `lobby_client::compose`.

pub mod draft_strip;
pub mod mention_chip;
pub mod mention_menu;

pub use draft_strip::{DRAFT_STRIP_H, draft_strip};
pub use mention_chip::MentionChip;
pub use mention_menu::mention_menu;

use gpui_kit::{
    Anchor, AnyElement, App, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    RenderOnce, SharedString, Styled as _, TestSupportExt as _, Window, assets::IconName, div,
    prelude::FluentBuilder as _,
};
use lobby_client::compose::Format;

use super::{Callback, ICON_SM, RevealMenu};
use crate::kit::{ActiveTheme as _, menu::PopupMenuItem};
use crate::scale::{device, u};
use crate::ui;

pub(crate) const COMPOSER_KEY_INSET: f32 = 5.;
pub(crate) const COMPOSER_KEY_HEIGHT: f32 = ui::DOCK_HEIGHT - 2. * COMPOSER_KEY_INSET;
/// Distance from a composer key's top edge so popovers clear the composer box with an 8 px gap.
pub(crate) const COMPOSER_POPOVER_OFFSET: f32 = COMPOSER_KEY_INSET + ui::BORDER + 8.;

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

/// The quiet strip across the top of the composer while replying to or editing a Message.
#[derive(IntoElement)]
pub struct ComposerBanner {
    id: &'static str,
    cancel_id: &'static str,
    cancel_label: &'static str,
    cancel_tooltip: &'static str,
    title: SharedString,
    detail: AnyElement,
    top_pad: f32,
    on_cancel: Callback<()>,
}

impl ComposerBanner {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: &'static str,
        title: impl Into<SharedString>,
        detail: impl IntoElement,
        cancel_id: &'static str,
        cancel_label: &'static str,
        cancel_tooltip: &'static str,
        top_pad: f32,
        on_cancel: Callback<()>,
    ) -> Self {
        Self {
            id,
            cancel_id,
            cancel_label,
            cancel_tooltip,
            title: title.into(),
            detail: detail.into_any_element(),
            top_pad,
            on_cancel,
        }
    }
}

impl RenderOnce for ComposerBanner {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let radius = ui::nested_radius(crate::scale::CONTROL_RADIUS, COMPOSER_KEY_INSET);
        let id = self.id;
        let cancel_id = self.cancel_id;
        let on_cancel = self.on_cancel;
        div().pt(u(self.top_pad)).w_full().child(
            div()
                .id(id)
                .debug_selector(move || id.into())
                .pl(u(8.))
                .pr(u(4.))
                .py(u(3.))
                .rounded(u(radius))
                .bg(fg.opacity(0.05))
                .flex()
                .items_center()
                .justify_between()
                .gap(u(8.))
                .min_w_0()
                .w_full()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(u(6.))
                        .min_w_0()
                        .flex_1()
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(fg)
                                .child(self.title),
                        )
                        .child(self.detail),
                )
                .child(
                    ui::Button::new(cancel_id)
                        .debug_selector(move || cancel_id.into())
                        .size(ui::Size::Bar)
                        .icon(IconName::X)
                        .accessibility_label(self.cancel_label)
                        .tooltip(self.cancel_tooltip)
                        .on_click(move |_, window, cx| on_cancel((), window, cx)),
                )
                .test_support(),
        )
    }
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
        let trigger = composer_key(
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
        .selected(has_active);
        div().child(
            RevealMenu::new(
                "format-dropdown",
                Anchor::BottomRight,
                trigger,
                move |menu, window, cx| {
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
                                        .child(
                                            div().text_xs().text_color(muted).child(f.shortcut()),
                                        )
                                        .test_support()
                                })
                                .accessibility_label(f.label())
                                .on_click(move |_, window, cx| on(f, window, cx)),
                            )
                        })
                },
            )
            .offset(COMPOSER_POPOVER_OFFSET),
        )
    }
}
