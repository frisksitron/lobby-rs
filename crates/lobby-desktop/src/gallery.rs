//! Standalone `--components` dev gallery displaying every control in `crate::ui` at both
//! desktop (`960x680`) and small (`480x400`) window sizes.

use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, QuitMode, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, WindowBounds, div,
    prelude::FluentBuilder as _, size,
};

use crate::{
    appearance,
    assets::LobbyAssets,
    fonts, host,
    scale::{CONTROL_RADIUS, u},
    ui::{
        self, ActiveTheme as _, Avatar, AvatarFallback, ContextMenuExt as _, DialogFooter,
        IconName, OtpInput, OtpState, Popover, PopupMenuItem, Radio, RadioGroup, RadioSwitch, Root,
        Scrollbar, Select, SelectOption, SelectState, Skeleton, Slider, SliderState, Spinner,
        Surface, TestSupportExt as _, WindowExt as _,
        input::{InputAccessibility, InputState, TextareaState},
        markdown::MarkdownView,
        message_scroller::{MessageScroller, MessageScrollerState},
        title_bar::TitleBar,
        toast::Notification,
    },
};

/// CLI flag that launches the standalone UI component gallery instead of the full Lobby app.
pub const COMPONENTS_FLAG: &str = "--components";

const DESKTOP_W: f32 = 960.;
const DESKTOP_H: f32 = 680.;
const SMALL_W: f32 = 480.;
const SMALL_H: f32 = 400.;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ViewportPreset {
    Desktop,
    Small,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SampleQuality {
    Balanced,
    Crisp,
    Smooth,
}

/// Interactive showcase of Lobby's self-owned `crate::ui` primitives.
pub struct GalleryView {
    preset: ViewportPreset,
    scroll: ScrollHandle,
    switch_on: bool,
    radio_pick: usize,
    slider: Entity<SliderState>,
    single_input: Entity<InputState>,
    multi_input: Entity<TextareaState>,
    otp: Entity<OtpState>,
    select: Entity<SelectState<SelectOption<SampleQuality>>>,
    scroller: Entity<MessageScrollerState>,
}

impl GalleryView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let slider = cx.new(|_| {
            SliderState::new()
                .min(0.)
                .max(100.)
                .step(1.)
                .default_value(64.)
        });
        let single_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx)
                .placeholder("Display name")
                .accessibility(InputAccessibility {
                    label: Some("Display name".into()),
                    ..Default::default()
                });
            s.set_value("alice", window, cx);
            s
        });
        let multi_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 4)
                .placeholder("Write a Message...")
                .accessibility(InputAccessibility {
                    label: Some("Message".into()),
                    ..Default::default()
                })
        });
        let otp = cx.new(|cx| OtpState::new(6, window, cx));
        let select = cx.new(|cx| {
            SelectState::new(
                vec![
                    SelectOption::new(SampleQuality::Balanced, "Balanced (1080p · 30 fps)"),
                    SelectOption::new(SampleQuality::Crisp, "Crisp (1440p · 30 fps)"),
                    SelectOption::new(SampleQuality::Smooth, "Smooth (1080p · 60 fps)"),
                ],
                Some(0),
                window,
                cx,
            )
        });
        let scroller = cx.new(|cx| MessageScrollerState::new(3, cx));
        Self {
            preset: ViewportPreset::Desktop,
            scroll: ScrollHandle::new(),
            switch_on: true,
            radio_pick: 0,
            slider,
            single_input,
            multi_input,
            otp,
            select,
            scroller,
        }
    }

    fn set_preset(&mut self, preset: ViewportPreset, window: &mut Window, cx: &mut Context<Self>) {
        self.preset = preset;
        let (w, h) = match preset {
            ViewportPreset::Desktop => (DESKTOP_W, DESKTOP_H),
            ViewportPreset::Small => (SMALL_W, SMALL_H),
        };
        window.resize(size(
            u(w).to_pixels(window.rem_size()),
            u(h).to_pixels(window.rem_size()),
        ));
        cx.notify();
    }

    fn open_sample_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let _ = ui::dialog::open(window, cx, |dialog, _, _| {
            dialog
                .title("Sample Dialog")
                .footer(
                    DialogFooter::new().child(
                        ui::Button::new("gallery-dialog-done")
                            .variant(ui::Variant::Main)
                            .size(ui::Size::Page)
                            .label("Done")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
                )
                .child(
                    div()
                        .id("gallery-dialog-body")
                        .text_sm()
                        .child("Raised elevation and Leaving exit ghost active.")
                        .test_support(),
                )
        });
    }

    fn open_sample_alert(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let _ = ui::dialog::open_alert(window, cx, |alert, _, _| {
            alert
                .title("Sample Alert")
                .description("Confirms destructive actions with initial focus on Cancel.")
                .footer(
                    DialogFooter::new()
                        .child(
                            ui::Button::new("gallery-alert-cancel")
                                .size(ui::Size::Page)
                                .label("Cancel")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            ui::Button::new("gallery-alert-confirm")
                                .variant(ui::Variant::Destructive)
                                .size(ui::Size::Page)
                                .label("Confirm")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        ),
                )
        });
    }

    fn section_card(title: &str, body: impl IntoElement, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        Surface::Sheet
            .div(gpui::Corners::all(CONTROL_RADIUS), cx)
            .w_full()
            .p(u(12.))
            .flex()
            .flex_col()
            .gap(u(10.))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.muted_foreground)
                    .child(SharedString::from(title.to_owned())),
            )
            .child(body)
    }
}

