//! The Settings page: an in-window route that takes the place of the body under the title bar, so
//! it fits the small window. Everything here is for this computer. A change is written through
//! `Lobbies` at once and the Shell applies it.

use std::{cell::RefCell, rc::Rc};

use gpui_kit::{
    AppContext as _, Context, Entity, EventEmitter, FocusHandle, FontWeight,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Pixels, Render,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    TestSupportExt as _, Window,
    assets::IconName,
    base::{ElementExt as _, Scrollbar, ScrollbarAxis},
    div, point,
    prelude::FluentBuilder as _,
    px,
};
use lobby_client::{
    UI_SCALE_MAX, UI_SCALE_MIN, copy,
    update::{Check, UpdateStatus},
};

use crate::scale::{design_viewport, u};
use crate::{
    components::{
        BODY_LINE_HEIGHT, BODY_TEXT_SIZE, PAGE_CONTROL_H, PERCENT_W, READOUT_GAP, section_label,
    },
    host::HotkeyAction,
    kit::ActiveTheme as _,
    lobbies::Lobbies,
    lobby_view::VoiceDevices,
    session_entity::SessionEntity,
    ui,
    updates::AppUpdates,
    voice_settings::VoiceSettingsView,
    voice_shared::VoiceShared,
};

/// The rows keep to a readable column on a wide window.
const COLUMN_MAX_W: f32 = 520.;
/// Left navigation rail width when the window is wide enough for side-by-side layout.
const NAV_W: f32 = 152.;
/// Edge inset for the left navigation rail on wide windows.
const NAV_INSET: f32 = 16.;
/// Gap between the navigation rail and the centered content column's container.
const NAV_GAP: f32 = 12.;
/// Below this viewport width (including 480×400), section tabs sit in a compact top bar.
const SIDE_NAV_FROM: f32 = 700.;
const SECTION_TITLE_SIZE: f32 = 16.;
const SECTION_TITLE_LINE: f32 = 22.;
const CLOSE_TO_TRAY: &str = "Keep Lobby running in the tray when the window closes";
/// Sections stand well apart, and each heading sits close to what it names.
pub(crate) const SECTION_GAP: f32 = 56.;
pub(crate) const HEADING_GAP: f32 = 14.;
/// Groups inside a section stand apart by less, rows inside a group by less still.
pub(crate) const GROUP_GAP: f32 = 24.;
pub(crate) const LABEL_GAP: f32 = 8.;
pub(crate) const ROW_GAP: f32 = 8.;
/// A row is as tall as its tallest control, so a control that comes and goes moves nothing.
const ROW_H: f32 = PAGE_CONTROL_H;
/// What sits beside a row's label, and under it when they do not fit on one line.
const ROW_SIDE_GAP: f32 = 12.;
const ROW_WRAP_GAP: f32 = 6.;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsSection {
    Voice,
    Window,
    Keys,
    Updates,
}

impl SettingsSection {
    const ALL: [Self; 4] = [Self::Voice, Self::Window, Self::Keys, Self::Updates];

    fn index(self) -> usize {
        match self {
            Self::Voice => 0,
            Self::Window => 1,
            Self::Keys => 2,
            Self::Updates => 3,
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Voice => "settings-tab-voice",
            Self::Window => "settings-tab-window",
            Self::Keys => "settings-tab-keys",
            Self::Updates => "settings-tab-updates",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Voice => "Voice",
            Self::Window => "Window",
            Self::Keys => "Keys",
            Self::Updates => copy::UPDATES,
        }
    }

