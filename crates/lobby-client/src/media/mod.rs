//! The media engine: pure-Rust transport (str0m) and DSP, libopus as the one
//! C codec. The Voice path:
//!
//! ```text
//! microphone (cpal) → mono 48 kHz ring → lobby-voice-tx: VAD → Opus 128 kbps → lobby-rtc → SFU
//! SFU → lobby-rtc: route by mid → slot ring → output callback: jitter → Opus → mix → speakers
//! ```

mod audio;
#[cfg(feature = "test-support")]
mod bench;
#[cfg(windows)]
mod capture;
mod devices;
mod dpdfnet;
mod dsp;
mod engine;
#[cfg(windows)]
mod gpu;
mod jitter;
mod meter;
#[cfg(windows)]
mod mf;
#[cfg(windows)]
mod mf_decode;
mod mic_volume;
mod mic_watch;
mod mixer;
mod monitor;
mod opus_codec;
mod own_share;
pub(crate) mod pattern;
mod playout;
mod ptt;
#[cfg(target_os = "linux")]
mod pulse;
mod rtc;
mod screen;
#[cfg(windows)]
mod share;
#[cfg(windows)]
mod share_audio;
pub mod sounds;
mod thumbs;
mod vad;
pub(crate) mod video;
mod watch;
#[cfg(windows)]
mod win;

