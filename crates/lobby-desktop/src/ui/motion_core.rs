//! Self-owned motion primitives: easings, analytic springs, timed transitions, non-interactive
//! exit ghosts ([`Leaving`]), and OS reduced-motion detection.
//!
//! All time-based drivers sample GPUI's executor clock (`cx.background_executor().now()`), so
//! animations advance deterministically in tests without sleeping on a real timer and snap
//! immediately to their targets under reduced motion.

#[cfg(not(target_os = "linux"))]
use std::sync::OnceLock;
#[cfg(target_os = "linux")]
use std::sync::atomic::{AtomicBool, Ordering};
use std::{
    f32::consts::TAU,
    fmt,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{App, ElementId, SpringConfig, SpringState, Window};

/// Default exit duration for non-interactive ghosts such as closing dialogs and toasts.
pub const LEAVING_DURATION: Duration = Duration::from_millis(120);

const DEFAULT_SPRING_PRECISION: f32 = 0.001;

/// Cubic ease-out: full speed at `t = 0`, decelerating to rest at `t = 1`.
pub fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// Quintic ease-out: sharper deceleration than [`ease_out_cubic`].
pub fn ease_out_quint(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(5)
}

/// Cubic ease-in-out: symmetric acceleration and deceleration around `t = 0.5`.
pub fn ease_in_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

/// Curve that maps normalized elapsed progress `0..=1` to an interpolation factor.
#[derive(Clone, Default)]
pub enum Easing {
    Linear,
    #[default]
    EaseOut,
    EaseInOut,
    EaseOutQuint,
    EaseOutCubic,
    EaseInOutCubic,
    Custom(Rc<dyn Fn(f32) -> f32>),
}

impl fmt::Debug for Easing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Linear => f.write_str("Linear"),
            Self::EaseOut => f.write_str("EaseOut"),
            Self::EaseInOut => f.write_str("EaseInOut"),
            Self::EaseOutQuint => f.write_str("EaseOutQuint"),
            Self::EaseOutCubic => f.write_str("EaseOutCubic"),
            Self::EaseInOutCubic => f.write_str("EaseInOutCubic"),
            Self::Custom(_) => f.write_str("Custom(..)"),
        }
    }
}

impl Easing {
    /// Evaluates the easing curve for `t`, clamping the input to `0.0..=1.0`.
    pub fn eval(&self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Self::Linear => t,
            Self::EaseOut | Self::EaseOutCubic => ease_out_cubic(t),
            Self::EaseInOut | Self::EaseInOutCubic => ease_in_out_cubic(t),
            Self::EaseOutQuint => ease_out_quint(t),
            Self::Custom(curve) => curve(t),
        }
    }
}

/// Physical parameters of a damped harmonic oscillator driven by [`spring`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spring {
    pub stiffness: f32,
    pub damping: f32,
    pub mass: f32,
    pub precision: f32,
    pub travel: bool,
}

impl Spring {
    /// Creates a unit-mass spring with the given stiffness and viscous damping coefficient.
    pub const fn new(stiffness: f32, damping: f32) -> Self {
        Self {
            stiffness,
            damping,
            mass: 1.0,
            precision: DEFAULT_SPRING_PRECISION,
            travel: true,
        }
    }

    /// Creates a critically damped unit-mass spring whose undamped period is `response`.
    pub fn from_response(response: Duration) -> Self {
        if response.is_zero() {
            return Self::snappy().with_travel(false);
        }
        let omega = TAU / response.as_secs_f32();
        Self::new(omega * omega, 2.0 * omega)
    }

    /// Critically damped crisp spring for small marks and press releases (~140 ms).
    pub const fn snappy() -> Self {
        Self::new(500.0, 44.72)
    }

    /// Critically damped softer spring for larger surfaces (~235 ms).
    pub const fn gentle() -> Self {
        Self::new(180.0, 26.83)
    }

    /// Critically damped control spring for toggles, rings and focus marks (~165 ms).
    pub const fn control() -> Self {
        Self::new(360.0, 37.95)
    }