impl Render for GalleryView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let viewport = window.viewport_size();
        let size_label: SharedString = format!(
            "{:.0}x{:.0}",
            f32::from(viewport.width),
            f32::from(viewport.height)
        )
        .into();
        let slider_val = self.slider.read(cx).value().end() as i32;

        let weak_preset = cx.weak_entity();
        let preset_switch = RadioSwitch::new("gallery-size", self.preset)
            .accessibility_label("Window size")
            .option("gallery-size-desktop", "Desktop", ViewportPreset::Desktop)
            .option("gallery-size-small", "480x400", ViewportPreset::Small)
            .on_change(move |preset, window, cx| {
                let _ = weak_preset.update(cx, |this, cx| this.set_preset(preset, window, cx));
            });

        let title_bar = TitleBar::new().child(
            div()
                .w_full()
                .px(u(10.))
                .flex()
                .items_center()
                .justify_between()
                .gap(u(8.))
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Lobby UI Gallery"),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(u(8.))
                        .child(
                            div()
                                .id("gallery-room")
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(size_label)
                                .test_support(),
                        )
                        .child(preset_switch),
                ),
        );

        let buttons = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(u(8.))
            .child(
                ui::Button::new("gallery-btn-main")
                    .variant(ui::Variant::Main)
                    .size(ui::Size::Page)
                    .icon(IconName::Check)
                    .label("Main")
                    .tooltip("Primary action")
                    .on_click(|_, _, _| {}),
            )
            .child(
                ui::Button::new("gallery-btn-other")
                    .variant(ui::Variant::Other)
                    .size(ui::Size::Page)
                    .label("Other")
                    .on_click(|_, _, _| {}),
            )
            .child(
                ui::Button::new("gallery-btn-destructive")
                    .variant(ui::Variant::Destructive)
                    .size(ui::Size::Page)
                    .label("Destructive")
                    .on_click(|_, _, _| {}),
            )
            .child(
                ui::Button::new("gallery-btn-quiet")
                    .variant(ui::Variant::Quiet)
                    .size(ui::Size::Bar)
                    .icon(IconName::Settings)
                    .accessibility_label("Quiet icon button")
                    .on_click(|_, _, _| {}),
            )
            .child(
                ui::Button::new("gallery-btn-disabled")
                    .variant(ui::Variant::Other)
                    .size(ui::Size::Page)
                    .label("Disabled")
                    .disabled(true),
            );

        let switches = div()
            .flex()
            .flex_col()
            .gap(u(10.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(u(12.))
                    .child({
                        let weak_switch = cx.weak_entity();
                        ui::Switch::new("gallery-switch")
                            .checked(self.switch_on)
                            .accessibility_label("Noise suppression")
                            .on_change(move |checked, _, cx| {
                                let _ = weak_switch.update(cx, |this, cx| {
                                    this.switch_on = checked;
                                    cx.notify();
                                });
                            })
                    })
                    .child(
                        RadioGroup::new("gallery-radio-group")
                            .accessibility_label("Sample choices")
                            .flex()
                            .items_center()
                            .gap(u(10.))
                            .children((0..2).map(|ix| {
                                let label = if ix == 0 { "First" } else { "Second" };
                                let checked = self.radio_pick == ix;
                                let weak_radio = cx.weak_entity();
                                let ring_color = if checked { theme.primary } else { theme.input };
                                Radio::new(("gallery-radio", ix))
                                    .checked(checked)
                                    .accessibility_label(label)
                                    .set_position(ix + 1, 2)
                                    .flex()
                                    .items_center()
                                    .gap(u(6.))
                                    .cursor_pointer()
                                    .on_change(move |_, _, _, cx| {
                                        let _ = weak_radio.update(cx, |this, cx| {
                                            this.radio_pick = ix;
                                            cx.notify();
                                        });
                                    })
                                    .child(
                                        div()
                                            .size(u(16.))
                                            .rounded_full()
                                            .border_1()
                                            .border_color(ring_color)
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .when(checked, |d| {
                                                d.child(
                                                    div()
                                                        .size(u(8.))
                                                        .rounded_full()
                                                        .bg(theme.primary),
                                                )
                                            }),
                                    )
                                    .child(div().text_sm().child(label))
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(u(10.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Slider::new(&self.slider).accessibility_label("Volume")),
                    )
                    .child(
                        div()
                            .w(u(36.))
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("{slider_val}%")),
                    ),
            );

        let fields = div()
            .flex()
            .flex_col()
            .gap(u(8.))
            .child(ui::Field::new(&self.single_input).id("gallery-single-input"))
            .child(ui::Field::multi_line(&self.multi_input).id("gallery-multi-input"))
            .child(OtpInput::new(&self.otp).id("gallery-otp"))
            .child(
                Select::new(&self.select)
                    .id("gallery-select")
                    .accessibility_label("Quality"),
            );

        let overlays = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(u(8.))
            .child(
                ui::Button::new("gallery-open-dialog")
                    .variant(ui::Variant::Other)
                    .size(ui::Size::Page)
                    .label("Dialog")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_sample_dialog(window, cx);
                    })),
            )
            .child(
                ui::Button::new("gallery-open-alert")
                    .variant(ui::Variant::Other)
                    .size(ui::Size::Page)
                    .label("Alert")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_sample_alert(window, cx);
                    })),
            )
            .child(
                ui::Button::new("gallery-open-toast")
                    .variant(ui::Variant::Other)
                    .size(ui::Size::Page)
                    .label("Toast")
                    .on_click(|_, window, cx| {
                        window.push_notification(
                            Notification::new().message("Saved changes to Lobby."),
                            cx,
                        );
                    }),
            )
            .child(
                Popover::new("gallery-popover")
                    .trigger(
                        ui::Button::new("gallery-popover-trigger")
                            .variant(ui::Variant::Other)
                            .size(ui::Size::Page)
                            .label("Popover"),
                    )
                    .content(|_, _, cx| {
                        ui::popover_surface(div().p(u(10.)).text_sm(), CONTROL_RADIUS, cx)
                            .child("Escapes 480x400 via beyond_window().")
                    }),
            )
            .child(
                div()
                    .id("gallery-context-target")
                    .px(u(10.))
                    .py(u(6.))
                    .rounded(u(CONTROL_RADIUS))
                    .border_1()
                    .border_color(theme.border)
                    .text_xs()
                    .child("Right-click menu")
                    .test_support()
                    .context_menu(|menu, _, _| {
                        menu.item(PopupMenuItem::new("Copy").on_click(|_, _, _| {}))
                            .separator()
                            .item(PopupMenuItem::new("Delete").destructive(true))
                    }),
            );

        let sample_rows: Rc<[&'static str]> = Rc::new([
            "alice: Welcome to Lobby",
            "bob: Markdown and scroller look crisp",
            "carol: Tested at 480x400",
        ]);
        let scroller_el = MessageScroller::new(
            "gallery-scroller",
            self.scroller.clone(),
            move |ix, _, cx| {
                let fg = cx.theme().foreground;
                div()
                    .w_full()
                    .py(u(3.))
                    .text_xs()
                    .text_color(fg)
                    .child(sample_rows[ix])
                    .into_any_element()
            },
        )
        .h(u(76.));

        let rich = div()
            .flex()
            .flex_col()
            .gap(u(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(u(8.))
                    .child(
                        Avatar::new()
                            .size(u(28.))
                            .bg(theme.accent)
                            .fallback(AvatarFallback::new().child("AL")),
                    )
                    .child(div().text_sm().child("Avatar, Spinner, Skeleton & Markdown"))
                    .child(Spinner::new().size(u(16.)))
                    .child(Skeleton::new().w(u(80.)).h(u(14.)).rounded(u(CONTROL_RADIUS))),
            )
            .child(MarkdownView::new(
                "gallery-md",
                "**Bold**, `inline code`, and [link](https://lobby.late.fm)\n\n```rust\nlet ready = true;\n```",
            ))
            .child(scroller_el);

        let body = div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(
                div()
                    .id("gallery-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .p(u(12.))
                    .flex()
                    .flex_col()
                    .gap(u(12.))
                    .child(Self::section_card("Buttons", buttons, cx))
                    .child(Self::section_card("Toggles, Radio & Slider", switches, cx))
                    .child(Self::section_card("Inputs, OTP & Select", fields, cx))
                    .child(Self::section_card("Overlays & Menus", overlays, cx))
                    .child(Self::section_card("Avatar, Markdown & Scroller", rich, cx)),
            )
            .child(Scrollbar::vertical(&self.scroll));

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(title_bar)
            .child(body)
    }
}