use std::{
    net::SocketAddr,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

use lobby_protocol::{RestartPolicy, Sdp, UserId, VoiceSessionId};
use tokio::sync::mpsc;

pub use audio::MicTest;
#[cfg(feature = "test-support")]
pub use bench::{CaptureChain, CodecLoop, Onset, PlayedBlock, PulseShape, Pulses};
#[cfg(all(windows, feature = "test-support"))]
pub use capture::CaptureFaults;
pub use devices::{
    DEVICE_POLL, DeviceChoice, DeviceKind, DeviceList, DeviceSource, DeviceWatch, Endpoints,
    FakeDevices, NamedDevice, SystemDevices,
};
pub use dsp::{DspConfig, DspControl};
pub(crate) use engine::VoiceHandle;
pub use meter::{MicLevel, MicMeter, MicQuality, MicReading, Zone};
#[cfg(windows)]
pub use mf::hardware_encoder;
pub use mic_volume::{GainUnavailable, MicGain, MicVolume};
pub use monitor::MonitorControl;
pub(crate) use own_share::OwnShareFeed;
pub use own_share::ShareLoad;
pub use ptt::PttControl;
pub use rtc::RouteProbe;
pub use screen::{ScreenSource, SourceId, SourceKind, TestMotion, list_sources};
#[cfg(all(windows, feature = "test-support"))]
pub use screen::{grab_monitor, grab_window};
pub use thumbs::{
    ThumbUpdate, Thumbnail, Thumbnails, request_thumbnails, synthetic as synthetic_thumbnail,
};
pub use video::{PaintSize, VideoFeed, VideoFrame};
pub use watch::WatchLoad;
#[cfg(windows)]
pub use win::{is_minimized, print_window};

use crate::{NoiseSuppression, session::SessionEvent};

static SHARE_BLOCKED: Mutex<Option<MediaError>> = Mutex::new(None);

/// CLI flag used when re-execing the app to probe the hardware H.264 encoder out of process.
pub const ENCODER_PROBE_FLAG: &str = "--probe-encoder";

#[cfg(any(windows, test))]
const ENCODER_PROBE_ACTIVE: &str = "encoder-probe.active";
#[cfg(any(windows, test))]
const ENCODER_PROBE_DISABLED: &str = "encoder-probe.disabled";
#[cfg(windows)]
const ENCODER_PROBE_TIMEOUT: Duration = Duration::from_secs(5);
#[cfg(any(windows, test))]
const PROBE_EXIT_OK: i32 = 0;
#[cfg(any(windows, test))]
const PROBE_EXIT_NO_ENCODER: i32 = 2;
const PROBE_EXIT_UNSUPPORTED: i32 = 3;

/// Why this computer cannot share a screen, as the latest probe found ([`Client::probe_share`]);
/// `None` before one has ended. Screen Share needs Windows and a GPU with a hardware H.264
/// encoder.
///
/// [`Client::probe_share`]: crate::Client::probe_share
pub fn share_blocked() -> Option<MediaError> {
    SHARE_BLOCKED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

/// Why this computer cannot watch a Screen Share: only Windows has an H.264 decoder to use.
pub fn watch_blocked() -> Option<MediaError> {
    cfg!(not(windows)).then_some(MediaError::WatchUnsupported)
}

/// Runs the hardware H.264 encoder probe for the `--probe-encoder` child process and returns its
/// exit code: `0` when an encoder is found, `2` when none is found, and `3` when Screen Share is
/// unsupported on this OS.
pub fn run_encoder_probe() -> i32 {
    #[cfg(windows)]
    {
        if hardware_encoder().is_some() {
            PROBE_EXIT_OK
        } else {
            PROBE_EXIT_NO_ENCODER
        }
    }
    #[cfg(not(windows))]
    {
        PROBE_EXIT_UNSUPPORTED
    }
}

/// Probes whether this computer can Screen Share, guarding hardware encoder discovery with an
/// unclean-exit marker in `data_dir` and a timed `--probe-encoder` subprocess when `data_dir` is
/// provided and fake media is not active.
pub fn probe_share_safe(data_dir: Option<&Path>) -> Option<MediaError> {
    #[cfg(windows)]
    let blocked = match data_dir {
        Some(dir) => probe_with_marker(dir, probe_hardware_windows),
        None => hardware_encoder()
            .is_none()
            .then_some(MediaError::NoHardwareEncoder),
    };
    #[cfg(not(windows))]
    let blocked = {
        let _ = data_dir;
        Some(MediaError::ShareUnsupported)
    };
    tracing::info!(blocked = ?blocked, "screen share probed");
    *SHARE_BLOCKED.lock().unwrap_or_else(|e| e.into_inner()) = blocked.clone();
    blocked
}

#[cfg(any(windows, test))]
#[derive(Debug, Clone, PartialEq, Eq)]
enum ProbeOutcome {
    Clean(Option<MediaError>),
    Unclean(&'static str),
}

#[cfg(any(windows, test))]
#[derive(Debug, Clone, PartialEq, Eq)]
enum SubprocessResult {
    Ran(ProbeOutcome),
    SpawnFailed,
}

#[cfg(windows)]
fn is_fake_media_env() -> bool {
    std::env::var("LOBBY_FAKE_MEDIA").is_ok_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

#[cfg(windows)]
fn probe_hardware_windows() -> ProbeOutcome {
    if cfg!(test) || is_fake_media_env() {
        return ProbeOutcome::Clean(
            hardware_encoder()
                .is_none()
                .then_some(MediaError::NoHardwareEncoder),
        );
    }
    if let Ok(exe) = std::env::current_exe() {
        let mut cmd = std::process::Command::new(exe);
        cmd.arg(ENCODER_PROBE_FLAG);
        if let SubprocessResult::Ran(outcome) = run_subprocess_probe(cmd, ENCODER_PROBE_TIMEOUT) {
            return outcome;
        }
    }
    ProbeOutcome::Clean(
        hardware_encoder()
            .is_none()
            .then_some(MediaError::NoHardwareEncoder),
    )
}

#[cfg(any(windows, test))]
fn probe_with_marker(dir: &Path, run: impl FnOnce() -> ProbeOutcome) -> Option<MediaError> {
    let active = dir.join(ENCODER_PROBE_ACTIVE);
    let disabled = dir.join(ENCODER_PROBE_DISABLED);
    if disabled.exists() {
        tracing::warn!(
            marker = %disabled.display(),
            "skipping hardware encoder probe: previous probe disabled it"
        );
        return Some(MediaError::NoHardwareEncoder);
    }
    if active.exists() {
        tracing::warn!(
            marker = %active.display(),
            "previous hardware encoder probe did not exit cleanly; disabling hardware encoder"
        );
        let _ = std::fs::write(
            &disabled,
            concat!("unclean-exit ", env!("CARGO_PKG_VERSION")),
        );
        let _ = std::fs::remove_file(&active);
        return Some(MediaError::NoHardwareEncoder);
    }
    let _ = std::fs::create_dir_all(dir);
    let _ = std::fs::write(&active, env!("CARGO_PKG_VERSION"));
    match run() {
        ProbeOutcome::Clean(blocked) => {
            let _ = std::fs::remove_file(&active);
            blocked
        }
        ProbeOutcome::Unclean(reason) => {
            tracing::warn!(
                reason,
                "hardware encoder probe failed uncleanly; disabling hardware encoder"
            );
            let _ = std::fs::write(&disabled, format!("{reason} {}", env!("CARGO_PKG_VERSION")));
            let _ = std::fs::remove_file(&active);
            Some(MediaError::NoHardwareEncoder)
        }
    }
}

#[cfg(any(windows, test))]
fn run_subprocess_probe(mut cmd: std::process::Command, timeout: Duration) -> SubprocessResult {
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let Ok(mut child) = cmd.spawn() else {
        return SubprocessResult::SpawnFailed;
    };
    let deadline = std::time::Instant::now() + timeout;
    const POLL_INTERVAL: Duration = Duration::from_millis(20);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let outcome = match status.code() {
                    Some(PROBE_EXIT_OK) => ProbeOutcome::Clean(None),
                    Some(PROBE_EXIT_NO_ENCODER) => {
                        ProbeOutcome::Clean(Some(MediaError::NoHardwareEncoder))
                    }
                    Some(PROBE_EXIT_UNSUPPORTED) => {
                        ProbeOutcome::Clean(Some(MediaError::ShareUnsupported))
                    }
                    _ => ProbeOutcome::Unclean("crashed"),
                };
                return SubprocessResult::Ran(outcome);
            }
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return SubprocessResult::Ran(ProbeOutcome::Unclean("timed-out"));
                }
                std::thread::sleep(POLL_INTERVAL);
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return SubprocessResult::Ran(ProbeOutcome::Unclean("wait-failed"));
            }
        }
    }
}