    /// Sets the moving mass (must be finite and positive to animate).
    pub const fn mass(mut self, mass: f32) -> Self {
        self.mass = mass;
        self
    }

    /// Sets the settling tolerance in the target's own units.
    pub const fn precision(mut self, precision: f32) -> Self {
        self.precision = precision;
        self
    }

    /// Sets whether the spring animates or adopts its target immediately.
    pub const fn with_travel(mut self, travel: bool) -> Self {
        self.travel = travel;
        self
    }

    fn is_valid(&self) -> bool {
        self.stiffness.is_finite()
            && self.stiffness > 0.0
            && self.damping.is_finite()
            && self.damping >= 0.0
            && self.mass.is_finite()
            && self.mass > 0.0
            && self.precision.is_finite()
            && self.precision > 0.0
    }

    fn physics(&self) -> SpringConfig {
        SpringConfig::new(self.stiffness, self.damping, self.mass)
    }

    /// Advances `state` toward `target` over `dt` seconds using GPUI's analytic integrator.
    pub fn step(&self, state: SpringState, target: f32, dt: f32) -> SpringState {
        if !self.travel || !self.is_valid() {
            return SpringState {
                position: target,
                velocity: 0.0,
            };
        }
        if !dt.is_finite() || dt <= 0.0 {
            return state;
        }
        self.physics().step(state, target, dt)
    }

    /// Returns whether `state` has settled within `precision` of `target`.
    pub fn is_settled(&self, state: SpringState, target: f32) -> bool {
        if !self.travel || !self.is_valid() {
            return true;
        }
        self.physics().is_settled(state, target, self.precision)
    }
}

struct SpringDriver {
    state: SpringState,
    target: f32,
    last_frame: Instant,
    settled: bool,
}

/// Animates a scalar toward `target` on a damped spring keyed by `id` in element state.
///
/// Requests animation frames only while unsettled, and snaps immediately to `target` when
/// [`reduced_motion`] is active or `config.travel` is `false`.
pub fn spring(
    id: impl Into<ElementId>,
    target: f32,
    config: Spring,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    let now = cx.background_executor().now();
    let reduce = reduced_motion(cx);
    let key: ElementId = (id.into(), "ui-motion-spring").into();
    let driver = window.use_keyed_state(key, cx, |_, _| SpringDriver {
        state: SpringState {
            position: target,
            velocity: 0.0,
        },
        target,
        last_frame: now,
        settled: true,
    });

    let (value, request_frame) = driver.update(cx, |driver, _| {
        if reduce || !config.travel || !config.is_valid() {
            driver.state = SpringState {
                position: target,
                velocity: 0.0,
            };
            driver.target = target;
            driver.last_frame = now;
            driver.settled = true;
            return (target, false);
        }

        let target_changed = (target - driver.target).abs() > f32::EPSILON;
        if target_changed {
            driver.target = target;
            if driver.settled {
                // Idle time before a new target must not leap the spring forward on frame 0.
                driver.last_frame = now;
                driver.settled = false;
            }
        }

        if driver.settled {
            return (driver.state.position, false);
        }

        let dt = now
            .saturating_duration_since(driver.last_frame)
            .as_secs_f32();
        driver.state = config.step(driver.state, target, dt);
        driver.last_frame = now;

        if config.is_settled(driver.state, target) {
            driver.state = SpringState {
                position: target,
                velocity: 0.0,
            };
            driver.settled = true;
            (target, false)
        } else {
            (driver.state.position, true)
        }
    });

    if request_frame {
        window.request_animation_frame();
    }
    value
}

/// Timed interpolation policy driven by [`transition`].
#[derive(Clone, Debug)]
pub struct Transition {
    pub duration: Duration,
    pub easing: Easing,
}

impl Transition {
    /// Creates a transition over `duration` with [`Easing::EaseOut`].
    pub fn new(duration: Duration) -> Self {
        Self {
            duration,
            easing: Easing::EaseOut,
        }
    }

