//! What a person chose in Settings, kept in `state.json` with the Lobbies. Plain data: the desktop
//! reads it and writes it back through its `Lobbies` entity.

use std::collections::BTreeMap;

use lobby_protocol::{Quality, UserId};
use serde::{Deserialize, Deserializer, Serialize};

use crate::{DeviceChoice, LobbyOrigin, Volume};

/// Every field has a default, so a file from before a field existed loads with it set, and
/// `Persisted` leaves the whole object out of the file while nothing was changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Whether the window's close button keeps Lobby running in the tray instead of quitting.
    pub close_to_tray: bool,
    /// How big the whole UI draws, in whole percent: [`UI_SCALE_MIN`] to [`UI_SCALE_MAX`] in
    /// steps of [`UI_SCALE_STEP`]. [`Settings::normalize`] brings any other value to one of them.
    #[serde(deserialize_with = "lenient_percent")]
    pub ui_scale: u16,
    /// The short sounds for joining and leaving Voice, mute and the like.
    pub sounds: bool,
    pub input_device: DeviceChoice,
    pub output_device: DeviceChoice,
    /// How loud each other Member plays for this person, by Lobby (its origin) and Member. Only
    /// the Members moved off 100 % are kept.
    pub member_volumes: BTreeMap<String, BTreeMap<UserId, Volume>>,
    /// What takes steady noise out of the microphone before it is sent.
    pub noise_suppression: NoiseSuppression,
    /// Takes the speakers' sound out of the microphone. Off: headphones do it better.
    pub echo_cancellation: bool,
    /// Evens out loud and quiet speech, after the two above.
    pub compressor: Compressor,
    #[serde(deserialize_with = "lenient_quality")]
    pub share_quality: Quality,
    /// Whether starting a Screen Share also captures system/app audio.
    pub share_audio: bool,
    /// Playback volume of a watched Screen Share's audio (0..=200 %, default 100 %).
    #[serde(deserialize_with = "lenient_volume")]
    pub share_volume: Volume,
    /// Whether Voice transmits continuously (Voice Activity) or only while holding Push-to-Talk.
    pub input_mode: InputMode,
    /// OS-wide Voice hotkeys that work while Lobby is unfocused or minimized (Windows).
    #[serde(default)]
    pub global_hotkeys: GlobalHotkeys,
}

pub const UI_SCALE_DEFAULT: u16 = 100;
pub const UI_SCALE_MIN: u16 = 80;
/// Past this the small window cannot hold the layout.
pub const UI_SCALE_MAX: u16 = 150;
const UI_SCALE_STEP: u16 = 10;

/// `percent` clamped to the range and snapped to the nearest step (halves go up).
fn snap_ui_scale(percent: u16) -> u16 {
    let steps = (percent.clamp(UI_SCALE_MIN, UI_SCALE_MAX) - UI_SCALE_MIN + UI_SCALE_STEP / 2)
        / UI_SCALE_STEP;
    UI_SCALE_MIN + steps * UI_SCALE_STEP
}

/// One step bigger or smaller, stopping at the ends.
pub fn step_ui_scale(percent: u16, bigger: bool) -> u16 {
    let now = snap_ui_scale(percent);
    if bigger {
        snap_ui_scale(now + UI_SCALE_STEP)
    } else {
        snap_ui_scale(now.saturating_sub(UI_SCALE_STEP))
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            close_to_tray: true,
            ui_scale: UI_SCALE_DEFAULT,
            sounds: true,
            input_device: DeviceChoice::default(),
            output_device: DeviceChoice::default(),
            member_volumes: BTreeMap::new(),
            noise_suppression: NoiseSuppression::default(),
            echo_cancellation: false,
            compressor: Compressor::default(),
            share_quality: Quality::UpTo1440,
            share_audio: true,
            share_volume: Volume::DEFAULT,
            input_mode: InputMode::default(),
            global_hotkeys: GlobalHotkeys::default(),
        }
    }
}