/// How long opening the microphone and speakers may take. The devices open
/// on the `lobby-audio` thread, never the caller's; the Session gives up after this long.
pub(crate) const DEVICE_START_TIMEOUT: Duration = Duration::from_secs(3);

pub const SAMPLE_RATE: u32 = 48_000;
/// One 20 ms Opus frame at 48 kHz.
pub const FRAME: usize = 960;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tone {
    pub hz: f32,
    pub amplitude: f32,
}

impl Tone {
    pub fn hz(hz: f32) -> Tone {
        Tone {
            hz,
            amplitude: 0.25,
        }
    }

    /// The `n`th sample at 48 kHz.
    pub(crate) fn sample(self, n: u64) -> f32 {
        let step = std::f64::consts::TAU * f64::from(self.hz) / f64::from(SAMPLE_RATE);
        (f64::from(self.amplitude) * (step * n as f64).sin()) as f32
    }
}

/// A device to open, and where to ask which devices there are.
#[derive(Clone)]
pub struct DeviceSetup {
    pub choice: DeviceChoice,
    pub source: Arc<dyn DeviceSource>,
}

impl DeviceSetup {
    pub fn new(choice: DeviceChoice, source: Arc<dyn DeviceSource>) -> Self {
        Self { choice, source }
    }
}

impl std::fmt::Debug for DeviceSetup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "DeviceSetup({:?})", self.choice)
    }
}

#[derive(Debug, Clone)]
pub enum AudioSource {
    /// The microphone, whose raw level is measured into `level`.
    Device {
        setup: DeviceSetup,
        level: MicLevel,
    },
    Synthetic(Tone),
    #[cfg(feature = "test-support")]
    Pulses(Pulses),
    /// A microphone that does not open: the devices report this error.
    #[cfg(feature = "test-support")]
    Broken(MediaError),
}

pub enum AudioSink {
    Device(DeviceSetup),
    Null,
    #[cfg(feature = "test-support")]
    Capture(rtrb::Producer<f32>),
    #[cfg(feature = "test-support")]
    Timed(rtrb::Producer<PlayedBlock>),
}

impl std::fmt::Debug for AudioSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Device(_) => "Device",
            Self::Null => "Null",
            #[cfg(feature = "test-support")]
            Self::Capture(_) => "Capture",
            #[cfg(feature = "test-support")]
            Self::Timed(_) => "Timed",
        })
    }
}