    fn icon(self) -> IconName {
        match self {
            Self::Voice => IconName::Mic,
            Self::Window => IconName::AppWindow,
            Self::Keys => IconName::FolderOpen,
            Self::Updates => IconName::RefreshCw,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsEvent {
    Close,
    OpenCustom,
}

pub struct SettingsView {
    lobbies: Entity<Lobbies>,
    /// Whether the window has a tray icon at all: without one the close button always quits, so
    /// there is nothing to choose.
    tray: bool,
    /// Which devices Voice has here, and the Session whose call the Voice meter follows.
    devices: VoiceDevices,
    session: Option<Entity<SessionEntity>>,
    /// Made on the first draw and dropped with the page: it listens to the microphone and watches
    /// the device lists.
    voice: Option<Entity<VoiceSettingsView>>,
    /// None in a build that does not update itself.
    updates: Option<Entity<AppUpdates>>,
    _updates_seen: Option<Subscription>,
    /// The page's own: the overlay scrollbar reads where the body is scrolled to.
    scroll: ScrollHandle,
    /// Section highlighted in the side navigation and jumped to on click.
    active: SettingsSection,
    /// Painted vertical positions of each section wrapper, used to scroll directly to a tab.
    section_tops: Rc<RefCell<[Pixels; 4]>>,
    /// Global Voice hotkey currently waiting for a key or mouse button press.
    recording: Option<HotkeyAction>,
    focus: FocusHandle,
}

impl EventEmitter<SettingsEvent> for SettingsView {}

impl SettingsView {
    pub fn new(
        lobbies: Entity<Lobbies>,
        tray: bool,
        devices: VoiceDevices,
        session: Option<Entity<SessionEntity>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let updates = AppUpdates::entity(cx);
        let _updates_seen = updates
            .as_ref()
            .map(|updates| cx.observe(updates, |_, _, cx| cx.notify()));
        Self {
            lobbies,
            tray,
            devices,
            session,
            voice: None,
            updates,
            _updates_seen,
            scroll: ScrollHandle::new(),
            active: SettingsSection::Voice,
            section_tops: Rc::new(RefCell::new([Pixels::ZERO; 4])),
            recording: None,
            focus: cx.focus_handle(),
        }
    }

    /// The Voice meter follows the call of the route's Session.
    pub fn set_session(&mut self, session: Option<Entity<SessionEntity>>, cx: &mut Context<Self>) {
        if self.session != session {
            self.session = session;
            self.voice = None;
        }
        cx.notify();
    }

    pub fn voice(&self) -> Option<&Entity<VoiceSettingsView>> {
        self.voice.as_ref()
    }

    /// Esc closes the page, so the keyboard needs to be here.
    pub fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    /// Called by Shell when a global hotkey finishes recording or is cancelled.
    pub fn finish_recording(&mut self, cx: &mut Context<Self>) {
        if self.recording.take().is_some() {
            cx.notify();
        }
    }

    fn toggle_recording(&mut self, action: HotkeyAction, cx: &mut Context<Self>) {
        let hotkeys = VoiceShared::of(cx).hotkeys;
        if self.recording == Some(action) {
            self.recording = None;
            hotkeys.cancel_recording();
        } else {
            self.recording = Some(action);
            hotkeys.start_recording(action);
        }
        cx.notify();
    }

    fn clear_hotkey(&mut self, action: HotkeyAction, cx: &mut Context<Self>) {
        if self.recording == Some(action) {
            self.recording = None;
            VoiceShared::of(cx).hotkeys.cancel_recording();
        }
        self.lobbies.update(cx, |l, cx| {
            l.update_settings(
                |s| match action {
                    HotkeyAction::Mute => s.global_hotkeys.mute = None,
                    HotkeyAction::Deafen => s.global_hotkeys.deafen = None,
                    HotkeyAction::Ptt => s.global_hotkeys.ptt = None,
                },
                cx,
            );
        });
        cx.notify();
    }

    fn on_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        if ev.keystroke.key == "escape" {
            cx.stop_propagation();
            if self.recording.take().is_some() {
                VoiceShared::of(cx).hotkeys.cancel_recording();
                cx.notify();
                return;
            }
            cx.emit(SettingsEvent::Close);
        }
    }

    fn jump_to(&mut self, section: SettingsSection, cx: &mut Context<Self>) {
        self.active = section;
        let tops = self.section_tops.borrow();
        let offset = (tops[section.index()] - tops[0]).max(Pixels::ZERO);
        self.scroll.set_offset(point(px(0.), -offset)); // px: zero horizontal scroll offset
        cx.notify();
    }

    /// What the updater is doing, in one line. Downloading, the title bar shows the progress too;
    /// ready, both offer the restart.
    fn updates_section(&self, cx: &Context<Self>) -> impl IntoElement {
        let version = env!("CARGO_PKG_VERSION");
        let Some(updates) = self.updates.clone() else {
            let body = row(copy::updates_local_build(version), div(), cx);
            return section(
                copy::UPDATES,
                div().id("updates").child(body).test_support(),
                cx,
            );
        };
        let check = |checking: bool| {
            ui::Button::new("update-check")
                .debug_selector(|| "update-check".into())
                .variant(ui::Variant::Other)
                .size(ui::Size::Page)
                .label(copy::UPDATE_CHECK_NOW)
                .loading(checking)
                .disabled(checking)
                .on_click(move |_, window, cx| {
                    crate::commands::dispatch(crate::commands::Id::UpdatesCheck, window, cx)
                })
                .into_any_element()
        };
        let (line, control): (String, _) = match updates.read(cx).status().clone() {
            UpdateStatus::Current(found) => (
                copy::updates_current(version, found),
                check(found == Check::Checking),
            ),
            UpdateStatus::Downloading {
                version,
                received,
                total,
            } => (
                copy::updates_downloading(&version.to_string(), received, total),
                div().into_any_element(),
            ),
            UpdateStatus::Ready { version, .. } => (
                copy::updates_ready(&version.to_string()),
                ui::Button::new("settings-update-restart")
                    .debug_selector(|| "settings-update-restart".into())
                    .variant(ui::Variant::Main)
                    .size(ui::Size::Page)
                    .label(copy::UPDATE_RESTART)
                    .on_click(move |_, window, cx| {
                        crate::commands::dispatch(crate::commands::Id::UpdatesRestart, window, cx)
                    })
                    .into_any_element(),
            ),
            UpdateStatus::Failed { version, .. } => {
                (copy::updates_failed(&version.to_string()), check(false))
            }
        };
        let changelog = ui::Button::new("update-changelog")
            .debug_selector(|| "update-changelog".into())
            .variant(ui::Variant::Other)
            .size(ui::Size::Page)
            .icon(IconName::ExternalLink)
            .label(copy::UPDATE_CHANGELOG)
            .on_click(move |_, window, cx| {
                crate::commands::dispatch(crate::commands::Id::UpdatesNotes, window, cx)
            });
        section(
            copy::UPDATES,
            div()
                .id("updates")
                .flex()
                .flex_col()
                .gap(u(ROW_GAP))
                .child(row(line, control, cx))
                .child(div().flex().child(changelog))
                .test_support(),
            cx,
        )
    }

    fn hotkey_row(
        &self,
        id: &'static str,
        label: &'static str,
        action: HotkeyAction,
        binding: Option<lobby_client::GlobalHotkey>,
        cx: &Context<Self>,
    ) -> gpui_kit::AnyElement {
        let is_recording = self.recording == Some(action);
        let text: SharedString = if is_recording {
            "Press a key…".into()
        } else if let Some(h) = binding {
            h.label().into()
        } else {
            "Not set".into()
        };
        let record_btn = ui::Button::new(id)
            .debug_selector(move || id.into())
            .variant(ui::Variant::Other)
            .size(ui::Size::Page)
            .selected(is_recording)
            .toggled(is_recording)
            .label(text)
            .tooltip(if is_recording {
                "Press any key or Mouse 4/5, or Esc to cancel"
            } else {
                "Click to record a global Voice hotkey"
            })
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_recording(action, cx)));
        let clear_btn = binding.map(|_| {
            let clear_id = SharedString::from(format!("{id}-clear"));
            ui::Button::new(clear_id)
                .size(ui::Size::Page)
                .icon(IconName::X)
                .accessibility_label(format!("Clear {label} hotkey"))
                .tooltip("Clear hotkey")
                .on_click(cx.listener(move |this, _, _, cx| this.clear_hotkey(action, cx)))
        });
        row(
            label,
            div()
                .flex()
                .items_center()
                .gap(u(6.))
                .child(record_btn)
                .children(clear_btn),
            cx,
        )
        .into_any_element()
    }

