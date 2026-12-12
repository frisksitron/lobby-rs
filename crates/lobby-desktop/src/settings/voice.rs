//! Settings' Voice section, in three groups under small headings. Microphone: its select, the
//! live level meter beside the Hear yourself button, a line kept for what is wrong, and the
//! microphone's Windows volume. Speakers: its select. Sound: the three clean-up steps (echo
//! cancellation, noise suppression, the compressor), then the UI sounds. Noise suppression is one
//! select of Off and its engines ([`NoiseChoice`]), the compressor one of Off, Standard or Strong
//! ([`CompressorChoice`]). A device choice is written through `Lobbies` at once, and the call that
//! is on moves to it. A switch, select or slider is written through `Lobbies` too, and the Shell
//! hands the call that is on what was saved.
//!
//! The lists come from a [`DeviceWatch`] that lives as long as the page is open, and so do the
//! microphone test and its volume: the meter opens the chosen microphone on a stream of its own,
//! except in a call, where it reads the level the call is already measuring. Mic volume reads and
//! sets the chosen microphone's Windows level, found in the watch's lists. Hear yourself (Monitor)
//! is heard in the call that is on; with none on, the page's test plays the microphone through a
//! call's chain to the speakers instead. It goes off when the page closes.

use std::{rc::Rc, time::Duration};

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, RenderOnce, SharedString, Styled as _, Subscription, Task,
    TestSupportExt as _, Window,
    base::slider::{SliderEvent, SliderState},
    div,
    prelude::FluentBuilder as _,
};
use lobby_client::{
    Compressor, CompressorAmount, DEVICE_POLL, DeviceChoice, DeviceKind, DeviceList, DeviceSetup,
    DeviceWatch, Endpoints, GainUnavailable, InputMode, Intent, MediaError, MicGain, MicLevel,
    MicMeter, MicTest, MicVolume, MonitorControl, NoiseEngine, NoiseSuppression, Settings,
    VoicePhase, copy,
};

use super::{
    GROUP_GAP, group,
    mic_meter::{FAKE_RATE, Meter, MicMeterBar, MicMeterView, mic_hint},
    row, section,
    voice_shared::VoiceShared,
};
use crate::{
    components::{PERCENT_W, READOUT_GAP, page_select, truncated_text},
    kit::{
        ActiveTheme as _,
        searchable_list::{SearchableListDelegate, SearchableListItem, SearchableVec},
        select::{SelectEvent, SelectState},
    },
    lobbies::Lobbies,
    lobby_view::VoiceDevices,
    scale::u,
    session_entity::SessionEntity,
    ui,
};

pub type Items = SearchableVec<DeviceOption>;

/// How often the section checks for a new device list, mic failure, or Windows input volume.
/// Live 30 Hz microphone levels live in [`MicMeterView`] so this view never repaints on them.
const STATUS_POLL: Duration = Duration::from_millis(100);
/// Fake media's microphone has a volume of its own, so Input level never sets a real microphone's.
const FAKE_GAIN: f32 = 0.8;
/// The slider runs in whole percent, as Windows shows the input level.
const PERCENT_MAX: f32 = 100.;

const SLIDER_W: f32 = 140.;
/// The noise and compressor selects beside their rows' words.
const CHOICE_W: f32 = 136.;
/// Where a stored compressor amount stops reading as Standard and starts reading as Strong: the
/// middle of the two choices.
const STRONG_FROM: u8 = (CompressorAmount::DEFAULT.get() + CompressorAmount::STRONG.get()) / 2;
/// What a control not usable yet fades back to.
const SET_ASIDE: f32 = 0.45;
/// The meter and its button on one line, and the hint slot closer under them than rows are.
const LISTEN_GAP: f32 = 12.;
const LISTEN_HINT_GAP: f32 = 4.;