/// How fast ICE notices that the path to the SFU is dead. Consent checks run every `max_rto`; an
/// unanswered one is retransmitted after `initial_rto`, doubling up to `max_rto`, and after
/// `retransmits` unanswered ones the path is down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StunTimings {
    pub initial_rto: Duration,
    pub max_rto: Duration,
    pub retransmits: usize,
}

impl Default for StunTimings {
    fn default() -> Self {
        StunTimings {
            initial_rto: Duration::from_millis(100),
            max_rto: Duration::from_millis(500),
            retransmits: 5,
        }
    }
}

#[derive(Debug)]
pub struct MediaConfig {
    pub source: AudioSource,
    pub sink: AudioSink,
    pub stun: StunTimings,
    pub restart: RestartPolicy,
    /// Restart the media path when the OS reports a network change that moves our route to the
    /// SFU (Windows only). Tests leave the machine's network alone.
    pub watch_network: bool,
    pub route: RouteProbe,
    /// How the microphone is cleaned; the call follows changes to it as they are made.
    pub dsp: DspControl,
    /// Whether the person hears themselves; the call follows changes to it as they are made.
    pub monitor: MonitorControl,
    /// Live Push-to-Talk mode and pressed state; read on every 20 ms capture frame.
    pub ptt: PttControl,
    #[cfg(all(windows, feature = "test-support"))]
    pub capture_faults: CaptureFaults,
    /// Joining fails with this error before anything starts, as a media thread that cannot be
    /// spawned does.
    #[cfg(feature = "test-support")]
    pub start_fails: Option<MediaError>,
    /// A Watch's decoder breaks after this many pictures, as one that fails does.
    #[cfg(feature = "test-support")]
    pub decoder_fails_after: Option<u64>,
    /// The microphone counts as silent after this many 20 ms frames of zeros, not 5 s of them.
    #[cfg(feature = "test-support")]
    pub mic_silent_after: Option<u32>,
}

impl MediaConfig {
    /// The microphone and speakers `input` and `output` name. `level` hears the microphone and
    /// `dsp` says how it is cleaned.
    pub fn devices(
        input: DeviceChoice,
        output: DeviceChoice,
        devices: Arc<dyn DeviceSource>,
        level: MicLevel,
        dsp: DspControl,
    ) -> MediaConfig {
        MediaConfig {
            source: AudioSource::Device {
                setup: DeviceSetup::new(input, devices.clone()),
                level,
            },
            sink: AudioSink::Device(DeviceSetup::new(output, devices)),
            stun: StunTimings::default(),
            restart: RestartPolicy::DEFAULT,
            watch_network: true,
            route: RouteProbe::default(),
            dsp,
            monitor: MonitorControl::default(),
            ptt: PttControl::default(),
            #[cfg(all(windows, feature = "test-support"))]
            capture_faults: CaptureFaults::default(),
            #[cfg(feature = "test-support")]
            start_fails: None,
            #[cfg(feature = "test-support")]
            decoder_fails_after: None,
            #[cfg(feature = "test-support")]
            mic_silent_after: None,
        }
    }

    /// No devices and no OS hooks: for tests and automation. The tone is not speech, so no noise
    /// suppression: it would take it out.
    pub fn fake() -> MediaConfig {
        MediaConfig {
            source: AudioSource::Synthetic(Tone::hz(440.0)),
            sink: AudioSink::Null,
            stun: StunTimings::default(),
            restart: RestartPolicy::DEFAULT,
            watch_network: false,
            route: RouteProbe::default(),
            dsp: DspControl::new(DspConfig {
                noise: NoiseSuppression {
                    on: false,
                    ..NoiseSuppression::default()
                },
                ..DspConfig::default()
            }),
            monitor: MonitorControl::default(),
            ptt: PttControl::default(),
            #[cfg(all(windows, feature = "test-support"))]
            capture_faults: CaptureFaults::default(),
            #[cfg(feature = "test-support")]
            start_fails: None,
            #[cfg(feature = "test-support")]
            decoder_fails_after: None,
            #[cfg(feature = "test-support")]
            mic_silent_after: None,
        }
    }
}