    fn custom_section(&self, cx: &Context<Self>) -> impl IntoElement {
        let hotkeys = self.lobbies.read(cx).settings().global_hotkeys.clone();
        let mut groups: Vec<gpui_kit::AnyElement> = Vec::new();
        if cfg!(windows) {
            groups.push(
                group(
                    "Global Voice hotkeys",
                    [
                        self.hotkey_row(
                            "hotkey-mute",
                            "Mute",
                            HotkeyAction::Mute,
                            hotkeys.mute,
                            cx,
                        ),
                        self.hotkey_row(
                            "hotkey-deafen",
                            "Deafen",
                            HotkeyAction::Deafen,
                            hotkeys.deafen,
                            cx,
                        ),
                        self.hotkey_row(
                            "hotkey-ptt",
                            "Push to talk",
                            HotkeyAction::Ptt,
                            hotkeys.ptt,
                            cx,
                        ),
                    ],
                    cx,
                )
                .into_any_element(),
            );
        }
        groups.push(
            group(
                "Custom shortcuts",
                [div()
                    .flex()
                    .child(
                        ui::Button::new("open-custom-folder")
                            .debug_selector(|| "open-custom-folder".into())
                            .variant(ui::Variant::Other)
                            .size(ui::Size::Page)
                            .icon(IconName::FolderOpen)
                            .label("Open folder")
                            .on_click(
                                cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::OpenCustom)),
                            ),
                    )
                    .into_any_element()],
                cx,
            )
            .into_any_element(),
        );
        section(
            "Keys",
            div().flex().flex_col().gap(u(GROUP_GAP)).children(groups),
            cx,
        )
    }

    /// Size, and Close to tray where the window has a tray to keep running in.
    fn window_section(&self, cx: &Context<Self>) -> impl IntoElement {
        let settings = self.lobbies.read(cx).settings();
        let (ui_scale, close_to_tray) = (settings.ui_scale, settings.close_to_tray);
        let lobbies = self.lobbies.clone();
        let tray_row = self.tray.then(|| {
            row(
                CLOSE_TO_TRAY,
                ui::Switch::new("close-to-tray")
                    .checked(close_to_tray)
                    .accessibility_label(CLOSE_TO_TRAY)
                    .on_change(move |on, _, cx| {
                        crate::commands::setting(
                            crate::commands::Id::CloseToTray,
                            Some(on),
                            &lobbies,
                            cx,
                        );
                    }),
                cx,
            )
        });
        section(
            "Window",
            div()
                .flex()
                .flex_col()
                .gap(u(ROW_GAP))
                .child(row("Size", size_stepper(ui_scale), cx))
                .children(tray_row),
            cx,
        )
    }
}