/// What the selects list before the watch's first read.
static NOT_READ: Endpoints = Endpoints {
    devices: Vec::new(),
    default: None,
    communications: None,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceOption {
    pub choice: DeviceChoice,
    pub label: SharedString,
}

impl SearchableListItem for DeviceOption {
    type Value = DeviceChoice;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn value(&self) -> &DeviceChoice {
        &self.choice
    }

    fn display_title(&self) -> Option<AnyElement> {
        Some(truncated_text("device-shown", self.label.clone()).into_any_element())
    }
}

/// The select's lines: the two defaults, then each device by name. A chosen device that is not
/// listed (unplugged) is kept as the last line, so the select still says what is chosen.
pub fn options(endpoints: &Endpoints, chosen: &DeviceChoice) -> Vec<DeviceOption> {
    let option = |choice, label: &str| DeviceOption {
        choice,
        label: label.to_owned().into(),
    };
    let mut lines = vec![option(
        DeviceChoice::SystemDefault,
        copy::DEVICE_SYSTEM_DEFAULT,
    )];
    if endpoints.has_communications() {
        lines.push(option(
            DeviceChoice::Communications,
            copy::DEVICE_COMMUNICATIONS,
        ));
    }
    lines.extend(
        endpoints
            .devices
            .iter()
            .map(|d| option(DeviceChoice::Named(d.clone()), &d.name)),
    );
    if let DeviceChoice::Named(wanted) = chosen
        && endpoints.get(&wanted.id).is_none()
    {
        lines.push(option(
            chosen.clone(),
            &format!("{} ({})", wanted.name, copy::DEVICE_NOT_CONNECTED),
        ));
    }
    lines
}

/// What the page opens the microphone for while no call has it open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Listening {
    /// The microphone row's meter alone.
    Meter,
    /// Monitor: through a call's chain to the speakers.
    Monitor,
}

const OFF: &str = "Off";

/// A line of the noise suppression select: Off, or one of the engines under its label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoiseChoice {
    Off,
    On(NoiseEngine),
}

impl NoiseChoice {
    fn all() -> Vec<NoiseChoice> {
        std::iter::once(NoiseChoice::Off)
            .chain(NoiseEngine::ALL.map(NoiseChoice::On))
            .collect()
    }

    fn of(noise: NoiseSuppression) -> Self {
        if noise.on {
            NoiseChoice::On(noise.engine)
        } else {
            NoiseChoice::Off
        }
    }

    /// Off keeps the engine, so turning it back on finds the last choice.
    fn set(self, noise: &mut NoiseSuppression) {
        match self {
            NoiseChoice::Off => noise.on = false,
            NoiseChoice::On(engine) => *noise = NoiseSuppression { on: true, engine },
        }
    }
}

impl SearchableListItem for NoiseChoice {
    type Value = NoiseChoice;

    fn title(&self) -> SharedString {
        match self {
            NoiseChoice::Off => OFF,
            NoiseChoice::On(engine) => engine.label(),
        }
        .into()
    }

    fn value(&self) -> &NoiseChoice {
        self
    }
}

/// A line of the compressor select. Settings stores an amount; this is the scale a person picks
/// from, and the only place that maps the two.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompressorChoice {
    Off,
    Standard,
    Strong,
}

impl CompressorChoice {
    const ALL: [CompressorChoice; 3] = [
        CompressorChoice::Off,
        CompressorChoice::Standard,
        CompressorChoice::Strong,
    ];

    /// A stored amount reads as the nearer of Standard and Strong.
    fn of(compressor: Compressor) -> Self {
        match (compressor.on, compressor.amount.get() < STRONG_FROM) {
            (false, _) => CompressorChoice::Off,
            (true, true) => CompressorChoice::Standard,
            (true, false) => CompressorChoice::Strong,
        }
    }

    fn set(self, compressor: &mut Compressor) {
        compressor.on = self != CompressorChoice::Off;
        match self {
            CompressorChoice::Off => {}
            CompressorChoice::Standard => compressor.amount = CompressorAmount::DEFAULT,
            CompressorChoice::Strong => compressor.amount = CompressorAmount::STRONG,
        }
    }
}

impl SearchableListItem for CompressorChoice {
    type Value = CompressorChoice;

    fn title(&self) -> SharedString {
        match self {
            CompressorChoice::Off => OFF,
            CompressorChoice::Standard => "Standard",
            CompressorChoice::Strong => "Strong",
        }
        .into()
    }

    fn value(&self) -> &CompressorChoice {
        self
    }
}

/// A clean-up step's select, listing `T`.
type Choices<T> = SelectState<SearchableVec<T>>;

/// The section's controls that keep a state of their own: the microphone's input level slider in
/// whole percent, and the selects for noise suppression and the compressor.
#[derive(Clone)]
pub struct VoiceControls {
    gain: Entity<SliderState>,
    noise: Entity<Choices<NoiseChoice>>,
    compressor: Entity<Choices<CompressorChoice>>,
}