/// Numbers this client's Voice sessions (one per Join), so an event or a command outcome that
/// belongs to an ended one is recognised and ignored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VoiceCallId(pub(crate) u64);

/// Numbers this client's Screen Shares and watches within the Session, so the outcome of an
/// earlier one (a late refusal, a capture thread that is ending) never ends a newer one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ShareOpId(pub(crate) u64);

#[derive(Debug, Clone)]
pub(crate) struct VoiceEvents {
    call: VoiceCallId,
    tx: mpsc::Sender<SessionEvent>,
}

impl VoiceEvents {
    pub fn new(call: VoiceCallId, tx: mpsc::Sender<SessionEvent>) -> Self {
        Self { call, tx }
    }

    fn wrap(&self, event: VoiceEvent) -> SessionEvent {
        SessionEvent::Voice {
            call: self.call,
            event,
        }
    }

    /// Never waits: `false` if the queue is full (or gone), so the caller can retry.
    pub fn try_send(&self, event: VoiceEvent) -> bool {
        self.tx.try_send(self.wrap(event)).is_ok()
    }

    pub async fn send(&self, event: VoiceEvent) {
        let _ = self.tx.send(self.wrap(event)).await;
    }

    /// From a plain thread (never inside a runtime): waits for room, so the event is not lost.
    pub fn blocking_send(&self, event: VoiceEvent) {
        let _ = self.tx.blocking_send(self.wrap(event));
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VoiceEvent {
    DevicesReady,
    /// The chosen microphone or speakers are gone, and the system default stands in.
    DeviceFellBack {
        kind: DeviceKind,
        wanted: String,
    },
    Answer {
        vsid: VoiceSessionId,
        rev: u32,
        sdp: Sdp,
    },
    /// This Member's own VAD verdict on what the microphone sends.
    Speaking(bool),
    /// The other Members speaking in what this client plays now, sorted, when that changes.
    Speakers(Vec<UserId>),
    /// The Member has talked for a second with the microphone muted. At most once per mute.
    TalkingMuted,
    /// The unmuted microphone has sent only digital zeros for seconds: a mute switch on a
    /// headset, or the OS's microphone privacy switch. Once per call until sound returns.
    MicSilent,
    /// ICE lost the path to the SFU, or has one again.
    Path(PathState),
    /// The OS reported an interface or address added or removed.
    NetworkChanged(RouteChange),
    /// Once a second, once ICE has a path.
    Stats(VoiceStats),
    Failed(MediaError),
    ShareFailed {
        share: ShareOpId,
        error: MediaError,
    },
    /// The share's first picture came, or what it captures changed size, as a shared window
    /// does when it is resized: the server is to hear of it.
    ShareSource {
        share: ShareOpId,
        size: lobby_protocol::SourceSize,
    },
    /// The Watch's feed holds the first picture of `sharer`'s share, and has only theirs from
    /// now on.
    WatchShows {
        watch: ShareOpId,
        sharer: UserId,
    },
    /// The Watch's decoder stopped for good.
    WatchFailed {
        watch: ShareOpId,
        error: MediaError,
    },
    /// Once a second while the Watch runs: how busy its threads were.
    WatchLoad {
        watch: ShareOpId,
        load: WatchLoad,
    },
    /// Once a second while the share runs: how many pictures the capture offered the encoder and
    /// how many it encoded.
    ShareLoad {
        share: ShareOpId,
        load: ShareLoad,
    },
    /// An Ink batch relayed by the SFU over the `ink` DataChannel.
    Ink(lobby_protocol::InkRelay),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathState {
    Up,
    Down,
}

/// What a network change did to the route to the SFU.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteChange {
    Same,
    /// The OS now reaches the SFU through another local address.
    Moved,
}

/// How the media reaches the SFU: UDP, or TCP where the network blocks UDP.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaPath {
    Udp,
    Tcp,
}

/// The media connection as it was over the last second, for the Voice stats dialog. Audio is
/// always Opus and Screen Share always H.264: the only codecs this client negotiates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceStats {
    pub path: MediaPath,
    pub sfu: SocketAddr,
    pub rtt: Option<Duration>,
    /// Of the packets sent to this client, and of those it sent, in tenths of a percent; `None`
    /// before the first report.
    pub loss_in: Option<u16>,
    pub loss_out: Option<u16>,
    /// The highest jitter among the Members this client hears.
    pub jitter: Option<Duration>,
    /// Bits per second; `None` until a second report.
    pub audio_out: Option<u64>,
    pub audio_in: Option<u64>,
    /// What str0m's bandwidth estimate says this client can send, in bits per second; `None`
    /// until it has one.
    pub uplink_estimate: Option<u64>,
    /// While sharing.
    pub share_out: Option<VideoStats>,
    /// While watching.
    pub share_in: Option<VideoStats>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoStats {
    /// `None` until a second report.
    pub bits_per_second: Option<u64>,
    /// Width and height of the latest picture, once there is one.
    pub size: Option<(u32, u32)>,
    /// What encoded the latest picture of this client's own share: the GPU's encoder by its
    /// maker's name.
    pub encoder: Option<Arc<str>>,
    /// Whether the GPU decoded the latest picture of the watched share; `None` for the own share
    /// and before the first picture.
    pub hardware_decode: Option<bool>,
    /// Frames of the watched share lost to holes no retransmission filled over the last second:
    /// the hole, and the delta frames discarded after it until the next keyframe. Zero on the
    /// own share.
    pub lost: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MediaError {
    #[error("No microphone found. Connect one and try again.")]
    NoDevice,
    #[error("No speakers or headphones found. Connect some and try again.")]
    NoOutputDevice,
    #[error("The audio device is not available.")]
    DeviceNotFound,
    #[error("The audio device is in use by another application.")]
    DeviceBusy,
    #[error("The audio device didn't respond. Check it and try again.")]
    DeviceTimeout,
    #[cfg_attr(
        windows,
        error("Microphone access was denied. Allow it in Windows privacy settings.")
    )]
    #[cfg_attr(
        not(windows),
        error("Microphone access was denied. Allow it in your system's privacy settings.")
    )]
    PermissionDenied,
    #[error("Audio device error: {0}")]
    Device(String),
    /// Neither PulseAudio nor PipeWire answers, and ALSA could not be opened without them.
    #[cfg(target_os = "linux")]
    #[error(
        "Lobby cannot reach a sound server (PulseAudio or PipeWire), so it has no sound. Start \
         one and join Voice again."
    )]
    NoSoundServer,
    #[error("No network route to the voice server: {0}")]
    NoRoute(String),
    #[error("Audio codec error: {0}")]
    Codec(String),
    #[error("Connection failed: {0}")]
    Transport(String),
    #[error("Screen capture failed: {0}")]
    Capture(String),
    #[error("The shared window was closed.")]
    SourceClosed,
    #[error("That screen or window is no longer available.")]
    SourceGone,
    /// The window keeps itself out of captures; it holds the window's name.
    #[error("{}", crate::copy::window_blocks_sharing(.0))]
    SourceBlocked(String),
    /// The window is minimized; it holds the window's name.
    #[error("{}", crate::copy::window_minimized(.0))]
    SourceMinimized(String),
    #[error("{}", crate::copy::SHARE_UNAVAILABLE)]
    ShareUnsupported,
    #[error("{}", crate::copy::WATCH_UNAVAILABLE)]
    WatchUnsupported,
    #[error("This computer's GPU has no hardware H.264 encoder, which Screen Share needs.")]
    NoHardwareEncoder,
    #[error("This computer has no H.264 decoder. On Windows N, install the Media Feature Pack.")]
    NoDecoder,
    #[error("Video error: {0}")]
    Video(String),
}

