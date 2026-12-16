use std::time::Instant;

use gpui::{App, Hsla, SharedString};
use lobby_client::{LobbyState, Phase, VoicePhase};

use crate::ui::{ActiveTheme as _, ClickHandler};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShareControl {
    Off,
    Starting { source: SharedString },
    Live { source: SharedString },
}

pub(crate) fn share_start_enabled(share: &ShareControl, reconnecting: bool) -> bool {
    matches!(share, ShareControl::Off) && !reconnecting && lobby_client::share_blocked().is_none()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VoiceBarModel {
    Idle { can_join: bool },
    Connecting,
    InVoice(VoiceCall),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceCall {
    pub muted: bool,
    pub deafened: bool,
    pub members: usize,
    pub share: ShareControl,
    pub can_share: bool,
    pub reconnecting: bool,
    pub mute_nudges: u32,
}

pub fn voice_bar_model(state: &LobbyState) -> VoiceBarModel {
    match state.voice.phase {
        VoicePhase::Idle => VoiceBarModel::Idle {
            can_join: state.phase == Phase::Connected,
        },
        VoicePhase::Joining => VoiceBarModel::Connecting,
        VoicePhase::InVoice { reconnecting, .. } => match state.me_voice() {
            Some(v) if !v.joining => VoiceBarModel::InVoice(VoiceCall {
                muted: state.voice.muted,
                deafened: state.voice.deafened,
                members: state.in_voice().len(),
                share: match &state.share.sharing {
                    None => ShareControl::Off,
                    Some(s)
                        if state
                            .me
                            .as_ref()
                            .and_then(|me| state.share_of(me))
                            .is_some() =>
                    {
                        ShareControl::Live {
                            source: s.name.clone().into(),
                        }
                    }
                    Some(s) => ShareControl::Starting {
                        source: s.name.clone().into(),
                    },
                },
                can_share: state.capabilities.screen_share,
                reconnecting,
                mute_nudges: state.voice.mute_nudges,
            }),
            _ => VoiceBarModel::Connecting,
        },
    }
}

/// The Voice box's colour over a solid sheet.
pub fn card_surface(cx: &App) -> Hsla {
    cx.theme().sidebar.blend(crate::ui::voice_group())
}

/// What the server makes a control wait for, as of now: the Join after too many Joins, and the
/// unmute and the undeafen after too many of those.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Waits {
    /// The whole seconds left, rounded up, before Join works again.
    pub join: Option<u64>,
    pub unmute: bool,
    pub share: bool,
}

impl Waits {
    pub fn of(state: &LobbyState, now: Instant) -> Self {
        Self {
            join: state
                .voice
                .join_after
                .and_then(|at| at.checked_duration_since(now))
                .filter(|left| !left.is_zero())
                .map(|left| left.as_secs_f64().ceil() as u64),
            unmute: state.voice.unmute_after.is_some_and(|at| at > now),
            share: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Join {
    Ready,
    Offline,
    Cooling(u64),
}

impl Join {
    pub fn tooltip(self) -> Option<SharedString> {
        match self {
            Self::Ready => None,
            Self::Offline => Some("Voice needs the Lobby connected".into()),
            Self::Cooling(seconds) => {
                Some(format!("You can join again in under {seconds} s").into())
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VoiceFace {
    Join(Join),
    Connecting,
    Controls { voice: VoiceCall, waits: Waits },
}

/// What the Voice box's top row shows in the member list. Before the signed-in Member is known,
/// idle Voice shows nothing so the box does not flash before the roster arrives.
pub fn voice_face(model: &VoiceBarModel, waits: Waits, ready: bool) -> Option<VoiceFace> {
    match model {
        VoiceBarModel::Idle { can_join } => {
            if !ready {
                return None;
            }
            let join = if *can_join {
                waits.join.map_or(Join::Ready, Join::Cooling)
            } else {
                Join::Offline
            };
            Some(VoiceFace::Join(join))
        }
        VoiceBarModel::Connecting => Some(VoiceFace::Connecting),
        VoiceBarModel::InVoice(voice) => Some(VoiceFace::Controls {
            voice: voice.clone(),
            waits,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_face_maps_every_phase_for_the_member_list() {
        let waits = Waits {
            join: Some(2),
            unmute: true,
            share: true,
        };
        for (can_join, waits, join) in [
            (true, Waits::default(), Join::Ready),
            (true, waits, Join::Cooling(2)),
            (false, waits, Join::Offline),
        ] {
            let idle = VoiceBarModel::Idle { can_join };
            assert_eq!(voice_face(&idle, waits, true), Some(VoiceFace::Join(join)));
            assert_eq!(voice_face(&idle, waits, false), None);
        }
        let active = VoiceCall {
            muted: false,
            deafened: false,
            members: 1,
            share: ShareControl::Off,
            can_share: true,
            reconnecting: false,
            mute_nudges: 0,
        };
        let controls = VoiceFace::Controls {
            voice: active.clone(),
            waits,
        };
        for ready in [true, false] {
            assert_eq!(
                voice_face(&VoiceBarModel::Connecting, waits, ready),
                Some(VoiceFace::Connecting)
            );
            assert_eq!(
                voice_face(&VoiceBarModel::InVoice(active.clone()), waits, ready),
                Some(controls.clone())
            );
        }
    }
}

#[derive(Clone)]
pub struct VoiceBarActions {
    pub join: ClickHandler,
    pub leave: ClickHandler,
    pub mute: ClickHandler,
    pub deafen: ClickHandler,
    pub share: ClickHandler,
    pub stop_share: ClickHandler,
}
