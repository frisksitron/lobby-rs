//! Window dispatch: the same entry for a key or a control, with typed arguments checked at
//! the edge. Session intents keep their own refusals; missing view state is said here.

use gpui_kit::{Context, InputPreference, KeystrokeEvent, Window};
use lobby_client::LobbyOrigin;

use super::{QuitState, Shell, Zoom};
use crate::commands::{Args, Call, Id};
use crate::components::LobbyAction;
use crate::kit::WindowExt as _;

#[derive(Debug, thiserror::Error)]
pub(crate) enum Refused {
    #[error("Open a Lobby first.")]
    Lobby,
    #[error("Finish the open dialog first.")]
    Dialog,
    #[error("That Lobby is not in this device's Lobbies.")]
    SavedLobby,
    #[error("{0}")]
    State(&'static str),
    #[error("No Member named \"{0}\" is in this Lobby.")]
    Member(String),
}

impl Shell {
    pub(super) fn command_key(
        &mut self,
        event: &KeystrokeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.input_preference == InputPreference::CharacterInput {
            return;
        }
        let call = self
            .loaded_keys
            .iter()
            .find(|binding| binding.matches(&event.keystroke))
            .filter(|binding| {
                !binding.needs_composer()
                    || (self.settings.is_none()
                        && !window.has_active_dialog(cx)
                        && self
                            .lobby_view()
                            .is_some_and(|v| v.read(cx).composer_focused(window, cx)))
            })
            .map(|binding| binding.call())
            .cloned();
        if let Some(call) = call {
            self.pending_key_call = Some(call);
            cx.stop_propagation();
        }
    }

    fn command_key_down(
        &mut self,
        event: &gpui_kit::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(call) = self.pending_key_call.take() {
            if !event.is_held || call.id.command().repeats {
                self.on_input(cx);
                if let Err(problem) = self.run_command(call, window, cx) {
                    tracing::debug!(%problem, "key command unavailable");
                }
            }
            cx.stop_propagation();
        }
    }

    pub(crate) fn command(&mut self, call: Call, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(problem) = self.run_command(call, window, cx) {
            tracing::debug!(%problem, "control command unavailable");
        }
    }

    fn command_lobby(&self, args: &Args, cx: &gpui_kit::App) -> Result<LobbyOrigin, Refused> {
        let lobbies = self.lobbies.read(cx).list();
        match args {
            Args::Place(place) => lobbies.get(place.saturating_sub(1)),
            Args::Address(address) => lobbies.iter().find(|l| l.origin.as_str() == address),
            _ => None,
        }
        .map(|l| l.origin.clone())
        .ok_or(Refused::SavedLobby)
    }