/// The column the header and the sections share, so their left edges line up.
fn column() -> gpui_kit::Div {
    div()
        .w_full()
        .max_w(u(COLUMN_MAX_W))
        .mx_auto()
        .px(u(ui::PAGE_INSET))
}

/// A named run of settings: its heading, then what it holds.
pub(crate) fn section(
    title: &'static str,
    body: impl IntoElement,
    cx: &gpui_kit::App,
) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(u(HEADING_GAP))
        .child(
            div()
                .text_size(u(SECTION_TITLE_SIZE))
                .line_height(u(SECTION_TITLE_LINE))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().foreground)
                .child(title),
        )
        .child(body)
}

/// A group of rows under its small heading, with a smaller gap between the rows.
pub(crate) fn group(
    label: &'static str,
    rows: impl IntoIterator<Item = gpui_kit::AnyElement>,
    cx: &gpui_kit::App,
) -> gpui_kit::Div {
    div()
        .flex()
        .flex_col()
        .gap(u(LABEL_GAP))
        .child(section_label(label, cx))
        .child(div().flex().flex_col().gap(u(ROW_GAP)).children(rows))
}

/// The UI scale as a percent between a Smaller and a Bigger button, each disabled at its end.
fn size_stepper(percent: u16) -> impl IntoElement {
    let button = |id: &'static str, label: &'static str, icon: IconName, bigger: bool| {
        let at_end = if bigger {
            percent >= UI_SCALE_MAX
        } else {
            percent <= UI_SCALE_MIN
        };
        ui::Button::new(id)
            .debug_selector(move || id.into())
            .size(ui::Size::Page)
            .icon(icon)
            .accessibility_label(label)
            .tooltip(label)
            .disabled(at_end)
            .on_click(move |_, window, cx| {
                crate::commands::dispatch(
                    if bigger {
                        crate::commands::Id::ZoomIn
                    } else {
                        crate::commands::Id::ZoomOut
                    },
                    window,
                    cx,
                );
            })
    };
    div()
        .flex()
        .items_center()
        .gap(u(READOUT_GAP))
        .child(button(
            "size-smaller",
            "Smaller (Ctrl+-)",
            IconName::Minus,
            false,
        ))
        .child(
            div()
                .id("size-percent")
                .w(u(PERCENT_W))
                .text_center()
                .text_size(u(BODY_TEXT_SIZE))
                .line_height(u(BODY_LINE_HEIGHT))
                .font_weight(FontWeight::MEDIUM)
                .child(format!("{percent}%"))
                .test_support(),
        )
        .child(button(
            "size-larger",
            "Bigger (Ctrl++)",
            IconName::Plus,
            true,
        ))
}