impl Settings {
    pub fn member_volume(&self, lobby: &LobbyOrigin, user: &UserId) -> Volume {
        self.member_volumes
            .get(lobby.as_str())
            .and_then(|members| members.get(user))
            .copied()
            .unwrap_or_default()
    }

    /// Every Member of `lobby` who is not at 100 %.
    pub fn volumes_of(&self, lobby: &LobbyOrigin) -> BTreeMap<UserId, Volume> {
        self.member_volumes
            .get(lobby.as_str())
            .cloned()
            .unwrap_or_default()
    }

    pub fn set_member_volume(&mut self, lobby: &LobbyOrigin, user: &UserId, volume: Volume) {
        if volume != Volume::DEFAULT {
            self.member_volumes
                .entry(lobby.as_str().to_owned())
                .or_default()
                .insert(user.clone(), volume);
            return;
        }
        if let Some(members) = self.member_volumes.get_mut(lobby.as_str()) {
            members.remove(user);
            if members.is_empty() {
                self.member_volumes.remove(lobby.as_str());
            }
        }
    }

    /// Brings what a hand-edited or newer file holds to what this version shows.
    pub fn normalize(&mut self) {
        self.ui_scale = snap_ui_scale(self.ui_scale);
    }

    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// Whether Voice transmits on speech detection or only while holding a Push-to-Talk trigger.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InputMode {
    #[default]
    VoiceActivity,
    PushToTalk,
}

impl InputMode {
    pub const ALL: [InputMode; 2] = [InputMode::VoiceActivity, InputMode::PushToTalk];

    pub fn label(self) -> &'static str {
        match self {
            InputMode::VoiceActivity => "Voice activity",
            InputMode::PushToTalk => "Push to talk",
        }
    }

    fn from_stored(text: &str) -> Self {
        match text {
            "push_to_talk" => InputMode::PushToTalk,
            _ => InputMode::VoiceActivity,
        }
    }
}

impl<'de> Deserialize<'de> for InputMode {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(stored_text(d)?.map_or_else(Self::default, |t| Self::from_stored(&t)))
    }
}

/// Which physical key or mouse button triggers a global hotkey.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HotkeyTrigger {
    /// Windows virtual-key code (`VK_*`).
    Key(u16),
    Mouse4,
    Mouse5,
    MouseMiddle,
}

impl Default for HotkeyTrigger {
    fn default() -> Self {
        Self::Key(0)
    }
}

/// An OS-wide key or mouse button binding (optionally with Ctrl/Alt/Shift modifiers).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct GlobalHotkey {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub trigger: HotkeyTrigger,
}

impl GlobalHotkey {
    pub fn label(self) -> String {
        let mut parts: Vec<&str> = Vec::with_capacity(4);
        if self.ctrl {
            parts.push("Ctrl");
        }
        if self.alt {
            parts.push("Alt");
        }
        if self.shift {
            parts.push("Shift");
        }
        let owned;
        let main = match self.trigger {
            HotkeyTrigger::Mouse4 => "Mouse 4",
            HotkeyTrigger::Mouse5 => "Mouse 5",
            HotkeyTrigger::MouseMiddle => "Middle Click",
            HotkeyTrigger::Key(vk) => {
                owned = vk_label(vk);
                &owned
            }
        };
        parts.push(main);
        parts.join("+")
    }
}