    /// Replaces the easing curve.
    pub fn easing(mut self, easing: Easing) -> Self {
        self.easing = easing;
        self
    }

    /// Replaces the easing curve with a custom function.
    pub fn ease(mut self, f: impl Fn(f32) -> f32 + 'static) -> Self {
        self.easing = Easing::Custom(Rc::new(f));
        self
    }

    /// Evaluates the transition curve at `elapsed` since it started.
    pub fn sample(&self, elapsed: Duration) -> f32 {
        if self.duration.is_zero() || elapsed >= self.duration {
            return 1.0;
        }
        let progress = elapsed.as_secs_f32() / self.duration.as_secs_f32();
        self.easing.eval(progress)
    }
}

struct TransitionDriver {
    from: f32,
    current: f32,
    target: f32,
    started_at: Instant,
    duration: Duration,
    active: bool,
}

/// Smoothly interpolates a scalar toward `target` over `config.duration`, keyed by `id`.
///
/// Requests animation frames only while running, and snaps immediately to `target` when
/// [`reduced_motion`] is active or `config.duration` is zero.
pub fn transition(
    id: impl Into<ElementId>,
    target: f32,
    config: Transition,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    let now = cx.background_executor().now();
    let reduce = reduced_motion(cx);
    let key: ElementId = (id.into(), "ui-motion-transition").into();
    let driver = window.use_keyed_state(key, cx, |_, _| TransitionDriver {
        from: target,
        current: target,
        target,
        started_at: now,
        duration: config.duration,
        active: false,
    });

    let (value, request_frame) = driver.update(cx, |driver, _| {
        if reduce || config.duration.is_zero() {
            driver.from = target;
            driver.current = target;
            driver.target = target;
            driver.started_at = now;
            driver.duration = config.duration;
            driver.active = false;
            return (target, false);
        }

        if driver.active {
            let elapsed = now.saturating_duration_since(driver.started_at);
            if elapsed >= driver.duration {
                driver.current = driver.target;
                driver.active = false;
            } else {
                let raw = elapsed.as_secs_f32() / driver.duration.as_secs_f32();
                let eased = config.easing.eval(raw);
                driver.current = driver.from + (driver.target - driver.from) * eased;
            }
        }

        if (target - driver.target).abs() > f32::EPSILON {
            driver.from = driver.current;
            driver.target = target;
            driver.started_at = now;
            driver.duration = config.duration;
            driver.active = true;
        }

        (driver.current, driver.active)
    });

    if request_frame {
        window.request_animation_frame();
    }
    value
}

/// Non-interactive exit ghost for dismissed overlays such as dialogs and toasts.
///
/// Holds the dismissed snapshot and start time for [`LEAVING_DURATION`] (120 ms) so the real
/// interactive state and focus trap can close immediately while a faded ghost exits visually.
#[derive(Clone, Debug)]
pub struct Leaving<T> {
    value: T,
    started_at: Instant,
    duration: Duration,
    reduced_motion: bool,
}

impl<T> Leaving<T> {
    /// Starts an exit ghost at `started_at` using [`LEAVING_DURATION`].
    pub fn new(value: T, started_at: Instant) -> Self {
        Self {
            value,
            started_at,
            duration: LEAVING_DURATION,
            reduced_motion: false,
        }
    }

    /// Starts an exit ghost using GPUI's executor clock, or returns `None` immediately when
    /// [`reduced_motion`] is active so no ghost is retained.
    pub fn start(value: T, cx: &App) -> Option<Self> {
        if reduced_motion(cx) {
            return None;
        }
        Some(Self::new(value, cx.background_executor().now()))
    }

    /// Overrides the ghost's exit duration.
    pub fn with_duration(mut self, duration: Duration) -> Self {
        self.duration = duration;
        self
    }

    /// Marks whether reduced motion is active for this ghost.
    pub fn with_reduced_motion(mut self, reduced: bool) -> Self {
        self.reduced_motion = reduced;
        self
    }

