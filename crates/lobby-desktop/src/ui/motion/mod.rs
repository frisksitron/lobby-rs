//! Lobby's motion primitives: easings, analytic springs, timed transitions, non-interactive exit
//! ghosts ([`Leaving`]), pop-in [`Reveal`], and OS reduced-motion detection.
//!
//! All time-based drivers sample GPUI's executor clock (`cx.background_executor().now()`), so
//! animations advance deterministically in tests without sleeping on a real timer and snap
//! immediately to their targets under reduced motion.

mod os;

use std::{
    f32::consts::TAU,
    fmt,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    App, Background, ElementId, Hsla, InteractiveElement as _, ParentElement, Pixels, Point,
    SpringConfig, SpringState, Styled, Window, div, point,
};

use super::theme::Colorize as _;
use crate::scale::u;

pub use os::{os_reduced_motion, reduced_motion, start_os_probe};

/// Default exit duration for non-interactive ghosts such as closing dialogs and toasts.
pub const LEAVING_DURATION: Duration = Duration::from_millis(120);

const DEFAULT_SPRING_PRECISION: f32 = 0.001;

/// Colour, press release, small marks: 95% in ~95 ms (critically damped, response 126 ms). It
/// keeps its velocity when it turns, so a mark that comes and goes never jumps.
pub const QUICK: Spring = Spring::new(2486.673, 99.7331);
/// A new row's spring, which sets off gently: no one asked for the row.
const ARRIVE: Duration = Duration::from_millis(189);
/// How far a popup, a sheet or a new row travels as it comes in.
const RISE: f32 = 4.;
/// ω·t at which a critically damped spring has covered 99% of its way.
const SETTLED: f32 = 6.64;

/// Cubic ease-out: full speed at `t = 0`, decelerating to rest at `t = 1`.
pub fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// Alias for [`ease_out_cubic`].
pub use ease_out_cubic as ease_out;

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

/// The answer to the person's own toggle, such as a switch's thumb. A spring sets off at rest and
/// takes a frame or two to get going, which reads as a delay after the click.
pub fn respond() -> Transition {
    Transition::new(Duration::from_millis(160))
}

/// A popup or a sheet opening, matching dropdowns and tooltips.
fn appear() -> Transition {
    Transition::new(Duration::from_millis(150))
}

/// A popup or a sheet closing.
fn vanish() -> Transition {
    Transition::new(Duration::from_millis(100))
}