fn vk_label(vk: u16) -> String {
    match vk {
        0x08 => "Backspace".into(),
        0x09 => "Tab".into(),
        0x0D => "Enter".into(),
        0x13 => "Pause".into(),
        0x14 => "Caps Lock".into(),
        0x20 => "Space".into(),
        0x21 => "Page Up".into(),
        0x22 => "Page Down".into(),
        0x23 => "End".into(),
        0x24 => "Home".into(),
        0x25 => "Left".into(),
        0x26 => "Up".into(),
        0x27 => "Right".into(),
        0x28 => "Down".into(),
        0x2C => "Print Screen".into(),
        0x2D => "Insert".into(),
        0x2E => "Delete".into(),
        0x30..=0x39 => char::from(vk as u8).to_string(),
        0x41..=0x5A => char::from(vk as u8).to_string(),
        0x60..=0x69 => format!("Numpad {}", vk - 0x60),
        0x6A => "Numpad *".into(),
        0x6B => "Numpad +".into(),
        0x6D => "Numpad -".into(),
        0x6E => "Numpad .".into(),
        0x6F => "Numpad /".into(),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        0x90 => "Num Lock".into(),
        0x91 => "Scroll Lock".into(),
        0xBA => ";".into(),
        0xBB => "=".into(),
        0xBC => ",".into(),
        0xBD => "-".into(),
        0xBE => ".".into(),
        0xBF => "/".into(),
        0xC0 => "`".into(),
        0xDB => "[".into(),
        0xDC => "\\".into(),
        0xDD => "]".into(),
        0xDE => "'".into(),
        other => format!("Key 0x{other:02X}"),
    }
}

/// OS-wide Voice hotkeys configured in Settings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GlobalHotkeys {
    #[serde(default, deserialize_with = "lenient_hotkey")]
    pub mute: Option<GlobalHotkey>,
    #[serde(default, deserialize_with = "lenient_hotkey")]
    pub deafen: Option<GlobalHotkey>,
    #[serde(default, deserialize_with = "lenient_hotkey")]
    pub ptt: Option<GlobalHotkey>,
}

fn lenient_hotkey<'de, D: Deserializer<'de>>(d: D) -> Result<Option<GlobalHotkey>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Stored {
        None,
        Known(GlobalHotkey),
        Other(serde::de::IgnoredAny),
    }
    Ok(match Stored::deserialize(d)? {
        Stored::Known(h) if !matches!(h.trigger, HotkeyTrigger::Key(0)) => Some(h),
        _ => None,
    })
}

/// The noise module: whether it is in the microphone's path, and the suppressor it runs, kept
/// while the module is out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct NoiseSuppression {
    pub on: bool,
    pub engine: NoiseEngine,
}

impl Default for NoiseSuppression {
    fn default() -> Self {
        Self {
            on: true,
            engine: NoiseEngine::default(),
        }
    }
}

/// What takes steady noise (fans, hiss, keys) out of the microphone.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum NoiseEngine {
    /// The classic WebRTC suppressor: lighter on the CPU.
    Webrtc,
    /// A small neural network trained on speech: good on most microphones.
    #[default]
    Rnnoise,
    /// Ceva's DPDFNet, a larger network: takes out more, 40 ms later than RNNoise and at about
    /// forty times its CPU.
    Dpdfnet,
}

impl NoiseEngine {
    /// From the lightest to the strongest, as Settings lists them.
    pub const ALL: [NoiseEngine; 3] = [
        NoiseEngine::Webrtc,
        NoiseEngine::Rnnoise,
        NoiseEngine::Dpdfnet,
    ];

    /// Named for what a person hears, not for the library.
    pub fn label(self) -> &'static str {
        match self {
            NoiseEngine::Webrtc => "Gentle",
            NoiseEngine::Rnnoise => "Standard",
            NoiseEngine::Dpdfnet => "Strong",
        }
    }

    fn from_stored(text: &str) -> Self {
        match text {
            "webrtc" => NoiseEngine::Webrtc,
            "dpdfnet" => NoiseEngine::Dpdfnet,
            _ => NoiseEngine::default(),
        }
    }
}

/// What a later or earlier version stored is not worth refusing the file for: any text, or any
/// other value, loads as one of ours.
impl<'de> Deserialize<'de> for NoiseEngine {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(stored_text(d)?.map_or_else(Self::default, |t| Self::from_stored(&t)))
    }
}

