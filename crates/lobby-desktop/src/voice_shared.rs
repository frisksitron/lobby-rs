//! The audio handles a call and the Settings page share: the microphone's meter, how the
//! microphone is cleaned, and Monitor. They live here, apart from both, so the page never drives
//! the call: the Shell keeps the cleaning equal to the saved Settings ([`follow_settings`]), and
//! a call reads it from its next frame whether the page is open or not.

use gpui_kit::{App, Global};
use lobby_client::{DspControl, InputMode, MicLevel, MonitorControl, PttControl, Settings};

use crate::host::HotkeyControl;

#[derive(Clone, Default)]
pub struct VoiceShared {
    /// The one meter of the window, so the call and the page see the same microphone.
    pub level: MicLevel,
    pub dsp: DspControl,
    /// Whether the person hears themselves. Never saved, and only the Settings page turns it on:
    /// it goes off when the page closes.
    pub monitor: MonitorControl,
    /// Live Push-to-Talk mode and pressed state.
    pub ptt: PttControl,
    /// Live handle to update Windows global hotkey bindings or record a new hotkey.
    pub hotkeys: HotkeyControl,
}

impl Global for VoiceShared {}

impl VoiceShared {
    pub fn of(cx: &mut App) -> Self {
        cx.default_global::<Self>().clone()
    }
}

/// The one place the cleaning, Push-to-Talk mode, and global hotkeys follow saved Settings.
pub fn follow_settings(settings: &Settings, cx: &mut App) {
    let shared = VoiceShared::of(cx);
    shared.dsp.set(settings.into());
    shared
        .ptt
        .set_enabled(settings.input_mode == InputMode::PushToTalk);
    shared.hotkeys.set_bindings(settings.global_hotkeys.clone());
}