/// One setting: a line that says what it does, and its control on the right. A control that does
/// not fit beside the line stands under it.
pub(crate) fn row(
    label: impl Into<SharedString>,
    control: impl IntoElement,
    cx: &gpui_kit::App,
) -> gpui_kit::Div {
    div()
        .w_full()
        .min_h(u(ROW_H))
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(u(ROW_SIDE_GAP))
        .gap_y(u(ROW_WRAP_GAP))
        .child(
            div()
                .flex_auto()
                .min_w_0()
                .text_size(u(BODY_TEXT_SIZE))
                .line_height(u(BODY_LINE_HEIGHT))
                .text_color(cx.theme().foreground)
                .child(label.into()),
        )
        .child(div().flex_shrink_0().child(control))
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.voice.is_none() {
            let (lobbies, devices, session) =
                (self.lobbies.clone(), self.devices, self.session.clone());
            self.voice =
                Some(cx.new(|cx| VoiceSettingsView::new(lobbies, devices, session, window, cx)));
        }
        let viewport_w = design_viewport(window).0;
        let wide = viewport_w >= SIDE_NAV_FROM;
        let theme = cx.theme();
        let (border, fg, muted) = (theme.border, theme.foreground, theme.muted_foreground);
        let window_section = self.window_section(cx);
        let custom_section = self.custom_section(cx);
        let updates_section = self.updates_section(cx);
        let nav_button = |id: &'static str, icon: IconName, label: &'static str| {
            let inner = div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap_2()
                .child(ui::Icon::new(icon).size(u(ui::ICON_SM)).flex_shrink_0())
                .child(div().min_w_0().truncate().child(label));
            ui::Button::new(id)
                .debug_selector(move || id.into())
                .accessibility_label(label)
                .size(ui::Size::Bar)
                .when(wide, |b| b.w_full().px_2p5())
                .child(inner)
        };
        let back = nav_button("settings-back", IconName::ArrowLeft, "Back")
            .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::Close)));
        let active = self.active;
        let nav_items = SettingsSection::ALL.into_iter().map(|section| {
            let selected = active == section;
            nav_button(section.id(), section.icon(), section.label())
                .selected(selected)
                .text_color(if selected { fg } else { muted })
                .on_click(cx.listener(move |this, _, _, cx| this.jump_to(section, cx)))
        });
        let section_box = |section: SettingsSection, content: gpui_kit::AnyElement| {
            let tops = self.section_tops.clone();
            let ix = section.index();
            div()
                .id(SharedString::from(format!("settings-section-{ix}")))
                .on_prepaint(move |bounds, _, _| {
                    tops.borrow_mut()[ix] = bounds.origin.y;
                })
                .child(content)
        };
        let voice_block = self
            .voice
            .clone()
            .map(IntoElement::into_any_element)
            .unwrap_or_else(|| div().into_any_element());
        // Keep the navigation rail stuck beside the centered content column so resizing the
        // window moves both together, clamping only once the rail reaches the left edge inset.
        let content_left = ((viewport_w - COLUMN_MAX_W) / 2.).max(0.);
        let nav_left = (content_left - NAV_W - NAV_GAP).max(NAV_INSET);
        let rail_w = nav_left + NAV_W + NAV_GAP;
        let right_balance = if wide {
            (viewport_w - rail_w - COLUMN_MAX_W).clamp(0., rail_w)
        } else {
            0.
        };
        let body = div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .relative()
            .child(
                div()
                    .id("settings-body")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(
                        div().w_full().pr(u(right_balance)).child(
                            column()
                                .pt(u(if wide { 20. } else { 14. }))
                                .pb(u(SECTION_GAP))
                                .flex()
                                .flex_col()
                                .gap(u(SECTION_GAP))
                                .child(section_box(SettingsSection::Voice, voice_block))
                                .child(section_box(
                                    SettingsSection::Window,
                                    window_section.into_any_element(),
                                ))
                                .child(section_box(
                                    SettingsSection::Keys,
                                    custom_section.into_any_element(),
                                ))
                                .child(section_box(
                                    SettingsSection::Updates,
                                    updates_section.into_any_element(),
                                )),
                        ),
                    )
                    .test_support(),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .right(u(2.))
                    .child(Scrollbar::new(&self.scroll).axis(ScrollbarAxis::Vertical)),
            );
        let layout: gpui_kit::AnyElement = if wide {
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .child(
                    div()
                        .id("settings-nav")
                        .debug_selector(|| "settings-nav".into())
                        .w(u(rail_w))
                        .flex_shrink_0()
                        .h_full()
                        .pl(u(nav_left))
                        .pr(u(NAV_GAP))
                        .pt(u(16.))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().pb_3().child(back))
                        .children(nav_items)
                        .test_support(),
                )
                .child(body)
                .into_any_element()
        } else {
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .flex_col()
                .child(
                    div()
                        .id("settings-nav")
                        .debug_selector(|| "settings-nav".into())
                        .flex_shrink_0()
                        .px(u(ui::PAGE_INSET))
                        .py(u(8.))
                        .border_b_1()
                        .border_color(border.opacity(0.6))
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(div().pr_2().child(back))
                        .children(nav_items)
                        .test_support(),
                )
                .child(body)
                .into_any_element()
        };
        let focus = self.focus.clone();
        div()
            .id("settings")
            .test_support()
            .role(gpui_kit::Role::Region)
            .aria_label("Settings")
            .debug_selector(|| "settings".into())
            .track_focus(&self.focus)
            .on_mouse_down(gpui_kit::MouseButton::Left, move |_, window, cx| {
                window.focus(&focus, cx)
            })
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| this.on_key(ev, cx)))
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .text_size(u(BODY_TEXT_SIZE))
            .line_height(u(BODY_LINE_HEIGHT))
            .text_color(fg)
            .child(layout)
    }
}