impl<'de> Deserialize<'de> for NoiseSuppression {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(default)]
        struct Module {
            on: bool,
            engine: NoiseEngine,
        }
        impl Default for Module {
            fn default() -> Self {
                let NoiseSuppression { on, engine } = NoiseSuppression::default();
                Module { on, engine }
            }
        }
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Stored {
            /// Before the rack the setting was one choice, "off" among the engines.
            Text(String),
            Module(Module),
            Other(serde::de::IgnoredAny),
        }
        Ok(match Stored::deserialize(d)? {
            Stored::Text(text) => NoiseSuppression {
                on: text != "off",
                engine: NoiseEngine::from_stored(&text),
            },
            Stored::Module(Module { on, engine }) => NoiseSuppression { on, engine },
            Stored::Other(_) => NoiseSuppression::default(),
        })
    }
}

/// The compressor module. The limiter under it stays on whichever way this is set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Compressor {
    pub on: bool,
    pub amount: CompressorAmount,
}

impl Default for Compressor {
    fn default() -> Self {
        Self {
            on: true,
            amount: CompressorAmount::DEFAULT,
        }
    }
}

impl<'de> Deserialize<'de> for Compressor {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(default)]
        struct Module {
            on: bool,
            amount: CompressorAmount,
        }
        impl Default for Module {
            fn default() -> Self {
                let Compressor { on, amount } = Compressor::default();
                Module { on, amount }
            }
        }
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Stored {
            Module(Module),
            Other(serde::de::IgnoredAny),
        }
        Ok(match Stored::deserialize(d)? {
            Stored::Module(Module { on, amount }) => Compressor { on, amount },
            Stored::Other(_) => Compressor::default(),
        })
    }
}

/// How hard the compressor works, from 0 (gentle) to [`CompressorAmount::MAX`] (heavy). The DSP
/// turns it into a threshold and a ratio.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct CompressorAmount(u8);

impl CompressorAmount {
    pub const MAX: u8 = 100;
    /// Where the compressor stood before it had a knob.
    pub const DEFAULT: CompressorAmount = CompressorAmount(50);
    /// The "Strong" choice in Settings.
    pub const STRONG: CompressorAmount = CompressorAmount(80);

    /// `amount`, held to [`CompressorAmount::MAX`].
    pub fn new(amount: u8) -> Self {
        Self(amount.min(Self::MAX))
    }

    pub const fn get(self) -> u8 {
        self.0
    }
}

impl Default for CompressorAmount {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl<'de> Deserialize<'de> for CompressorAmount {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Stored {
            Number(f64),
            Other(serde::de::IgnoredAny),
        }
        Ok(match Stored::deserialize(d)? {
            Stored::Number(n) if n.is_finite() => {
                Self::new(n.round().clamp(0., f64::from(Self::MAX)) as u8)
            }
            _ => Self::DEFAULT,
        })
    }
}

fn lenient_percent<'de, D: Deserializer<'de>>(d: D) -> Result<u16, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Stored {
        Number(f64),
        Other(serde::de::IgnoredAny),
    }
    Ok(match Stored::deserialize(d)? {
        Stored::Number(n) if n.is_finite() => n.round().clamp(0., f64::from(u16::MAX)) as u16,
        _ => UI_SCALE_DEFAULT,
    })
}

fn lenient_quality<'de, D: Deserializer<'de>>(d: D) -> Result<Quality, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Stored {
        Known(Quality),
        Other(serde::de::IgnoredAny),
    }
    Ok(match Stored::deserialize(d)? {
        Stored::Known(quality) => quality,
        Stored::Other(_) => Settings::default().share_quality,
    })
}

fn lenient_volume<'de, D: Deserializer<'de>>(d: D) -> Result<Volume, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Stored {
        Number(f64),
        Other(serde::de::IgnoredAny),
    }
    Ok(match Stored::deserialize(d)? {
        Stored::Number(n) if n.is_finite() => {
            Volume::new(n.round().clamp(0., f64::from(Volume::MAX_PERCENT)) as u16)
        }
        _ => Volume::DEFAULT,
    })
}