impl VoiceControls {
    pub fn new(gain_percent: f32, window: &mut Window, cx: &mut App) -> Self {
        let gain = cx.new(|_| {
            SliderState::new()
                .min(0.)
                .max(PERCENT_MAX)
                .step(1.)
                .default_value(gain_percent)
        });
        let noise = SearchableVec::new(NoiseChoice::all());
        let compressor = SearchableVec::new(CompressorChoice::ALL);
        Self {
            gain,
            noise: cx.new(|cx| SelectState::new(noise, None, window, cx)),
            compressor: cx.new(|cx| SelectState::new(compressor, None, window, cx)),
        }
    }
}

/// Puts the select on `shown`, unless it already stands there.
fn show_choice<T>(select: &Entity<Choices<T>>, shown: T, window: &mut Window, cx: &mut App)
where
    T: SearchableListItem<Value = T> + PartialEq + Clone + 'static,
{
    if select.read(cx).selected_value() != Some(&shown) {
        select.update(cx, |select, cx| {
            select.set_selected_value(&shown, window, cx)
        });
    }
}

pub struct VoiceSettingsView {
    lobbies: Entity<Lobbies>,
    devices: VoiceDevices,
    session: Option<Entity<SessionEntity>>,
    level: MicLevel,
    watch: DeviceWatch,
    /// None until the watch's first read.
    list: Option<DeviceList>,
    input: Entity<SelectState<Items>>,
    output: Entity<SelectState<Items>>,
    controls: VoiceControls,
    meter: Entity<MicMeterView>,
    test: Option<(Listening, MicTest)>,
    /// The chosen microphone's Windows volume.
    volume: MicVolume,
    monitor: MonitorControl,
    gain_shown: MicGain,
    failure: Option<MediaError>,
    in_call: bool,
    _watching: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl VoiceSettingsView {
    pub(crate) fn command_monitor(&mut self, on: Option<bool>, cx: &mut Context<Self>) {
        self.monitor.set_on(on.unwrap_or(!self.monitor.is_on()));
        self.sync_test(cx);
        cx.notify();
    }
    pub fn new(
        lobbies: Entity<Lobbies>,
        devices: VoiceDevices,
        session: Option<Entity<SessionEntity>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let VoiceShared { level, monitor, .. } = VoiceShared::of(cx);
        let watch = DeviceWatch::start(devices.source(), DEVICE_POLL);
        let list = watch.take();
        let input = cx.new(|cx| SelectState::new(Items::new(Vec::new()), None, window, cx));
        let output = cx.new(|cx| SelectState::new(Items::new(Vec::new()), None, window, cx));
        let controls = VoiceControls::new(0., window, cx);
        let mut subscriptions = vec![
            cx.subscribe_in(&input, window, |this, _, ev: &SelectEvent<Items>, w, cx| {
                this.picked(DeviceKind::Input, ev, w, cx)
            }),
            cx.subscribe_in(
                &output,
                window,
                |this, _, ev: &SelectEvent<Items>, w, cx| {
                    this.picked(DeviceKind::Output, ev, w, cx)
                },
            ),
            cx.subscribe(&controls.gain, |this, _, ev: &SliderEvent, cx| {
                if let SliderEvent::Change(value) = ev {
                    this.change(VoiceChange::Gain(value.start() / PERCENT_MAX), cx);
                }
            }),
            cx.subscribe(
                &controls.noise,
                |this, _, ev: &SelectEvent<SearchableVec<NoiseChoice>>, cx| {
                    if let SelectEvent::Confirm(Some(choice)) = ev {
                        this.change(VoiceChange::Noise(*choice), cx);
                    }
                },
            ),
            cx.subscribe(
                &controls.compressor,
                |this, _, ev: &SelectEvent<SearchableVec<CompressorChoice>>, cx| {
                    if let SelectEvent::Confirm(Some(choice)) = ev {
                        this.change(VoiceChange::Compressor(*choice), cx);
                    }
                },
            ),
            cx.observe_in(&lobbies, window, |this, _, window, cx| {
                this.refresh(window, cx)
            }),
        ];
        if let Some(session) = &session {
            let topic = session.read(cx).members_topic();
            subscriptions.push(cx.observe(&topic, |this, _, cx| this.sync_test(cx)));
        }
        let watching = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(STATUS_POLL).await;
                let polled =
                    crate::in_window::update(&this, cx, |v, window, cx| v.status_frame(window, cx));
                if polled.is_none() {
                    return;
                }
            }
        });
        let fake = (devices == VoiceDevices::Fake).then(|| MicMeter::new(FAKE_RATE, level.clone()));
        let gate_visibility = devices == VoiceDevices::System;
        let meter = cx.new(|cx| MicMeterView::new(level.clone(), fake, gate_visibility, cx));
        let volume = match devices {
            VoiceDevices::System => MicVolume::start(),
            // Fake media's microphone is no device, so it gets a volume that touches none.
            VoiceDevices::Fake => MicVolume::fake(FAKE_GAIN),
        };
        // Where the volume is never read, the first frame says so: no slider that waits.
        let gain_shown = if cfg!(windows) {
            MicGain::Reading
        } else {
            volume.read()
        };
        let mut view = Self {
            lobbies,
            devices,
            session,
            level,
            watch,
            list,
            input,
            output,
            controls,
            meter,
            test: None,
            volume,
            monitor,
            gain_shown,
            failure: None,
            in_call: false,
            _watching: watching,
            _subscriptions: subscriptions,
        };
        view.refresh(window, cx);
        view.sync_test(cx);
        view
    }

    fn select(&self, kind: DeviceKind) -> &Entity<SelectState<Items>> {
        match kind {
            DeviceKind::Input => &self.input,
            DeviceKind::Output => &self.output,
        }
    }

    /// The lines of a select and the one shown, for the automation model.
    #[cfg(feature = "automation")]
    pub fn dump(&self, cx: &App) -> serde_json::Value {
        let settings = self.lobbies.read(cx).settings();
        let shown = self.meter.read(cx).reading();
        let side = |kind: DeviceKind| {
            let chosen = self.chosen(kind, cx);
            serde_json::json!({
                "lines": options(self.endpoints(kind), &chosen)
                    .iter()
                    .map(|o| o.label.to_string())
                    .collect::<Vec<_>>(),
                "shown": self.select(kind).read(cx).selected_value().cloned().map(|c| format!("{c:?}")),
            })
        };
        serde_json::json!({
            "input": side(DeviceKind::Input),
            "output": side(DeviceKind::Output),
            "noise_suppression": {
                "on": settings.noise_suppression.on,
                "engine": settings.noise_suppression.engine.label(),
            },
            "echo_cancellation": settings.echo_cancellation,
            "compressor": {
                "on": settings.compressor.on,
                "amount": settings.compressor.amount.get(),
            },
            "gain": match &self.gain_shown {
                MicGain::Level(level) => serde_json::json!((level.clamp(0., 1.) * PERCENT_MAX).round() as u8),
                other => serde_json::json!(format!("{other:?}")),
            },
            "monitor": self.monitor.is_on(),
            "sounds": settings.sounds,
            "meter": super::mic_meter::lit_segments(shown.level_db),
            "mic_quality": format!("{:?}", shown.quality),
            "failure": self.failure.as_ref().map(ToString::to_string),
            "in_call": self.in_call,
            "listening": self.test.as_ref().map(|(listening, _)| format!("{listening:?}")),
        })
    }

    fn chosen(&self, kind: DeviceKind, cx: &App) -> DeviceChoice {
        let settings = self.lobbies.read(cx).settings();
        match kind {
            DeviceKind::Input => settings.input_device.clone(),
            DeviceKind::Output => settings.output_device.clone(),
        }
    }

    fn endpoints(&self, kind: DeviceKind) -> &Endpoints {
        self.list.as_ref().map_or(&NOT_READ, |list| list.of(kind))
    }

    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for kind in [DeviceKind::Input, DeviceKind::Output] {
            let chosen = self.chosen(kind, cx);
            show_devices(self.select(kind), self.endpoints(kind), &chosen, window, cx);
        }
        let (noise, compressor) = {
            let s = self.lobbies.read(cx).settings();
            (
                NoiseChoice::of(s.noise_suppression),
                CompressorChoice::of(s.compressor),
            )
        };
        show_choice(&self.controls.noise, noise, window, cx);
        show_choice(&self.controls.compressor, compressor, window, cx);
        if let Some(list) = &self.list {
            let mic = self.chosen(DeviceKind::Input, cx);
            self.volume.follow(&mic, &list.inputs);
        }
        cx.notify();
    }

    fn picked(
        &mut self,
        kind: DeviceKind,
        ev: &SelectEvent<Items>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let SelectEvent::Confirm(Some(choice)) = ev else {
            return;
        };
        self.choose(kind, choice.clone(), cx);
    }

    /// Writes the choice; the call that is on moves to it, and so does the page's test.
    pub fn choose(&mut self, kind: DeviceKind, choice: DeviceChoice, cx: &mut Context<Self>) {
        if let Some(session) = &self.session {
            let choose = Intent::ChooseDevice {
                kind,
                choice: choice.clone(),
            };
            session.update(cx, |s, cx| s.dispatch(choose, cx));
        }
        self.lobbies.update(cx, |l, cx| {
            l.update_settings(
                |s| match kind {
                    DeviceKind::Input => s.input_device = choice,
                    DeviceKind::Output => s.output_device = choice,
                },
                cx,
            )
        });
        if kind == DeviceKind::Input || self.monitoring_alone() {
            self.test = None;
            self.sync_test(cx);
        }
    }

    fn monitoring_alone(&self) -> bool {
        matches!(self.test, Some((Listening::Monitor, _)))
    }

    fn call_is_on(&self, cx: &App) -> bool {
        self.session
            .as_ref()
            .and_then(|s| s.read(cx).state())
            .is_some_and(|s| s.voice.phase != VoicePhase::Idle)
    }

    /// While the page is open and no call has the microphone open, the page opens it: for Monitor
    /// while it is on, else for the meter. A call that starts takes it over, and hands it back
    /// when it ends.
    fn sync_test(&mut self, cx: &mut Context<Self>) {
        self.in_call = self.call_is_on(cx);
        let wanted = if self.in_call {
            None
        } else if self.monitor.is_on() {
            Some(Listening::Monitor)
        } else {
            (self.devices != VoiceDevices::Fake).then_some(Listening::Meter)
        };
        if self.test.as_ref().map(|(listening, _)| *listening) != wanted {
            // The last one is told to stop before the next one starts.
            self.test = None;
            self.test = wanted.map(|listening| (listening, self.listen(listening, cx)));
        }
        cx.notify();
    }

    fn listen(&self, listening: Listening, cx: &mut App) -> MicTest {
        match listening {
            Listening::Meter => {
                let mic = self.chosen(DeviceKind::Input, cx);
                MicTest::start(
                    DeviceSetup::new(mic, self.devices.source()),
                    self.level.clone(),
                )
            }
            Listening::Monitor => {
                let VoiceShared { dsp, ptt, .. } = VoiceShared::of(cx);
                let media = self.devices.config(
                    self.lobbies.read(cx).settings(),
                    self.level.clone(),
                    dsp,
                    self.monitor.clone(),
                    ptt,
                );
                MicTest::monitored(media)
            }
        }
    }

    fn status_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.devices == VoiceDevices::System && !window.is_visible() {
            return;
        }
        if let Some(list) = self.watch.take() {
            self.list = Some(list);
            self.refresh(window, cx);
        }
        let failure = self.test.as_ref().and_then(|(_, test)| test.failure());
        let gain = self.volume.read();
        let failure_changed = failure != self.failure;
        let gain_changed = gain != self.gain_shown;
        if failure_changed || gain_changed {
            if failure_changed {
                self.failure = failure;
                let reason = self
                    .failure
                    .as_ref()
                    .map(|e| SharedString::from(e.to_string()));
                self.meter.update(cx, |m, cx| m.set_failure(reason, cx));
            }
            if gain_changed {
                if let MicGain::Level(level) = &gain {
                    // The slider stands where Windows says; it sends no change for this.
                    let percent = level * PERCENT_MAX;
                    self.controls
                        .gain
                        .update(cx, |slider, cx| slider.set_value(percent, window, cx));
                }
                self.gain_shown = gain;
            }
            cx.notify();
        }
    }

    /// Saved choices are written and heard from the call's next frame; Input level goes to
    /// Windows and Monitor to the call or the page's test, neither of them saved.
    fn change(&mut self, change: VoiceChange, cx: &mut Context<Self>) {
        match change {
            VoiceChange::Gain(level) => {
                self.volume.set(level);
                // Shown at once, so a held key steps on from the level asked, not the last read.
                self.gain_shown = MicGain::Level(level);
            }
            VoiceChange::Monitor(on) => {
                self.command_monitor(Some(on), cx);
            }
            VoiceChange::InputMode(mode) => self.save(|s| s.input_mode = mode, cx),
            VoiceChange::Echo(on) => {
                crate::commands::setting(crate::commands::Id::Echo, Some(on), &self.lobbies, cx)
            }
            VoiceChange::Noise(choice) => self.save(|s| choice.set(&mut s.noise_suppression), cx),
            VoiceChange::Compressor(choice) => self.save(|s| choice.set(&mut s.compressor), cx),
            VoiceChange::Sounds(on) => {
                crate::commands::setting(crate::commands::Id::Sounds, Some(on), &self.lobbies, cx)
            }
        }
        cx.notify();
    }

    fn save(&self, change: impl FnOnce(&mut Settings), cx: &mut App) {
        self.lobbies
            .update(cx, |l, cx| l.update_settings(change, cx));
    }
}