    pub(crate) fn run_command(
        &mut self,
        call: Call,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), Refused> {
        use Id::*;
        tracing::debug!(command = ?call.id, "window command");
        if self.quit != QuitState::Running && !matches!(call.id, Minimize | Maximize) {
            return Err(Refused::State("Lobby is quitting."));
        }
        if window.has_active_dialog(cx)
            && !matches!(
                call.id,
                Quit | Close | Minimize | Maximize | ZoomIn | ZoomOut | ZoomReset
            )
        {
            return Err(Refused::Dialog);
        }
        match call.id {
            Quit => self.quit(cx),
            Close => self.on_close_requested(cx),
            Minimize => window.minimize_window(),
            Maximize => window.zoom_window(),
            SettingsOpen => self.open_settings(window, cx),
            SettingsClose => self.close_settings(window, cx),
            SettingsToggle => self.toggle_settings(window, cx),
            Sounds | Echo | CloseToTray => {
                crate::commands::setting(call.id, None, &self.lobbies, cx)
            }
            Monitor => {
                let voice = self
                    .settings
                    .as_ref()
                    .and_then(|p| p.read(cx).voice())
                    .cloned()
                    .ok_or(Refused::State("Open Settings to hear yourself."))?;
                voice.update(cx, |v, cx| v.command_monitor(None, cx));
            }
            ZoomIn => self.zoom(Zoom::Bigger, cx),
            ZoomOut => self.zoom(Zoom::Smaller, cx),
            ZoomReset => self.zoom(Zoom::Reset, cx),
            LobbySwitch | LobbyLeave | IconChange | IconRemove => {
                let origin = self.command_lobby(&call.args, cx)?;
                match call.id {
                    LobbySwitch => self.switch_to(origin, window, cx),
                    LobbyLeave => self.lobby_action(origin, LobbyAction::Leave, window, cx),
                    IconChange => self.lobby_action(origin, LobbyAction::ChangeIcon, window, cx),
                    _ => self.lobby_action(origin, LobbyAction::RemoveIcon, window, cx),
                }
            }
            LobbyNext | LobbyPrevious => {
                let list = self.lobbies.read(cx).list();
                if list.is_empty() {
                    return Err(Refused::SavedLobby);
                }
                let current = list
                    .iter()
                    .position(|l| Some(&l.origin) == self.current_origin());
                let ix = match (current, call.id) {
                    (Some(ix), LobbyPrevious) => (ix + list.len() - 1) % list.len(),
                    (Some(ix), _) => (ix + 1) % list.len(),
                    (None, _) => 0,
                };
                self.switch_to(list[ix].origin.clone(), window, cx);
            }
            LobbyAdd => self.add_lobby(window, cx),
            LobbyChange => self.change_lobby(window, cx),
            SignOut => {
                if self.session().is_none() {
                    return Err(Refused::Lobby);
                }
                self.sign_out(cx);
            }
            Rename | PictureChange | PictureRemove => {
                if self.session().is_none() {
                    return Err(Refused::Lobby);
                }
                self.open_settings(window, cx);
                let page = self.settings.clone().ok_or(Refused::Lobby)?;
                page.update(cx, |p, cx| p.command_profile(call.id, window, cx))?;
            }
            StateReveal => {
                let file = self
                    .lobbies
                    .read(cx)
                    .kept_file()
                    .cloned()
                    .ok_or(Refused::State("No saved state file was moved aside."))?;
                crate::files::reveal_path(&file, cx);
            }
            UpdatesCheck | UpdatesRestart | UpdatesNotes => {
                crate::updates::AppUpdates::command(call.id, cx)?;
            }
            AuthBack | AuthResend | AuthCheck => {
                let super::Route::SignIn(sign_in) = &self.route else {
                    return Err(Refused::State("Open Sign In first."));
                };
                sign_in
                    .auth
                    .update(cx, |auth, cx| auth.command_intent(call.id, cx));
            }
            _ => {
                let view = self.lobby_view().cloned().ok_or(Refused::Lobby)?;
                if self.settings.is_some()
                    && !matches!(
                        call.id,
                        VoiceMute | VoiceDeafen | MembersLeft | MembersRight
                    )
                {
                    return Err(Refused::State("Return from Settings first."));
                }
                view.update(cx, |v, cx| v.run_command(call, window, cx))?;
            }
        }
        Ok(())
    }

    pub(super) fn defer_command(this: gpui_kit::WeakEntity<Self>, id: Id, cx: &mut gpui_kit::App) {
        cx.defer(move |cx| {
            let Ok(handle) = this.read_with(cx, |shell, _| shell.window()) else {
                return;
            };
            let _ = handle.update(cx, |_, window, cx| {
                let _ = this.update(cx, |shell, cx| {
                    shell.command(Call::new(id, Args::None), window, cx)
                });
            });
        });
    }
}

pub(super) struct CommandKeys {
    focus: gpui_kit::FocusHandle,
}

impl CommandKeys {
    pub(super) fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
        }
    }
}

impl gpui_kit::Render for CommandKeys {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui_kit::IntoElement {
        gpui_kit::Empty
    }
}

impl gpui_kit::base::RootPlugin for CommandKeys {
    fn prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Keep a window-local fallback when no control owns keyboard focus.
        if window.focused(cx).is_none() {
            self.focus.focus(window, cx);
        }
    }

    fn style(
        &self,
        surface: &mut gpui_kit::Stateful<gpui_kit::Div>,
        _: &mut Window,
        _: &mut gpui_kit::App,
    ) {
        use gpui_kit::{InteractiveElement as _, StatefulInteractiveElement as _};
        // Track fallback focus on Root itself (inside key_context("Root")), so Tab and Shift-Tab
        // still work whenever an inner control unmounts or no inner control holds focus.
        let taken = std::mem::replace(surface, gpui_kit::div().id("root"));
        *surface = taken
            .role(gpui_kit::Role::Region)
            .aria_label("Lobby")
            .track_focus(&self.focus);
    }

    fn decorate(
        &self,
        surface: gpui_kit::AnyElement,
        root: &gpui_kit::base::Root,
        _: &mut Window,
        _: &mut gpui_kit::App,
    ) -> impl gpui_kit::IntoElement {
        use gpui_kit::{InteractiveElement as _, ParentElement as _, Styled as _};
        let shell = root
            .view()
            .clone()
            .downcast::<Shell>()
            .ok()
            .map(|s| s.downgrade());
        // Raw key-downs arrive after interception and carry is_held, unlike KeystrokeEvent.
        gpui_kit::div()
            .id("lobby-window")
            .size_full()
            .capture_key_down(move |event, window, cx| {
                if let Some(shell) = &shell {
                    let _ = shell.update(cx, |shell, cx| shell.command_key_down(event, window, cx));
                }
            })
            .child(surface)
    }
}
