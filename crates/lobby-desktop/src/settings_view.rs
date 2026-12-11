//! The Settings page: an in-window route that takes the place of the body under the title bar, so
//! it fits the small window. Everything here is for this computer. A change is written through
//! `Lobbies` at once and the Shell applies it.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use gpui_kit::{
    AppContext as _, Bounds, Context, Entity, EventEmitter, FocusHandle, FontWeight,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Pixels, Render,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    TestSupportExt as _, Window,
    assets::IconName,
    base::{ElementExt as _, Scrollbar, ScrollbarAxis},
    canvas, div, point,
    prelude::FluentBuilder as _,
    px,
};
use lobby_client::{
    Paths, UI_SCALE_MAX, UI_SCALE_MIN, copy,
    update::{Check, UpdateStatus},
};
use lobby_protocol::NotificationLevel;

use crate::scale::{design_viewport, device_in, u};
use crate::{
    components::{
        BODY_LINE_HEIGHT, BODY_TEXT_SIZE, MediaImages, PAGE_CONTROL_H, PERCENT_W, READOUT_GAP,
        section_label,
    },
    host::HotkeyAction,
    kit::ActiveTheme as _,
    lobbies::Lobbies,
    lobby_view::VoiceDevices,
    profile_settings::ProfileSettingsView,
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
pub(crate) const HEADING_GAP: f32 = 18.;
/// Groups inside a section stand apart by less, rows inside a group by less still.
pub(crate) const GROUP_GAP: f32 = 28.;
pub(crate) const LABEL_GAP: f32 = 10.;
pub(crate) const ROW_GAP: f32 = 12.;
/// A row is as tall as its tallest control, so a control that comes and goes moves nothing.
const ROW_H: f32 = PAGE_CONTROL_H;
/// What sits beside a row's label, and under it when they do not fit on one line.
const ROW_SIDE_GAP: f32 = 12.;
const ROW_WRAP_GAP: f32 = 6.;
/// How close to the top of the scroll area a section heading comes before the rail highlights it.
const SCROLL_SPY_THRESHOLD: f32 = 80.;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsSection {
    Profile,
    Voice,
    Window,
    Keys,
    Updates,
}

impl SettingsSection {
    const ALL: [Self; 5] = [
        Self::Profile,
        Self::Voice,
        Self::Window,
        Self::Keys,
        Self::Updates,
    ];

    fn index(self) -> usize {
        match self {
            Self::Profile => 0,
            Self::Voice => 1,
            Self::Window => 2,
            Self::Keys => 3,
            Self::Updates => 4,
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Profile => "settings-tab-profile",
            Self::Voice => "settings-tab-voice",
            Self::Window => "settings-tab-window",
            Self::Keys => "settings-tab-keys",
            Self::Updates => "settings-tab-updates",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Profile => "Profile",
            Self::Voice => "Voice",
            Self::Window => "Window",
            Self::Keys => "Keys",
            Self::Updates => copy::UPDATES,
        }
    }

    fn icon(self) -> IconName {
        match self {
            Self::Profile => IconName::User,
            Self::Voice => IconName::Mic,
            Self::Window => IconName::AppWindow,
            Self::Keys => IconName::KeyRound,
            Self::Updates => IconName::RefreshCw,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsEvent {
    Close,
}

pub struct SettingsView {
    lobbies: Entity<Lobbies>,
    /// Whether the window has a tray icon at all: without one the close button always quits, so
    /// there is nothing to choose.
    tray: bool,
    /// Which devices Voice has here, and the Session whose call the Voice meter follows.
    devices: VoiceDevices,
    paths: Paths,
    session: Option<Entity<SessionEntity>>,
    images: Option<Entity<MediaImages>>,
    /// Made on the first draw when signed into a Lobby: owns the name field and banner adjuster.
    profile: Option<Entity<ProfileSettingsView>>,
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
    section_tops: Rc<RefCell<[Pixels; 5]>>,
    /// Last scroll Y seen by scroll-spy, and whether the current scroll came from a tab click.
    last_scroll_y: Rc<Cell<f32>>,
    just_jumped: Rc<Cell<bool>>,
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
        paths: Paths,
        session: Option<Entity<SessionEntity>>,
        images: Option<Entity<MediaImages>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let updates = AppUpdates::entity(cx);
        let _updates_seen = updates
            .as_ref()
            .map(|updates| cx.observe(updates, |_, _, cx| cx.notify()));
        let active = if session.is_some() {
            SettingsSection::Profile
        } else {
            SettingsSection::Voice
        };
        Self {
            lobbies,
            tray,
            devices,
            paths,
            session,
            images,
            profile: None,
            voice: None,
            updates,
            _updates_seen,
            scroll: ScrollHandle::new(),
            active,
            section_tops: Rc::new(RefCell::new([Pixels::ZERO; 5])),
            last_scroll_y: Rc::new(Cell::new(0.)),
            just_jumped: Rc::new(Cell::new(false)),
            recording: None,
            focus: cx.focus_handle(),
        }
    }

    /// The Profile section and Voice meter follow the route's Session.
    pub fn set_session(
        &mut self,
        session: Option<Entity<SessionEntity>>,
        images: Option<Entity<MediaImages>>,
        cx: &mut Context<Self>,
    ) {
        if self.session != session || self.images != images {
            self.session = session;
            self.images = images;
            self.profile = None;
            self.voice = None;
            if self.session.is_none() && self.active == SettingsSection::Profile {
                self.active = SettingsSection::Voice;
            }
        }
        cx.notify();
    }

    pub fn voice(&self) -> Option<&Entity<VoiceSettingsView>> {
        self.voice.as_ref()
    }

    fn ensure_profile(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<ProfileSettingsView>> {
        if let Some(profile) = &self.profile {
            return Some(profile.clone());
        }
        let session = self.session.clone()?;
        let store = self.lobbies.read(cx).store().clone();
        let paths = self.paths.clone();
        let images = self.images.clone();
        let profile =
            cx.new(|cx| ProfileSettingsView::new(session, store, paths, images, window, cx));
        self.profile = Some(profile.clone());
        Some(profile)
    }

    pub(crate) fn command_profile(
        &mut self,
        id: crate::commands::Id,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), crate::shell::Refused> {
        let profile = self
            .ensure_profile(window, cx)
            .ok_or(crate::shell::Refused::Lobby)?;
        self.jump_to(SettingsSection::Profile, cx);
        profile.update(cx, |p, cx| match id {
            crate::commands::Id::Rename => p.focus_name(window, cx),
            crate::commands::Id::PictureChange => p.choose_picture(window, cx),
            crate::commands::Id::PictureRemove => p.remove_picture(cx),
            _ => {}
        });
        Ok(())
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
        self.just_jumped.set(true);
        let first = if self.session.is_some() {
            SettingsSection::Profile
        } else {
            SettingsSection::Voice
        };
        let tops = self.section_tops.borrow();
        let offset = (tops[section.index()] - tops[first.index()]).max(Pixels::ZERO);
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

    fn keys_section(&self, cx: &Context<Self>) -> Option<gpui_kit::AnyElement> {
        if !cfg!(windows) {
            return None;
        }
        let hotkeys = self.lobbies.read(cx).settings().global_hotkeys.clone();
        let rows = [
            self.hotkey_row("hotkey-mute", "Mute", HotkeyAction::Mute, hotkeys.mute, cx),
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
        ];
        Some(section("Keys", group("Global Voice hotkeys", rows, cx), cx).into_any_element())
    }

    /// Size, Close to tray where the window has a tray to keep running in, and per-Lobby
    /// notification level on this computer.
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
        let notifications_row = self
            .session
            .as_ref()
            .and_then(|s| s.read(cx).origin().cloned())
            .map(|origin| {
                let current = self.lobbies.read(cx).notification_level(&origin);
                let live_name = self
                    .session
                    .as_ref()
                    .and_then(|s| s.read(cx).state())
                    .and_then(|s| s.lobby.as_ref())
                    .map(|l| l.name.clone());
                let lobby_name = self
                    .lobbies
                    .read(cx)
                    .display_name(&origin, live_name.as_deref());
                let choices = [
                    (
                        "notif-mentions",
                        copy::NOTIFICATIONS_MENTIONS,
                        NotificationLevel::Mentions,
                    ),
                    ("notif-all", copy::NOTIFICATIONS_ALL, NotificationLevel::All),
                    (
                        "notif-muted",
                        copy::NOTIFICATIONS_MUTED,
                        NotificationLevel::Muted,
                    ),
                ];
                let buttons = div().flex().flex_wrap().items_center().gap(u(6.)).children(
                    choices.into_iter().map(|(id, label, level)| {
                        let lobbies = self.lobbies.clone();
                        let origin = origin.clone();
                        let selected = current == level;
                        ui::Button::new(id)
                            .debug_selector(move || id.into())
                            .variant(ui::Variant::Other)
                            .size(ui::Size::Page)
                            .selected(selected)
                            .toggled(selected)
                            .label(label)
                            .on_click(move |_, _, cx| {
                                lobbies.update(cx, |l, cx| {
                                    l.set_notification_level(&origin, level, cx);
                                });
                            })
                    }),
                );
                row(
                    format!("{} ({lobby_name})", copy::NOTIFICATIONS),
                    buttons,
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
                .children(tray_row)
                .children(notifications_row),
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
        let profile_block = self
            .ensure_profile(window, cx)
            .map(IntoElement::into_any_element);
        if self.voice.is_none() {
            let (lobbies, devices, session) =
                (self.lobbies.clone(), self.devices, self.session.clone());
            self.voice =
                Some(cx.new(|cx| VoiceSettingsView::new(lobbies, devices, session, window, cx)));
        }
        let has_profile = profile_block.is_some();
        let (viewport_w, viewport_h) = design_viewport(window);
        let wide = viewport_w >= SIDE_NAV_FROM;
        let bottom_pad = (viewport_h - 160.).max(SECTION_GAP);
        let theme = cx.theme();
        let (border, fg, muted) = (theme.border, theme.foreground, theme.muted_foreground);
        let window_section = self.window_section(cx);
        let keys_section = self.keys_section(cx);
        let has_keys = keys_section.is_some();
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
        let visible_sections: Vec<SettingsSection> = SettingsSection::ALL
            .into_iter()
            .filter(|section| match section {
                SettingsSection::Profile => has_profile,
                SettingsSection::Keys => has_keys,
                _ => true,
            })
            .collect();
        let nav_items: Vec<_> = visible_sections
            .iter()
            .copied()
            .map(|section| {
                let selected = active == section;
                nav_button(section.id(), section.icon(), section.label())
                    .selected(selected)
                    .text_color(if selected { fg } else { muted })
                    .on_click(cx.listener(move |this, _, _, cx| this.jump_to(section, cx)))
            })
            .collect();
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
                                .pb(u(bottom_pad))
                                .flex()
                                .flex_col()
                                .gap(u(SECTION_GAP))
                                .when_some(profile_block, |d, block| {
                                    d.child(section_box(SettingsSection::Profile, block))
                                })
                                .child(section_box(SettingsSection::Voice, voice_block))
                                .child(section_box(
                                    SettingsSection::Window,
                                    window_section.into_any_element(),
                                ))
                                .when_some(keys_section, |d, content| {
                                    d.child(section_box(SettingsSection::Keys, content))
                                })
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
            )
            .child({
                let scroll = self.scroll.clone();
                let tops = self.section_tops.clone();
                let last_scroll_y = self.last_scroll_y.clone();
                let just_jumped = self.just_jumped.clone();
                let weak = cx.weak_entity();
                let notify_scheduled = Rc::new(Cell::new(false));
                canvas(
                    |_, _, _| (),
                    move |bounds: Bounds<Pixels>, (), _, cx| {
                        let cur_y = f32::from(scroll.offset().y);
                        if just_jumped.replace(false) {
                            last_scroll_y.set(cur_y);
                            return;
                        }
                        if (cur_y - last_scroll_y.get()).abs() <= 0.5 {
                            return;
                        }
                        last_scroll_y.set(cur_y);
                        let cutoff = f32::from(bounds.origin.y)
                            + f32::from(device_in(SCROLL_SPY_THRESHOLD, cx));
                        let tops = tops.borrow();
                        let mut next = *visible_sections.first().unwrap_or(&active);
                        for &section in &visible_sections {
                            if f32::from(tops[section.index()]) <= cutoff {
                                next = section;
                            }
                        }
                        if next != active && !notify_scheduled.get() {
                            notify_scheduled.set(true);
                            let weak = weak.clone();
                            cx.defer(move |cx| {
                                let _ = weak.update(cx, |this, cx| {
                                    if this.active != next {
                                        this.active = next;
                                        cx.notify();
                                    }
                                });
                            });
                        }
                    },
                )
                .absolute()
                .inset_0()
            });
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