impl Drop for VoiceSettingsView {
    /// Monitor is a tool of the page: no call goes on playing the person to themselves once the
    /// page that turns it off is closed, or follows another Lobby.
    fn drop(&mut self) {
        self.monitor.set_on(false);
    }
}

pub fn device_select(
    endpoints: &Endpoints,
    chosen: &DeviceChoice,
    window: &mut Window,
    cx: &mut App,
) -> Entity<SelectState<Items>> {
    let select = cx.new(|cx| SelectState::new(Items::new(Vec::new()), None, window, cx));
    show_devices(&select, endpoints, chosen, window, cx);
    select
}

fn show_devices(
    select: &Entity<SelectState<Items>>,
    endpoints: &Endpoints,
    chosen: &DeviceChoice,
    window: &mut Window,
    cx: &mut App,
) {
    let lines = options(endpoints, chosen);
    select.update(cx, |select, cx| {
        select.set_items(Items::new(lines), window, cx);
        select.set_selected_value(chosen, window, cx);
    });
}

/// What a person changed in the section, past the device selects.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum VoiceChange {
    InputMode(InputMode),
    Echo(bool),
    Noise(NoiseChoice),
    Compressor(CompressorChoice),
    /// The microphone's Windows input level, from 0 to 1.
    Gain(f32),
    Monitor(bool),
    Sounds(bool),
}