/// The text of a stored choice, or `None` for any other kind of value.
fn stored_text<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Stored {
        Text(String),
        Other(serde::de::IgnoredAny),
    }
    Ok(match Stored::deserialize(d)? {
        Stored::Text(text) => Some(text),
        Stored::Other(_) => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Persisted;

    fn load(json: &str) -> Persisted {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn a_file_from_before_settings_loads_with_the_defaults() {
        let state = load(r#"{"lobbies": [], "sidebar_width": 240}"#);
        assert_eq!(state.settings, Settings::default());
        assert!(state.settings.close_to_tray);
        assert!(state.settings.sounds, "sounds are on until turned off");
    }

    #[test]
    fn untouched_settings_are_not_written_and_changed_ones_round_trip() {
        let plain = serde_json::to_string(&Persisted::default()).unwrap();
        assert!(!plain.contains("settings"), "{plain}");

        let state = Persisted {
            settings: Settings {
                close_to_tray: false,
                ..Settings::default()
            },
            ..Persisted::default()
        };
        let json = serde_json::to_string(&state).unwrap();
        assert_eq!(load(&json), state);
    }

    #[test]
    fn a_missing_field_takes_its_default_and_unknown_choices_fall_back() {
        let state = load(r#"{"lobbies": [], "settings": {"close_to_tray": false}}"#);
        assert!(!state.settings.close_to_tray);

        for value in [r#""neon""#, "7", "null", r#"{"x": 1}"#, "[]"] {
            let state = load(&format!(
                r#"{{"lobbies": [], "settings": {{"share_quality": {value}}}}}"#
            ));
            assert_eq!(
                state.settings,
                Settings::default(),
                "share_quality: {value}"
            );
        }
    }

    #[test]
    fn the_choices_of_removed_settings_are_ignored() {
        let state = load(
            r#"{"lobbies": [], "settings": {"theme": "gruvbox", "appearance": "light",
                "selected_theme": {"custom": "Dusk"}, "last_settings_tab": "voice",
                "close_to_tray": false}}"#,
        );
        assert!(!state.settings.close_to_tray);
        assert_eq!(
            Settings {
                close_to_tray: true,
                ..state.settings
            },
            Settings::default()
        );
    }

    #[test]
    fn every_choice_round_trips() {
        let state = Persisted {
            settings: Settings {
                close_to_tray: false,
                ui_scale: 120,
                sounds: false,
                input_device: DeviceChoice::Communications,
                output_device: DeviceChoice::Named(crate::NamedDevice {
                    id: "wasapi:{0.0.0.00000000}.{abc}".into(),
                    name: "Headset (Arctis)".into(),
                }),
                member_volumes: Settings::default().member_volumes,
                noise_suppression: NoiseSuppression {
                    on: false,
                    engine: NoiseEngine::Dpdfnet,
                },
                echo_cancellation: true,
                compressor: Compressor {
                    on: false,
                    amount: CompressorAmount::new(85),
                },
                share_quality: Quality::UpTo1080,
                share_audio: false,
                share_volume: Volume::new(75),
                input_mode: InputMode::PushToTalk,
                global_hotkeys: GlobalHotkeys {
                    mute: Some(GlobalHotkey {
                        ctrl: true,
                        alt: false,
                        shift: true,
                        trigger: HotkeyTrigger::Key(0x4D),
                    }),
                    deafen: None,
                    ptt: Some(GlobalHotkey {
                        ctrl: false,
                        alt: false,
                        shift: false,
                        trigger: HotkeyTrigger::Mouse4,
                    }),
                },
            },
            ..Persisted::default()
        };
        let json = serde_json::to_string(&state).unwrap();
        assert!(json.contains(r#""engine":"dpdfnet""#), "{json}");
        assert_eq!(load(&json), state, "{json}");
    }

    #[test]
    fn member_volumes_are_kept_per_lobby_and_member_and_100_percent_is_forgotten() {
        let policy = crate::HttpPolicy::LoopbackOnly;
        let one = LobbyOrigin::parse("https://one.example", policy).unwrap();
        let two = LobbyOrigin::parse("https://two.example", policy).unwrap();
        let (ann, bob): (UserId, UserId) = (
            "usr_000000000000000000000001".parse().unwrap(),
            "usr_000000000000000000000002".parse().unwrap(),
        );
        let mut settings = Settings::default();
        settings.set_member_volume(&one, &ann, Volume::new(150));
        settings.set_member_volume(&one, &bob, Volume::new(0));
        assert_eq!(settings.member_volume(&one, &ann).percent(), 150);
        assert_eq!(settings.member_volume(&one, &bob).percent(), 0);
        assert_eq!(settings.member_volume(&two, &ann), Volume::DEFAULT);

        let state = Persisted {
            settings: settings.clone(),
            ..Persisted::default()
        };
        let json = serde_json::to_string(&state).unwrap();
        assert_eq!(load(&json), state, "{json}");

        settings.set_member_volume(&one, &ann, Volume::DEFAULT);
        settings.set_member_volume(&one, &bob, Volume::DEFAULT);
        assert!(settings.is_default(), "a reset leaves nothing behind");

        let state = load(&json.replace("150", "900"));
        assert_eq!(state.settings.member_volume(&one, &ann).percent(), 200);
    }

    #[test]
    fn device_choices_persist_and_an_old_or_odd_file_means_the_system_default() {
        let chosen = Settings {
            input_device: DeviceChoice::Named(crate::NamedDevice {
                id: "mic-1".into(),
                name: "USB Microphone".into(),
            }),
            output_device: DeviceChoice::Communications,
            ..Settings::default()
        };
        let dir = tempfile::tempdir().unwrap();
        let paths = crate::Paths::resolve(None, Some(dir.path())).unwrap();
        let store = crate::ClientStore::open(&paths).store;
        store.set_settings(&chosen).unwrap();
        drop(store);
        let reopened = crate::ClientStore::open(&paths);
        assert!(reopened.problem.is_none());
        assert_eq!(reopened.store.load_persisted().unwrap().settings, chosen);

        let old = load(r#"{"lobbies": [], "settings": {"close_to_tray": false}}"#);
        assert_eq!(old.settings.input_device, DeviceChoice::SystemDefault);
        assert_eq!(old.settings.output_device, DeviceChoice::SystemDefault);
        for value in [r#""loud""#, "7", "null", r#"{"named": {"id": 1}}"#] {
            let state = load(&format!(
                r#"{{"lobbies": [], "settings": {{"input_device": {value}, "output_device": {value}}}}}"#
            ));
            assert_eq!(state.settings, Settings::default(), "{value}");
        }
    }

    #[test]
    fn the_rack_starts_with_rnnoise_and_the_compressor_in_and_echo_cancellation_out() {
        let old = load(r#"{"lobbies": [], "settings": {"close_to_tray": false}}"#);
        assert_eq!(
            old.settings.noise_suppression,
            NoiseSuppression {
                on: true,
                engine: NoiseEngine::Rnnoise
            }
        );
        assert_eq!(
            old.settings.compressor,
            Compressor {
                on: true,
                amount: CompressorAmount::new(50)
            }
        );
        assert!(!old.settings.echo_cancellation);
        for value in ["3", r#"{"on": "yes"}"#, "[1]", r#""loud""#] {
            let odd = load(&format!(
                r#"{{"lobbies": [], "settings": {{"noise_suppression": {value}, "compressor": {value}}}}}"#
            ));
            assert_eq!(odd.settings, Settings::default(), "{value}");
        }
        for (stored, held) in [("72", 72), ("240", 100), ("-4", 0), (r#""lots""#, 50)] {
            let state = load(&format!(
                r#"{{"lobbies": [], "settings": {{"compressor": {{"amount": {stored}}}}}}}"#
            ));
            assert_eq!(state.settings.compressor.amount.get(), held, "{stored}");
            assert!(
                state.settings.compressor.on,
                "a missing field takes its default"
            );
        }
    }

    #[test]
    fn a_file_that_still_has_studio_mode_loads_and_forgets_it() {
        let old = load(r#"{"lobbies": [], "settings": {"studio_mode": true, "sounds": false}}"#);
        assert!(!old.settings.sounds);
        assert_eq!(
            Settings {
                sounds: true,
                ..old.settings
            },
            Settings::default()
        );
    }

    #[test]
    fn a_file_from_before_the_rack_keeps_its_noise_choice() {
        let noise = |stored: &str| {
            load(&format!(
                r#"{{"lobbies": [], "settings": {{"noise_suppression": "{stored}"}}}}"#
            ))
            .settings
            .noise_suppression
        };
        let rnnoise = NoiseSuppression::default();
        assert_eq!(
            noise("off"),
            NoiseSuppression {
                on: false,
                ..rnnoise
            },
            "taken out, with the default engine to go back in with"
        );
        assert_eq!(
            noise("webrtc"),
            NoiseSuppression {
                on: true,
                engine: NoiseEngine::Webrtc
            }
        );
        assert_eq!(noise("rnnoise"), rnnoise);
    }

    #[test]
    fn the_scale_snaps_to_a_step_inside_the_range() {
        for (stored, shown) in [
            (0, 80),
            (79, 80),
            (80, 80),
            (84, 80),
            (85, 90),
            (100, 100),
            (104, 100),
            (105, 110),
            (149, 150),
            (150, 150),
            (151, 150),
            (u16::MAX, 150),
        ] {
            let mut settings = Settings {
                ui_scale: stored,
                ..Settings::default()
            };
            settings.normalize();
            assert_eq!(settings.ui_scale, shown, "{stored}");
            assert_eq!(snap_ui_scale(shown), shown, "a step stays");
        }
    }

    #[test]
    fn stepping_stops_at_the_ends() {
        assert_eq!(step_ui_scale(100, true), 110);
        assert_eq!(step_ui_scale(100, false), 90);
        assert_eq!(step_ui_scale(150, true), 150);
        assert_eq!(step_ui_scale(80, false), 80);
        assert_eq!(step_ui_scale(0, false), 80, "a stray value lands on a step");
        assert_eq!(step_ui_scale(133, true), 140);
    }

    #[test]
    fn the_scale_is_default_in_an_old_file_and_snapped_on_load() {
        let state = load(r#"{"lobbies": [], "settings": {"close_to_tray": false}}"#);
        assert_eq!(state.settings.ui_scale, 100);

        let dir = tempfile::tempdir().unwrap();
        let paths = crate::Paths::resolve(None, Some(dir.path())).unwrap();
        std::fs::write(
            paths.data_dir.join("state.json"),
            br#"{"lobbies": [], "settings": {"ui_scale": 173}}"#,
        )
        .unwrap();
        let opened = crate::ClientStore::open(&paths);
        assert!(opened.problem.is_none());
        assert_eq!(
            opened.store.load_persisted().unwrap().settings.ui_scale,
            150
        );

        for value in [r#""big""#, "null", "[]", r#"{"x": 1}"#, "-3"] {
            let state = load(&format!(
                r#"{{"lobbies": [], "settings": {{"ui_scale": {value}}}}}"#
            ));
            let mut settings = state.settings;
            settings.normalize();
            assert!(
                [100, 80].contains(&settings.ui_scale),
                "{value}: {}",
                settings.ui_scale
            );
        }
    }
}
