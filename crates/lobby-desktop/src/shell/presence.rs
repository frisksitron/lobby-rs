//! How the app is present to the OS and to the Lobby: waking from sleep, the window's place and
//! the tray, what the OS asks of it from outside, and idle presence.

use std::time::Duration;

use gpui_kit::{Context, Window};
use lobby_client::{DeviceSetup, InputMode, Intent, Sound, SoundPlayer, VoicePhase};
use tokio::sync::mpsc::UnboundedReceiver;
use tracing::info;

use super::{IdleSource, QuitState, Route, Shell};
use crate::host::{self, HostEvent, HotkeyAction, HotkeyEvent, single_instance};
use crate::voice_shared::VoiceShared;
use crate::window_bounds;

/// No keyboard or mouse input this long means idle presence.
pub const IDLE_AFTER: Duration = Duration::from_secs(10 * 60);
pub const IDLE_CHECK_EVERY: Duration = Duration::from_secs(30);

impl Shell {
    pub fn on_system_wake(&mut self, cx: &mut Context<Self>) {
        info!("the OS resumed");
        if let Some(session) = self.session().cloned() {
            session.update(cx, |s, cx| s.dispatch(Intent::ProbeNow, cx));
        }
        self.check_idle(cx);
    }

    pub(super) fn remember_window(&mut self, window: &Window, cx: &mut Context<Self>) {
        let display = window.display(cx).and_then(|d| d.uuid().ok());
        let saved = window_bounds::to_saved(window.window_bounds(), display.map(|u| u.to_string()));
        self.lobbies
            .update(cx, |lobbies, cx| lobbies.set_window(saved, cx));
    }

    /// There is an icon that brings the window back, so the close button may hide it (when
    /// Settings say so); `tray` is that icon (`None` in tests, which have no notification area),
    /// removed when the Quit flow is done.
    pub fn keep_in_tray(&mut self, tray: Option<host::Tray>) {
        self.has_tray = true;
        self.tray = tray;
    }

    pub fn keep_hotkeys(&mut self, hotkeys: Option<host::GlobalHotkeyListener>) {
        self.hotkeys = hotkeys;
    }

    #[cfg(target_os = "linux")]
    pub fn keep_idle_watch(&mut self, watch: Option<host::IdleWatch>) {
        self.idle_watch = watch;
    }

    /// Where the UI sounds go. A test hands in `SoundPlayer::channel()`'s, the app's own opens the
    /// system default output.
    pub fn set_sound_player(&mut self, player: SoundPlayer) {
        self.sounds = Some(player);
    }

    pub fn hold_instance(&mut self, guard: single_instance::Guard) {
        self.instance = Some(guard);
    }

    /// Takes what the OS asks of the app from outside its window: the tray's menu and click, a
    /// second launch and a `lobby://` link, which opens in the Shell's window at that time.
    pub fn listen(&mut self, mut events: UnboundedReceiver<HostEvent>, cx: &mut Context<Self>) {
        self.host_events = Some(cx.spawn(async move |this, cx| {
            while let Some(event) = events.recv().await {
                let Ok(window) = this.read_with(cx, |shell, _| shell.window()) else {
                    break;
                };
                let handled = window.update(cx, |_, window, cx| {
                    this.update(cx, |shell, cx| shell.on_host_event(event, window, cx))
                });
                if !matches!(handled, Ok(Ok(()))) {
                    break;
                }
            }
        }));
    }