type OnChange = Rc<dyn Fn(VoiceChange, &mut Window, &mut App)>;

enum MeterSlot {
    Static(Meter),
    Live {
        view: Entity<MicMeterView>,
        failure: Option<SharedString>,
    },
}

/// The section: the microphone, the speakers, the three clean-up steps, and the UI sounds.
#[derive(IntoElement)]
pub struct VoiceSection {
    input: Entity<SelectState<Items>>,
    output: Entity<SelectState<Items>>,
    controls: VoiceControls,
    meter: MeterSlot,
    input_mode: InputMode,
    echo: bool,
    sounds: bool,
    gain: MicGain,
    monitor: bool,
    on_change: OnChange,
}

impl VoiceSection {
    pub fn new(
        input: &Entity<SelectState<Items>>,
        output: &Entity<SelectState<Items>>,
        controls: &VoiceControls,
        meter: Meter,
        settings: &Settings,
        on_change: impl Fn(VoiceChange, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            input: input.clone(),
            output: output.clone(),
            controls: controls.clone(),
            meter: MeterSlot::Static(meter),
            input_mode: settings.input_mode,
            echo: settings.echo_cancellation,
            sounds: settings.sounds,
            gain: MicGain::Reading,
            monitor: false,
            on_change: Rc::new(on_change),
        }
    }