/// Launches the standalone `--components` gallery window.
pub fn run() {
    host::application()
        .with_assets(LobbyAssets)
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(|cx: &mut App| {
            ui::init(cx);
            fonts::install(cx);
            appearance::apply(&lobby_client::Settings::default(), cx);
            let base_rem = crate::scale::BASE_REM.into();
            let bounds = WindowBounds::centered(
                None,
                size(
                    u(DESKTOP_W).to_pixels(base_rem),
                    u(DESKTOP_H).to_pixels(base_rem),
                ),
                cx,
            );
            let mut opts = TitleBar::window_options();
            opts.window_bounds = Some(bounds);
            let opening = cx.open_window(opts, |window, cx| {
                let view = cx.new(|cx| GalleryView::new(window, cx));
                cx.new(|cx| Root::new(view, window, cx))
            });
            cx.spawn(async move |cx| {
                if opening.await.is_err() {
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
            cx.activate(true);
        });
}

#[cfg(test)]
mod tests {
    use gpui::{Role, TestAppContext};

    use super::*;
    use crate::ui::test_probe::{Probe, TestWindowExt as _};

    #[gpui::test]
    fn gallery_renders_accesskit_roles_at_desktop_and_small_sizes(cx: &mut TestAppContext) {
        cx.update(|cx| {
            ui::init(cx);
            fonts::install(cx);
        });

        let base_rem = crate::scale::BASE_REM.into();
        let (_root, mut visual, _) = Probe::render(cx, |window, cx| {
            let gallery = cx.new(|cx| GalleryView::new(window, cx));
            Root::new(gallery, window, cx)
        });
        visual.update(|window, _| {
            window.resize(size(
                u(DESKTOP_W).to_pixels(base_rem),
                u(DESKTOP_H).to_pixels(base_rem),
            ));
        });
        let probe = Probe::capture(&mut visual);

        assert!(probe.snapshot("title-bar").is_some());
        assert_eq!(
            probe.snapshot("gallery-btn-main").and_then(|s| s.role()),
            Some(Role::Button)
        );
        assert_eq!(
            probe.snapshot("gallery-switch").and_then(|s| s.role()),
            Some(Role::Switch)
        );
        assert_eq!(
            probe.snapshot("gallery-radio-group").and_then(|s| s.role()),
            Some(Role::RadioGroup)
        );
        assert_eq!(
            probe.snapshot("gallery-select").and_then(|s| s.role()),
            Some(Role::ComboBox)
        );
        assert_eq!(
            probe.snapshot("gallery-otp").and_then(|s| s.role()),
            Some(Role::TextInput)
        );

        // Open the sample dialog and confirm Role::Dialog renders cleanly.
        visual.update(|window, cx| window.click("gallery-open-dialog", cx));
        let probe = Probe::capture(&mut visual);
        assert!(probe.snapshot("gallery-dialog-body").is_some());
        assert_eq!(
            probe.snapshot("dialog").and_then(|s| s.role()),
            Some(Role::Dialog)
        );
        visual.update(|window, cx| window.press("escape", cx));
        let probe = Probe::capture(&mut visual);
        assert!(probe.snapshot("gallery-dialog-body").is_none());

        // Resize to Lobby's 480x400 small-window size and verify every core control stays drawn.
        visual.update(|window, _| {
            window.resize(size(
                u(SMALL_W).to_pixels(base_rem),
                u(SMALL_H).to_pixels(base_rem),
            ));
        });
        let small_probe = Probe::capture(&mut visual);
        assert!(small_probe.snapshot("title-bar").is_some());
        assert!(small_probe.snapshot("gallery-btn-main").is_some());
        assert!(small_probe.snapshot("gallery-select").is_some());
    }
}