    /// Borrows the captured snapshot value.
    pub fn value(&self) -> &T {
        &self.value
    }

    /// Consumes the ghost and returns its captured value.
    pub fn into_value(self) -> T {
        self.value
    }

    /// Returns when this exit ghost started.
    pub fn started_at(&self) -> Instant {
        self.started_at
    }

    /// Returns the total duration of this exit ghost.
    pub fn duration(&self) -> Duration {
        self.duration
    }

    /// Returns exit progress in `0.0..1.0` while active, or `None` once elapsed or when reduced
    /// motion is enabled.
    pub fn progress(&self, now: Instant) -> Option<f32> {
        self.progress_in(now, self.reduced_motion)
    }

    /// Same as [`Self::progress`], also honoring a live `reduced_motion` flag.
    pub fn progress_in(&self, now: Instant, reduced_motion: bool) -> Option<f32> {
        if self.reduced_motion || reduced_motion || self.duration.is_zero() {
            return None;
        }
        let elapsed = now.saturating_duration_since(self.started_at);
        if elapsed >= self.duration {
            return None;
        }
        Some(elapsed.as_secs_f32() / self.duration.as_secs_f32())
    }

    /// Remaining fade opacity (`1.0` down to `0.0` with [`ease_out_cubic`]), or `None` once done.
    pub fn opacity(&self, now: Instant) -> Option<f32> {
        self.progress(now).map(|p| 1.0 - ease_out_cubic(p))
    }

    /// Returns `true` once the ghost has elapsed or reduced motion clears it.
    pub fn is_done(&self, now: Instant) -> bool {
        self.progress(now).is_none()
    }
}

/// Probes the operating system's reduced-motion setting.
///
/// Returns `true` when the OS requests reduced or disabled UI animations, and `false` otherwise or
/// when the setting cannot be queried.
pub fn os_reduced_motion() -> bool {
    platform::os_reduced_motion()
}

#[cfg(target_os = "linux")]
static OS_REDUCED_MOTION: AtomicBool = AtomicBool::new(false);
#[cfg(target_os = "linux")]
static OS_PROBE_STARTED: AtomicBool = AtomicBool::new(false);

/// Starts the one-shot background OS reduced-motion probe on platforms where querying the OS
/// setting may block (Linux D-Bus portal). Safe to call multiple times.
pub fn start_os_probe(cx: &mut App) {
    #[cfg(target_os = "linux")]
    {
        if is_test_scheduler(cx) || OS_PROBE_STARTED.swap(true, Ordering::Relaxed) {
            return;
        }
        cx.spawn(async move |cx| {
            let reduced = cx
                .background_executor()
                .spawn(async { os_reduced_motion() })
                .await;
            OS_REDUCED_MOTION.store(reduced, Ordering::Relaxed);
            if reduced {
                let _ = cx.update(|cx| {
                    for handle in cx.windows() {
                        let _ = handle.update(cx, |_, window, _| window.refresh());
                    }
                });
            }
        })
        .detach();
    }
    #[cfg(not(target_os = "linux"))]
    let _ = cx;
}

fn cached_os_reduced_motion(cx: &App) -> bool {
    #[cfg(target_os = "linux")]
    {
        if !OS_PROBE_STARTED.swap(true, Ordering::Relaxed) {
            cx.background_executor()
                .spawn(async {
                    OS_REDUCED_MOTION.store(os_reduced_motion(), Ordering::Relaxed);
                })
                .detach();
        }
        OS_REDUCED_MOTION.load(Ordering::Relaxed)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = cx;
        static CACHED: OnceLock<bool> = OnceLock::new();
        *CACHED.get_or_init(os_reduced_motion)
    }
}

fn is_test_scheduler(cx: &App) -> bool {
    cx.background_executor()
        .scheduler_executor()
        .scheduler()
        .as_test()
        .is_some()
}