    /// Replaces the static meter snapshot with a live [`MicMeterView`] child entity so 30 Hz
    /// level ticks only repaint the meter bar.
    pub fn live_meter(
        mut self,
        view: &Entity<MicMeterView>,
        failure: Option<SharedString>,
    ) -> Self {
        self.meter = MeterSlot::Live {
            view: view.clone(),
            failure,
        };
        self
    }

    /// What the microphone's volume row shows: its Windows input level.
    pub fn gain(mut self, gain: MicGain) -> Self {
        self.gain = gain;
        self
    }

    pub fn monitor(mut self, on: bool) -> Self {
        self.monitor = on;
        self
    }

    fn switch(
        &self,
        id: &'static str,
        label: &'static str,
        on: bool,
        change: fn(bool) -> VoiceChange,
    ) -> ui::Switch {
        let on_change = self.on_change.clone();
        ui::Switch::new(id)
            .checked(on)
            .accessibility_label(label)
            .on_change(move |on, window, cx| on_change(change(on), window, cx))
    }

    /// The live meter and the toggle that plays it back, with the line that is kept under them
    /// for what is wrong.
    fn listening(&self, cx: &App) -> AnyElement {
        let on = self.monitor;
        let on_change = self.on_change.clone();
        let button = ui::Button::new("monitor")
            .debug_selector(|| "monitor".into())
            .size(ui::Size::Page)
            .variant(ui::Variant::Other)
            .selected(on);
        let (meter_el, hint_el) = match &self.meter {
            MeterSlot::Static(meter) => (
                MicMeterBar::new(meter.clone()).into_any_element(),
                mic_hint(meter, cx),
            ),
            MeterSlot::Live { view, failure } => (
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .child(view.clone())
                    .into_any_element(),
                failure
                    .as_ref()
                    .and_then(|why| mic_hint(&Meter::Failed(why.clone()), cx)),
            ),
        };
        div()
            .pt(u(4.))
            .pb(u(6.))
            .flex()
            .flex_col()
            .gap(u(LISTEN_HINT_GAP))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(u(LISTEN_GAP))
                    .child(meter_el)
                    .child(
                        button
                            .flex_shrink_0()
                            .label(copy::MONITOR)
                            .toggled(on)
                            .on_click(move |_, window, cx| {
                                on_change(VoiceChange::Monitor(!on), window, cx)
                            }),
                    ),
            )
            .children(hint_el)
            .into_any_element()
    }

    /// The microphone's volume: a slider with its percent, or why there is none.
    fn input_level(&self, cx: &App) -> AnyElement {
        let usable = match &self.gain {
            MicGain::Unavailable(why) => {
                return div()
                    .min_w_0()
                    .overflow_hidden()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(SharedString::from(why.to_string()))
                    .into_any_element();
            }
            MicGain::Level(_) => true,
            MicGain::Reading => false,
        };
        let percent = self.controls.gain.read(cx).value().start().round() as u16;
        div()
            .flex()
            .items_center()
            .gap(u(READOUT_GAP))
            .when(!usable, |d| d.opacity(SET_ASIDE))
            .child(
                div()
                    .id("input-level")
                    .w(u(SLIDER_W))
                    .child(
                        ui::Slider::new(&self.controls.gain)
                            .disabled(!usable)
                            .accessibility_label(copy::MIC_GAIN),
                    )
                    .test_support(),
            )
            .child(
                div()
                    .w(u(PERCENT_W))
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .text_sm()
                    .text_right()
                    .child(if usable {
                        format!("{percent}%")
                    } else {
                        String::new()
                    }),
            )
            .into_any_element()
    }

    /// The select of a clean-up step.
    fn choice_select<T>(
        &self,
        id: &'static str,
        label: &'static str,
        state: &Entity<Choices<T>>,
        cx: &App,
    ) -> AnyElement
    where
        T: SearchableListItem<Value = T> + PartialEq + Clone + 'static,
    {
        div()
            .w(u(CHOICE_W))
            .child(picker(state, id, label, cx))
            .into_any_element()
    }
}