/// A value that is 1 while `on` and falls back to 0 on [`QUICK`]: a press shows at once and
/// blends away.
pub fn snap_in(id: (ElementId, &'static str), on: bool, window: &mut Window, cx: &mut App) -> f32 {
    spring(
        id,
        if on { 1. } else { 0. },
        QUICK.with_travel(!on),
        window,
        cx,
    )
}

/// `from` blended `t` of the way to `to`. The ends are the colours themselves, untouched by the
/// trip through OKLab.
pub fn mix(from: Hsla, to: Hsla, t: f32) -> Hsla {
    if t <= 0. {
        from
    } else if t >= 1. {
        to
    } else {
        to.mix_oklab(from, t)
    }
}

/// [`mix`] for fills. A gradient does not blend: it takes over halfway.
pub fn mix_fill(from: Background, to: Background, t: f32) -> Background {
    match (from.as_solid(), to.as_solid()) {
        _ if t <= 0. => from,
        _ if t >= 1. => to,
        (Some(from), Some(to)) => mix(from, to, t).into(),
        _ if t < 0.5 => from,
        _ => to,
    }
}

/// A critically damped spring's way from 0 to 1, setting off at rest, when ω·t is `k`.
fn course(k: f32) -> f32 {
    1. - (1. + k) * (-k).exp()
}

/// How far a row of a virtual list has come in, `since` it arrived; `None` once it is there. A
/// row's spring state would die as it scrolls away, so its owner keeps the instant and this gives
/// the spring's course from it. The owner skips the arrival under reduced motion.
pub fn arrived(since: Duration) -> Option<f32> {
    let k = TAU * since.as_secs_f32() / ARRIVE.as_secs_f32();
    (k < SETTLED).then(|| course(k))
}

/// A row [`arrived`] `came` of the way: faded, and short of its place by what is left of [`RISE`].
pub fn arriving<E: Styled>(row: E, came: f32) -> E {
    shift(row.opacity(came), RISE * (1. - came), Side::Bottom)
}

/// Moves `element` `by` design pixels toward `from`, as a content offset.
fn shift<E: Styled>(element: E, by: f32, from: Side) -> E {
    if by <= 0. {
        return element;
    }
    match from {
        Side::Top => element.relative().top(u(-by)),
        Side::Bottom => element.relative().top(u(by)),
        Side::Left => element.relative().left(u(-by)),
        Side::Right => element.relative().left(u(by)),
    }
}

/// The side a surface comes in from: a popup's anchor, a sheet's window edge.
#[derive(Clone, Copy)]
pub enum Side {
    Top,
    Bottom,
    Left,
    Right,
}

/// How far a popup has come in. It opens fading in and moving [`RISE`] away from its anchor, and
/// closes on a fade where it stands, each at full speed from the first frame. It is drawn until
/// the fade ends.
#[derive(Clone, Copy)]
pub struct Reveal {
    open: bool,
    shown: f32,
    travel: f32,
}

impl Reveal {
    /// Call on every frame, open or not, from an element drawn on every frame: the springs live
    /// in its element state.
    pub fn new(id: impl Into<ElementId>, open: bool, window: &mut Window, cx: &mut App) -> Self {
        let id = id.into();
        let shown = Self::fade(id.clone(), open, window, cx);
        // Travel happens on the way in only: it rests at the end while the popup is drawn and
        // goes back to the start unseen.
        let drawn = open || shown > 0.;
        let (target, policy) = if drawn {
            (1_f32, appear())
        } else {
            (0., Transition::new(Duration::ZERO))
        };
        let travel = transition((id, "travel"), target, policy, window, cx);
        Self {
            open,
            shown,
            travel,
        }
    }

    /// [`Reveal::new`] for a sheet at a window's edge: it goes back the way it came, sliding out
    /// as it fades.
    pub fn sheet(id: impl Into<ElementId>, open: bool, window: &mut Window, cx: &mut App) -> Self {
        let shown = Self::fade(id.into(), open, window, cx);
        Self {
            open,
            shown,
            travel: shown,
        }
    }

    fn fade(id: ElementId, open: bool, window: &mut Window, cx: &mut App) -> f32 {
        let (target, policy) = if open {
            (1_f32, appear())
        } else {
            (0., vanish())
        };
        transition((id, "shown"), target, policy, window, cx)
    }

    pub fn is_drawn(self) -> bool {
        self.open || self.shown > 0.
    }

    pub fn is_closing(self) -> bool {
        !self.open && self.shown > 0.
    }

    /// How far it has faded in, for what fades with it, such as a backdrop.
    pub fn opacity(self) -> f32 {
        self.shown
    }

    /// How far [`Self::apply`] moves the surface from where it rests.
    pub fn offset(self, from: Side, window: &Window) -> Point<Pixels> {
        let by = self.travel_left();
        let at = |by: f32| u(by).to_pixels(window.rem_size());
        match from {
            Side::Top => point(Pixels::ZERO, at(-by)),
            Side::Bottom => point(Pixels::ZERO, at(by)),
            Side::Left => point(at(-by), Pixels::ZERO),
            Side::Right => point(at(by), Pixels::ZERO),
        }
    }

    fn travel_left(self) -> f32 {
        RISE * (1. - self.travel)
    }

    /// Moves and fades `surface`. Closing, it takes no input: a shield over it stops presses and
    /// the pointer, and lets nothing through to what lies under it.
    pub fn apply<E: Styled + ParentElement>(self, mut surface: E, from: Side) -> E {
        if self.shown < 1. {
            surface = surface.opacity(self.shown);
        }
        surface = shift(surface, self.travel_left(), from);
        if self.is_closing() {
            surface = surface.child(div().absolute().inset_0().occlude());
        }
        surface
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

    use super::*;

    fn draw_frame(window: &mut VisualTestContext) {
        window.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
    }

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
        assert_eq!(Transition::new(Duration::ZERO).sample(Duration::ZERO), 1.0);
    }

    #[test]
    fn leaving_completes_after_120ms_and_clears_under_reduced_motion() {
        assert_eq!(LEAVING_DURATION, Duration::from_millis(120));
        let start = Instant::now();
        let ghost = Leaving::new("dialog", start);

        assert_eq!(*ghost.value(), "dialog");
        assert_eq!(ghost.progress(start), Some(0.0));
        assert_eq!(ghost.opacity(start), Some(1.0));
        assert!((ghost.progress(start + Duration::from_millis(60)).unwrap() - 0.5).abs() < 1e-5);
        assert!(!ghost.is_done(start + Duration::from_millis(119)));
        assert_eq!(ghost.progress(start + LEAVING_DURATION), None);
        assert!(ghost.is_done(start + Duration::from_millis(200)));
        assert_eq!(ghost.progress_in(start, true), None);

        let reduced = Leaving::new("toast", start).with_reduced_motion(true);
        assert!(reduced.is_done(start));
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
        assert_eq!(last.get(), 0.0);

        window.executor().advance_clock(Duration::from_secs(5));
        view.update(window, |probe, _| probe.target = 1.0);
        draw_frame(window);
        assert_eq!(last.get(), 0.0);

        window.executor().advance_clock(Duration::from_millis(50));
        draw_frame(window);
        assert!(last.get() > 0.0 && last.get() < 1.0);

        window.executor().advance_clock(Duration::from_millis(600));
        draw_frame(window);
        assert_eq!(last.get(), 1.0);

        window.update(|_, cx| cx.set_reduce_motion(true));
        view.update(window, |probe, _| probe.target = 0.0);
        draw_frame(window);
        assert_eq!(last.get(), 0.0);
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
        assert!((last.get() - 0.5).abs() < 1e-4);

        view.update(window, |probe, _| probe.target = 0.0);
        draw_frame(window);
        assert!((last.get() - 0.5).abs() < 1e-4);

        window.executor().advance_clock(Duration::from_millis(200));
        draw_frame(window);
        assert_eq!(last.get(), 0.0);

        window.update(|_, cx| cx.set_reduce_motion(true));
        view.update(window, |probe, _| probe.target = 1.0);
        draw_frame(window);
        assert_eq!(last.get(), 1.0);
    }

    #[gpui::test]
    fn leaving_start_skips_ghost_under_reduced_motion(cx: &mut TestAppContext) {
        cx.update(|cx| {
            cx.set_reduce_motion(false);
            let ghost = Leaving::start("modal", cx).expect("ghost created when motion allowed");
            assert_eq!(*ghost.value(), "modal");

            cx.set_reduce_motion(true);
            assert!(Leaving::start("modal", cx).is_none());
        });
    }

    struct Popup {
        open: bool,
        drawn: Rc<Cell<bool>>,
    }

    impl Render for Popup {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let reveal = Reveal::new("popup", self.open, window, cx);
            self.drawn.set(reveal.is_drawn());
            div()
        }
    }

    #[gpui::test]
    fn a_closed_popup_is_drawn_until_its_fade_ends(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(false));
        let drawn = Rc::new(Cell::new(false));
        let shown = drawn.clone();
        let (popup, window) = cx.add_window_view(move |_, _| Popup {
            open: true,
            drawn: shown,
        });
        let open = |open: bool, window: &mut VisualTestContext| {
            popup.update(window, |popup, _| popup.open = open);
            draw_frame(window);
        };
        draw_frame(window);

        open(false, window);
        assert!(drawn.get(), "a closing popup is drawn while it fades");
        window.executor().advance_clock(Duration::from_millis(400));
        draw_frame(window);
        assert!(!drawn.get(), "the faded popup is gone");

        window.update(|_, cx| cx.set_reduce_motion(true));
        open(true, window);
        open(false, window);
        assert!(!drawn.get(), "under reduced motion a popup goes at once");
    }
}