#[cfg(test)]
mod probe_tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    #[test]
    fn clean_probe_removes_active_marker_and_keeps_encoder_enabled() {
        let dir = tempfile::tempdir().unwrap();
        let active = dir.path().join(ENCODER_PROBE_ACTIVE);
        let disabled = dir.path().join(ENCODER_PROBE_DISABLED);

        let blocked = probe_with_marker(dir.path(), || {
            assert!(active.exists(), "active marker exists while probing");
            ProbeOutcome::Clean(None)
        });
        assert_eq!(blocked, None);
        assert!(!active.exists());
        assert!(!disabled.exists());

        let no_enc = probe_with_marker(dir.path(), || {
            ProbeOutcome::Clean(Some(MediaError::NoHardwareEncoder))
        });
        assert_eq!(no_enc, Some(MediaError::NoHardwareEncoder));
        assert!(!active.exists());
        assert!(!disabled.exists());
    }

    #[test]
    fn stale_active_marker_disables_future_probes_without_running() {
        let dir = tempfile::tempdir().unwrap();
        let active = dir.path().join(ENCODER_PROBE_ACTIVE);
        let disabled = dir.path().join(ENCODER_PROBE_DISABLED);
        std::fs::write(&active, "0.4.2").unwrap();

        let ran = AtomicBool::new(false);
        let blocked = probe_with_marker(dir.path(), || {
            ran.store(true, Ordering::SeqCst);
            ProbeOutcome::Clean(None)
        });
        assert_eq!(blocked, Some(MediaError::NoHardwareEncoder));
        assert!(!ran.load(Ordering::SeqCst));
        assert!(!active.exists());
        assert!(disabled.exists());

        // Subsequent runs also skip the probe while disabled marker exists.
        let again = probe_with_marker(dir.path(), || {
            ran.store(true, Ordering::SeqCst);
            ProbeOutcome::Clean(None)
        });
        assert_eq!(again, Some(MediaError::NoHardwareEncoder));
        assert!(!ran.load(Ordering::SeqCst));
    }

    #[test]
    fn unclean_probe_writes_disabled_marker_and_prevents_loop() {
        let dir = tempfile::tempdir().unwrap();
        let active = dir.path().join(ENCODER_PROBE_ACTIVE);
        let disabled = dir.path().join(ENCODER_PROBE_DISABLED);

        let blocked = probe_with_marker(dir.path(), || ProbeOutcome::Unclean("crashed"));
        assert_eq!(blocked, Some(MediaError::NoHardwareEncoder));
        assert!(!active.exists());
        assert!(disabled.exists());

        let ran = AtomicBool::new(false);
        let next = probe_with_marker(dir.path(), || {
            ran.store(true, Ordering::SeqCst);
            ProbeOutcome::Clean(None)
        });
        assert_eq!(next, Some(MediaError::NoHardwareEncoder));
        assert!(!ran.load(Ordering::SeqCst));
    }

    #[test]
    fn subprocess_probe_maps_exit_codes_and_timeouts() {
        let make_exit = |code: i32| {
            #[cfg(windows)]
            {
                let mut cmd = std::process::Command::new("cmd");
                cmd.args(["/C", &format!("exit {code}")]);
                cmd
            }
            #[cfg(not(windows))]
            {
                let mut cmd = std::process::Command::new("sh");
                cmd.args(["-c", &format!("exit {code}")]);
                cmd
            }
        };

        assert_eq!(
            run_subprocess_probe(make_exit(PROBE_EXIT_OK), Duration::from_secs(5)),
            SubprocessResult::Ran(ProbeOutcome::Clean(None))
        );
        assert_eq!(
            run_subprocess_probe(make_exit(PROBE_EXIT_NO_ENCODER), Duration::from_secs(5)),
            SubprocessResult::Ran(ProbeOutcome::Clean(Some(MediaError::NoHardwareEncoder)))
        );
        assert_eq!(
            run_subprocess_probe(make_exit(PROBE_EXIT_UNSUPPORTED), Duration::from_secs(5)),
            SubprocessResult::Ran(ProbeOutcome::Clean(Some(MediaError::ShareUnsupported)))
        );
        assert_eq!(
            run_subprocess_probe(make_exit(101), Duration::from_secs(5)),
            SubprocessResult::Ran(ProbeOutcome::Unclean("crashed"))
        );

        let slow = {
            #[cfg(windows)]
            {
                let mut cmd = std::process::Command::new("ping");
                cmd.args(["-n", "6", "127.0.0.1"]);
                cmd
            }
            #[cfg(not(windows))]
            {
                let mut cmd = std::process::Command::new("sleep");
                cmd.arg("5");
                cmd
            }
        };
        assert_eq!(
            run_subprocess_probe(slow, Duration::from_millis(100)),
            SubprocessResult::Ran(ProbeOutcome::Unclean("timed-out"))
        );
    }
}
