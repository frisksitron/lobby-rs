//! Voice from the Lobby view: which devices a call uses, join, leave, mute and deafen, and the
//! Voice stats dialog.

use std::sync::Arc;

use gpui_kit::{AppContext as _, Context, ParentElement as _, Styled as _, Window};
use lobby_client::{
    DeviceSource, DspControl, FakeDevices, Intent, IssueKind, MediaConfig, MicLevel,
    MonitorControl, PttControl, Settings, SystemDevices,
};

use super::LobbyView;
use crate::components::{VoiceStatsDialog, stats_dialog_width};
use crate::kit::{WindowExt as _, dialog};
use crate::scale::{design_viewport, device};
use crate::settings::VoiceShared;

/// Which devices Voice uses: the ones Settings chose on this computer, or `LOBBY_FAKE_MEDIA=1`'s
/// tone, no speakers and a fixed list of pretend devices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceDevices {
    System,
    Fake,
}

impl VoiceDevices {
    /// Read at every Join, so a device chosen in Settings (or plugged in since) is the one used,
    /// and by Settings' Monitor with no call on. Both kinds clean the microphone as `dsp` says.
    pub(crate) fn config(
        self,
        settings: &Settings,
        level: MicLevel,
        dsp: DspControl,
        monitor: MonitorControl,
        ptt: PttControl,
    ) -> MediaConfig {
        match self {
            Self::System => MediaConfig {
                monitor,
                ptt,
                ..MediaConfig::devices(
                    settings.input_device.clone(),
                    settings.output_device.clone(),
                    self.source(),
                    level,
                    dsp,
                )
            },
            Self::Fake => MediaConfig {
                dsp,
                monitor,
                ptt,
                ..MediaConfig::fake()
            },
        }
    }

    /// Where the Settings page and a call ask which devices exist.
    pub fn source(self) -> Arc<dyn DeviceSource> {
        match self {
            Self::System => Arc::new(SystemDevices),
            Self::Fake => Arc::new(FakeDevices::new(FakeDevices::sample())),
        }
    }

    /// `LOBBY_FAKE_MEDIA=1` adds the synthetic test pattern to the source picker.
    pub(super) fn test_patterns(self) -> bool {
        self == Self::Fake
    }
}

impl LobbyView {
    pub fn join_voice(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_rejoins(window, cx);
        let VoiceShared {
            level,
            dsp,
            monitor,
            ptt,
            ..
        } = VoiceShared::of(cx);
        #[cfg_attr(not(feature = "automation"), allow(unused_mut))]
        let mut media =
            self.devices
                .config(self.lobbies.read(cx).settings(), level, dsp, monitor, ptt);
        #[cfg(feature = "automation")]
        crate::automation::stage_faults(&mut media, cx);
        let volumes = self
            .session
            .read(cx)
            .origin()
            .map(|origin| self.lobbies.read(cx).settings().volumes_of(origin))
            .unwrap_or_default();
        // A refusal is the Session's Issue: it reaches the Center through `on_effects`.
        let share_volume = self.lobbies.read(cx).settings().share_volume;
        let join = Intent::JoinVoice {
            media: Box::new(media),
            volumes,
        };
        self.session.update(cx, |s, cx| {
            s.dispatch(Intent::ShareVolume(share_volume), cx);
            s.dispatch(join, cx);
        });
        cx.notify();
    }

    pub fn leave_voice(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.session
            .update(cx, |s, cx| s.dispatch(Intent::LeaveVoice, cx));
        self.dismiss(IssueKind::VoiceRefused, window, cx);
        cx.notify();
    }

    pub fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        self.session
            .update(cx, |s, cx| s.dispatch(Intent::ToggleMute, cx));
        cx.notify();
    }

    pub fn toggle_deafen(&mut self, cx: &mut Context<Self>) {
        self.session
            .update(cx, |s, cx| s.dispatch(Intent::ToggleDeafen, cx));
        cx.notify();
    }

    pub fn open_voice_stats(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.voice_stats.is_some() {
            return;
        }
        let lobby = cx.weak_entity();
        let body = cx.new(|cx| VoiceStatsDialog::new(self.session.clone(), cx));
        let view = body.clone();
        let dialog_id = dialog::open(window, cx, move |dialog, window, _| {
            let lobby = lobby.clone();
            dialog
                .close_button(false)
                .p_0()
                .w(device(
                    stats_dialog_width(design_viewport(window).0),
                    window,
                ))
                .child(body.clone())
                .on_close(move |_, window, cx| {
                    let _ = lobby.update(cx, |v, cx| {
                        v.voice_stats = None;
                        if !window.last_input_was_keyboard() {
                            v.focus_composer(window, cx);
                        }
                        cx.notify();
                    });
                })
        });
        self.voice_stats = Some((view, dialog_id));
        cx.notify();
    }

    pub(super) fn close_voice_stats(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((_, id)) = self.voice_stats.take() {
            window.close_dialog_by_id(id, cx);
            cx.notify();
        }
    }
}