    fn on_host_event(&mut self, event: HostEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            HostEvent::Show => self.show_window(cx),
            HostEvent::Quit => self.command(
                crate::commands::Call::new(crate::commands::Id::Quit, crate::commands::Args::None),
                window,
                cx,
            ),
            HostEvent::QuitForSetup => {
                crate::updates::AppUpdates::keep_update_staged(cx);
                self.quit(cx);
            }
            HostEvent::Relaunched => {
                info!("shown by a second launch");
                self.show_window(cx);
            }
            #[cfg(not(target_os = "linux"))]
            HostEvent::OpenLink(link) => self.open_link(&link, window, cx),
            // The window may be replaced on the way: the link opens in the one that results.
            #[cfg(target_os = "linux")]
            HostEvent::OpenLink(link) => {
                let _ = window;
                self.open_link_after_show(link, cx);
            }
            HostEvent::Hotkey(HotkeyEvent::ToggleMute) => {
                if let Route::Lobby(lobby) = &self.route {
                    lobby.view.update(cx, |v, cx| v.toggle_mute(cx));
                }
            }
            HostEvent::Hotkey(HotkeyEvent::ToggleDeafen) => {
                if let Route::Lobby(lobby) = &self.route {
                    lobby.view.update(cx, |v, cx| v.toggle_deafen(cx));
                }
            }
            HostEvent::Hotkey(HotkeyEvent::Ptt(pressed)) => {
                VoiceShared::of(cx).ptt.set_pressed(pressed);
                let settings = self.lobbies.read(cx).settings().clone();
                if settings.input_mode == InputMode::PushToTalk
                    && settings.sounds
                    && let Some(player) = &self.sounds
                    && let Route::Lobby(lobby) = &self.route
                    && lobby.session.read(cx).state().is_some_and(|s| {
                        s.voice.phase != VoicePhase::Idle && !s.voice.muted && !s.voice.deafened
                    })
                {
                    let output = DeviceSetup::new(settings.output_device, self.devices.source());
                    player.play(if pressed { Sound::PttOn } else { Sound::PttOff }, &output);
                }
            }
            HostEvent::HotkeyRecorded { action, hotkey } => {
                self.lobbies.update(cx, |l, cx| {
                    l.update_settings(
                        |s| match action {
                            HotkeyAction::Mute => s.global_hotkeys.mute = Some(hotkey),
                            HotkeyAction::Deafen => s.global_hotkeys.deafen = Some(hotkey),
                            HotkeyAction::Ptt => s.global_hotkeys.ptt = Some(hotkey),
                        },
                        cx,
                    );
                });
                if let Some(page) = &self.settings {
                    page.update(cx, |p, cx| p.finish_recording(cx));
                }
            }
            HostEvent::HotkeyRecordingCancelled => {
                if let Some(page) = &self.settings {
                    page.update(cx, |p, cx| p.finish_recording(cx));
                }
            }
        }
    }

    /// The window's close button. With the tray icon there and "Close to tray" on, it never quits:
    /// Quit is Ctrl+Q and the icon's menu. Without an icon the app would be unreachable, so it
    /// quits; with the setting off, the person chose that.
    pub fn on_close_requested(&mut self, cx: &mut Context<Self>) {
        if self.quit != QuitState::Running {
            return;
        }
        if self.tray_hides() && self.lobbies.read(cx).settings().close_to_tray {
            self.hide_to_tray(cx);
        } else {
            self.quit(cx);
        }
    }

    /// Whether the tray icon can bring back what the close button hides: it is there and, on
    /// Linux, the desktop can minimize the window.
    pub(super) fn tray_hides(&self) -> bool {
        #[cfg(target_os = "linux")]
        return self.has_tray && self.desktop_hides();
        #[cfg(not(target_os = "linux"))]
        self.has_tray
    }

    pub fn hide_to_tray(&mut self, cx: &mut Context<Self>) {
        if self.quit != QuitState::Running || self.hidden_to_tray {
            return;
        }
        info!("window hidden to the tray");
        self.hidden_to_tray = true;
        (self.window_host)(self.native, host::WindowCommand::Hide, cx);
        #[cfg(target_os = "linux")]
        self.hide_window(cx);
        if !self.lobbies.read(cx).tray_notice_shown() {
            let window = self.window;
            let shell = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = window.update(cx, |_, window, cx| {
                    let _ = shell.update(cx, |shell, cx| {
                        if shell.quit != QuitState::Running
                            || !shell.hidden_to_tray
                            || shell.lobbies.read(cx).tray_notice_shown()
                        {
                            return;
                        }
                        shell
                            .lobbies
                            .update(cx, |l, cx| l.mark_tray_notice_shown(cx));
                        crate::os_toasts::hidden_to_tray(window, cx);
                    });
                });
            });
        }
        cx.notify();
    }

    /// Brings the window back and to the front, from the tray or a second launch. Also for a window
    /// that is merely behind others.
    pub fn show_window(&mut self, cx: &mut Context<Self>) {
        if self.quit != QuitState::Running {
            return;
        }
        info!("window shown");
        self.hidden_to_tray = false;
        let command = if self.show_takes_focus {
            host::WindowCommand::Show
        } else {
            host::WindowCommand::ShowQuietly
        };
        (self.window_host)(self.native, command, cx);
        #[cfg(target_os = "linux")]
        self.bring_window_back(cx);
        cx.notify();
    }

    pub fn has_tray(&self) -> bool {
        self.has_tray
    }

    /// Hidden to the notification-area icon. Desktop notifications read this: a Message a person
    /// cannot see is worth a notification even while the app is active.
    pub fn hidden_to_tray(&self) -> bool {
        self.hidden_to_tray
    }

    pub fn on_input(&mut self, cx: &mut Context<Self>) {
        if self.session().is_some_and(|s| s.read(cx).idle()) {
            self.apply_idle(Duration::ZERO, cx);
        } else {
            crate::components::emote_images::set_os_idle(false, cx);
        }
    }

    pub fn check_idle(&mut self, cx: &mut Context<Self>) {
        if let Some(idle) = (self.idle_source)() {
            self.apply_idle(idle, cx);
        }
    }

    pub fn apply_idle(&mut self, idle_for: Duration, cx: &mut Context<Self>) {
        let idle = idle_for >= IDLE_AFTER;
        crate::components::emote_images::set_os_idle(idle, cx);
        if let Some(session) = self.session().cloned() {
            session.update(cx, |s, cx| s.dispatch(Intent::SetIdle(idle), cx));
        }
    }

    pub fn set_idle_source(&mut self, source: IdleSource) {
        self.idle_source = source;
    }
}