/// A picker, at its row's full width.
pub fn picker<D>(
    state: &Entity<SelectState<D>>,
    id: &'static str,
    label: &'static str,
    cx: &App,
) -> impl IntoElement + use<D>
where
    D: SearchableListDelegate + 'static,
    <D::Item as SearchableListItem>::Value: PartialEq + Clone,
{
    div()
        .id(id)
        .w_full()
        .child(page_select(state, label, cx))
        .test_support()
}

impl RenderOnce for VoiceSection {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let on_input_mode = self.on_change.clone();
        let input_mode = ui::RadioSwitch::new("input-mode", self.input_mode)
            .accessibility_label("Input mode")
            .option(
                "input-mode-voice",
                InputMode::VoiceActivity.label(),
                InputMode::VoiceActivity,
            )
            .option(
                "input-mode-ptt",
                InputMode::PushToTalk.label(),
                InputMode::PushToTalk,
            )
            .on_change(move |mode, window, cx| {
                on_input_mode(VoiceChange::InputMode(mode), window, cx);
            });
        let noise = self.choice_select(
            "noise-suppression",
            copy::NOISE_SUPPRESSION,
            &self.controls.noise,
            cx,
        );
        let compressor = self.choice_select(
            "compressor",
            copy::COMPRESSOR,
            &self.controls.compressor,
            cx,
        );
        let mut microphone_rows = vec![
            picker(&self.input, "input-device", copy::DEVICE_INPUT, cx).into_any_element(),
            self.listening(cx),
        ];
        // Where the system's volume is not the app's to change there is no row, not a dead one.
        if self.gain != MicGain::Unavailable(GainUnavailable::Unsupported) {
            microphone_rows.push(row(copy::MIC_GAIN, self.input_level(cx), cx).into_any_element());
        }
        microphone_rows.push(row("Input mode", input_mode, cx).into_any_element());
        let microphone = group(copy::DEVICE_INPUT, microphone_rows, cx);
        let speakers = group(
            copy::DEVICE_OUTPUT,
            [picker(&self.output, "output-device", copy::DEVICE_OUTPUT, cx).into_any_element()],
            cx,
        );
        let sound = group(
            "Sound",
            [
                row(
                    copy::ECHO_CANCELLATION,
                    self.switch(
                        "echo-cancellation",
                        copy::ECHO_CANCELLATION,
                        self.echo,
                        VoiceChange::Echo,
                    ),
                    cx,
                )
                .into_any_element(),
                row(copy::NOISE_SUPPRESSION, noise, cx).into_any_element(),
                row(copy::COMPRESSOR, compressor, cx).into_any_element(),
            ],
            cx,
        );
        let sounds = row(
            copy::SOUNDS,
            self.switch("sounds", copy::SOUNDS, self.sounds, VoiceChange::Sounds),
            cx,
        );
        section(
            "Voice",
            div()
                .flex()
                .flex_col()
                .gap(u(GROUP_GAP))
                .child(microphone)
                .child(speakers)
                .child(sound)
                .child(sounds),
            cx,
        )
    }
}