/// Returns whether motion should be reduced for `cx`.
///
/// Under GPUI's deterministic test scheduler this reads `cx.reduce_motion()` directly so tests are
/// independent of the host machine's OS animation setting. Outside tests it combines
/// `cx.reduce_motion()` with the cached [`os_reduced_motion`] probe.
pub fn reduced_motion(cx: &App) -> bool {
    if is_test_scheduler(cx) {
        cx.reduce_motion()
    } else {
        cx.reduce_motion() || cached_os_reduced_motion(cx)
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use windows::{
        Win32::UI::WindowsAndMessaging::{
            SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
        },
        core::BOOL,
    };

    pub(super) fn os_reduced_motion() -> bool {
        let mut animations_enabled = BOOL(1);
        // SAFETY: `SPI_GETCLIENTAREAANIMATION` writes one `BOOL` to `pvParam` and ignores
        // `uiParam`; `animations_enabled` is valid and aligned for the duration of the call.
        #[allow(unsafe_code)]
        let ok = unsafe {
            SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                Some((&mut animations_enabled as *mut BOOL).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
        }
        .is_ok();
        ok && !animations_enabled.as_bool()
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::time::Duration;

    use zbus::{Connection, OwnedVariant, block_on, connection::Builder};

    const PORTAL_DEST: &str = "org.freedesktop.portal.Desktop";
    const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
    const PORTAL_SETTINGS: &str = "org.freedesktop.portal.Settings";
    const PROBE_TIMEOUT: Duration = Duration::from_millis(500);

    pub(super) fn os_reduced_motion() -> bool {
        block_on(query_portal()).unwrap_or(false)
    }

    async fn query_portal() -> Option<bool> {
        let conn = Builder::session()
            .method_timeout(PROBE_TIMEOUT)
            .build()
            .await
            .ok()?;

        if let Some(value) = read_setting(&conn, "org.freedesktop.appearance", "reduced-motion")
            .await
            .and_then(unwrap_u32)
        {
            // XDG portal: 0 = no preference, 1 = reduced motion.
            return Some(value == 1);
        }

        if let Some(enabled) =
            read_setting(&conn, "org.gnome.desktop.interface", "enable-animations")
                .await
                .and_then(unwrap_bool)
        {
            return Some(!enabled);
        }

        None
    }

    async fn read_setting(conn: &Connection, namespace: &str, key: &str) -> Option<OwnedVariant> {
        if let Ok(reply) = conn
            .call_method(
                Some(PORTAL_DEST),
                PORTAL_PATH,
                Some(PORTAL_SETTINGS),
                "ReadOne",
                &(namespace, key),
            )
            .await
            && let Ok(value) = reply.body().deserialize::<OwnedVariant>()
        {
            return Some(value);
        }

        let reply = conn
            .call_method(
                Some(PORTAL_DEST),
                PORTAL_PATH,
                Some(PORTAL_SETTINGS),
                "Read",
                &(namespace, key),
            )
            .await
            .ok()?;
        reply.body().deserialize::<OwnedVariant>().ok()
    }

    fn unwrap_u32(variant: OwnedVariant) -> Option<u32> {
        if let Ok(v) = u32::try_from(&variant) {
            return Some(v);
        }
        // Portal Settings `Read` (v1) wraps the inner value in a nested variant.
        if let Ok(inner) = OwnedVariant::try_from(&*variant) {
            return u32::try_from(inner).ok();
        }
        None
    }

    fn unwrap_bool(variant: OwnedVariant) -> Option<bool> {
        if let Ok(v) = bool::try_from(&variant) {
            return Some(v);
        }
        if let Ok(inner) = OwnedVariant::try_from(&*variant) {
            return bool::try_from(inner).ok();
        }
        None
    }
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
mod platform {
    pub(super) fn os_reduced_motion() -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use std::{
        cell::Cell,
        rc::Rc,
        time::{Duration, Instant},
    };

    use gpui::{
        Context, IntoElement, Render, SpringState, TestAppContext, VisualTestContext, Window, div,
    };

    use super::{
        Easing, LEAVING_DURATION, Leaving, Spring, Transition, ease_in_out_cubic, ease_out_cubic,
        ease_out_quint, spring, transition,
    };

    #[test]
    fn spring_converges_and_settles_to_target() {
        for preset in [
            Spring::snappy(),
            Spring::gentle(),
            Spring::control(),
            Spring::from_response(Duration::from_millis(126)),
        ] {
            let mut state = SpringState {
                position: 0.0,
                velocity: 0.0,
            };
            let target = 1.0;
            let mut settled = false;
            for _ in 0..240 {
                state = preset.step(state, target, 1.0 / 60.0);
                if preset.is_settled(state, target) {
                    settled = true;
                    break;
                }
            }
            assert!(settled, "spring did not settle: {preset:?}");
            assert!((state.position - target).abs() <= preset.precision);
        }

        // Disabled travel adopts the target on the first step.
        let snapped = Spring::snappy().with_travel(false).step(
            SpringState {
                position: 0.0,
                velocity: 5.0,
            },
            1.0,
            0.016,
        );
        assert_eq!(snapped.position, 1.0);
        assert_eq!(snapped.velocity, 0.0);
    }

    #[test]
    fn transition_eases_and_clamps() {
        for easing in [
            Easing::Linear,
            Easing::EaseOut,
            Easing::EaseInOut,
            Easing::EaseOutQuint,
            Easing::EaseOutCubic,
            Easing::EaseInOutCubic,
            Easing::Custom(Rc::new(|t| t * t)),
        ] {
            assert_eq!(easing.eval(-1.0), 0.0, "{easing:?}");
            assert_eq!(easing.eval(0.0), 0.0, "{easing:?}");
            assert_eq!(easing.eval(1.0), 1.0, "{easing:?}");
            assert_eq!(easing.eval(2.5), 1.0, "{easing:?}");
        }

        assert!(ease_out_cubic(0.5) > 0.5);
        assert!(ease_out_quint(0.5) > ease_out_cubic(0.5));
        assert!((ease_in_out_cubic(0.5) - 0.5).abs() < 1e-6);

        let trans = Transition::new(Duration::from_millis(200)).easing(Easing::Linear);
        assert_eq!(trans.sample(Duration::ZERO), 0.0);
        assert!((trans.sample(Duration::from_millis(100)) - 0.5).abs() < 1e-6);
        assert_eq!(trans.sample(Duration::from_millis(200)), 1.0);
        assert_eq!(trans.sample(Duration::from_millis(500)), 1.0);

        let instant = Transition::new(Duration::ZERO);
        assert_eq!(instant.sample(Duration::ZERO), 1.0);
    }

    #[test]
    fn leaving_completes_after_120ms_and_clears_under_reduced_motion() {
        assert_eq!(LEAVING_DURATION, Duration::from_millis(120));
        let start = Instant::now();
        let ghost = Leaving::new("dialog", start);

        assert_eq!(*ghost.value(), "dialog");
        assert_eq!(ghost.progress(start), Some(0.0));
        assert_eq!(ghost.opacity(start), Some(1.0));

        let mid = ghost.progress(start + Duration::from_millis(60)).unwrap();
        assert!((mid - 0.5).abs() < 1e-5);
        assert!(!ghost.is_done(start + Duration::from_millis(119)));

        assert_eq!(ghost.progress(start + LEAVING_DURATION), None);
        assert_eq!(ghost.opacity(start + LEAVING_DURATION), None);
        assert!(ghost.is_done(start + Duration::from_millis(200)));

        // Live reduced-motion override clears the ghost immediately.
        assert_eq!(ghost.progress_in(start, true), None);

        let reduced = Leaving::new("toast", start).with_reduced_motion(true);
        assert_eq!(reduced.progress(start), None);
        assert!(reduced.is_done(start));
    }

    fn draw_frame(window: &mut VisualTestContext) {
        window.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
    }

    struct MotionProbe {
        target: f32,
        mode: ProbeMode,
        last_value: Rc<Cell<f32>>,
    }

    enum ProbeMode {
        Spring(Spring),
        Transition(Transition),
    }

    impl Render for MotionProbe {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let value = match &self.mode {
                ProbeMode::Spring(cfg) => spring("probe-spring", self.target, *cfg, window, cx),
                ProbeMode::Transition(cfg) => {
                    transition("probe-transition", self.target, cfg.clone(), window, cx)
                }
            };
            self.last_value.set(value);
            div()
        }
    }

    #[gpui::test]
    fn spring_animates_and_snaps_under_reduced_motion(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(false));
        let last = Rc::new(Cell::new(-1.0));
        let (view, window) = cx.add_window_view({
            let last = last.clone();
            move |_, _| MotionProbe {
                target: 0.0,
                mode: ProbeMode::Spring(Spring::snappy()),
                last_value: last,
            }
        });

        draw_frame(window);
        assert_eq!(last.get(), 0.0, "initial render rests at starting target");

        // Waiting while settled must not cause the next target change to jump immediately.
        window.executor().advance_clock(Duration::from_secs(5));
        view.update(window, |probe, _| probe.target = 1.0);
        draw_frame(window);
        assert_eq!(last.get(), 0.0, "target change starts smoothly from rest");

        window.executor().advance_clock(Duration::from_millis(50));
        draw_frame(window);
        let mid = last.get();
        assert!(
            mid > 0.0 && mid < 1.0,
            "expected intermediate spring value, got {mid}"
        );

        window.executor().advance_clock(Duration::from_millis(600));
        draw_frame(window);
        assert_eq!(last.get(), 1.0, "spring settles exactly on target");

        // Under reduced motion a target flip snaps on the same frame.
        window.update(|_, cx| cx.set_reduce_motion(true));
        view.update(window, |probe, _| probe.target = 0.0);
        draw_frame(window);
        assert_eq!(last.get(), 0.0, "reduced motion snaps spring immediately");
    }

    #[gpui::test]
    fn transition_animates_and_snaps_under_reduced_motion(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(false));
        let last = Rc::new(Cell::new(-1.0));
        let (view, window) = cx.add_window_view({
            let last = last.clone();
            move |_, _| MotionProbe {
                target: 0.0,
                mode: ProbeMode::Transition(
                    Transition::new(Duration::from_millis(200)).easing(Easing::Linear),
                ),
                last_value: last,
            }
        });

        draw_frame(window);
        assert_eq!(last.get(), 0.0);

        view.update(window, |probe, _| probe.target = 1.0);
        draw_frame(window);
        assert_eq!(last.get(), 0.0);

        window.executor().advance_clock(Duration::from_millis(100));
        draw_frame(window);
        assert!(
            (last.get() - 0.5).abs() < 1e-4,
            "expected halfway transition value, got {}",
            last.get()
        );

        // Mid-flight reversal starts from the current value without jumping.
        view.update(window, |probe, _| probe.target = 0.0);
        draw_frame(window);
        assert!(
            (last.get() - 0.5).abs() < 1e-4,
            "reversal should begin at current position, got {}",
            last.get()
        );

        window.executor().advance_clock(Duration::from_millis(200));
        draw_frame(window);
        assert_eq!(last.get(), 0.0, "transition finishes cleanly at target");

        // Under reduced motion a target flip snaps on the same frame.
        window.update(|_, cx| cx.set_reduce_motion(true));
        view.update(window, |probe, _| probe.target = 1.0);
        draw_frame(window);
        assert_eq!(
            last.get(),
            1.0,
            "reduced motion snaps transition immediately"
        );
    }

    #[gpui::test]
    fn leaving_start_skips_ghost_under_reduced_motion(cx: &mut TestAppContext) {
        cx.update(|cx| {
            cx.set_reduce_motion(false);
            let ghost = Leaving::start("modal", cx).expect("ghost created when motion allowed");
            assert_eq!(*ghost.value(), "modal");

            cx.set_reduce_motion(true);
            assert!(
                Leaving::start("modal", cx).is_none(),
                "no ghost retained when reduced motion is enabled"
            );
        });
    }
}