impl Render for VoiceSettingsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let failure = self
            .failure
            .as_ref()
            .map(|e| SharedString::from(e.to_string()));
        let this = cx.entity().downgrade();
        let settings = self.lobbies.read(cx).settings();
        VoiceSection::new(
            &self.input,
            &self.output,
            &self.controls,
            Meter::Level(lobby_client::MicReading::SILENT),
            settings,
            move |change, _, cx| {
                let _ = this.update(cx, |v, cx| v.change(change, cx));
            },
        )
        .live_meter(&self.meter, failure)
        .gain(self.gain_shown.clone())
        .monitor(self.monitor.is_on())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lobby_client::{FakeDevices, NamedDevice};

    fn labels(lines: &[DeviceOption]) -> Vec<&str> {
        lines.iter().map(|l| l.label.as_ref()).collect()
    }

    #[test]
    fn the_select_lists_the_defaults_then_the_devices() {
        let list = FakeDevices::sample();
        let lines = options(&list.inputs, &DeviceChoice::SystemDefault);
        assert_eq!(
            labels(&lines),
            [
                "System default",
                "Communications default",
                "Built-in Microphone",
                "Headset Microphone"
            ]
        );
        let none = Endpoints::default();
        assert_eq!(
            labels(&options(&none, &DeviceChoice::SystemDefault)),
            ["System default"],
            "no communications default, no line for it"
        );
    }

    #[test]
    fn an_unplugged_choice_stays_in_the_select_with_its_name() {
        let gone = NamedDevice {
            id: "gone".into(),
            name: "Arctis 7".into(),
        };
        let lines = options(
            &FakeDevices::sample().outputs,
            &DeviceChoice::Named(gone.clone()),
        );
        let last = lines.last().unwrap();
        assert_eq!(last.label, "Arctis 7 (not connected)");
        assert_eq!(last.choice, DeviceChoice::Named(gone));
    }
}
