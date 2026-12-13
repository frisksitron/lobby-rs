//! Lobby's self-owned theme, color math, semantic washes, and `Raised` elevation context.
//!
//! Built directly on `gpui` with no `gpui-kit` dependency. `Theme` dereferences to `ThemeColor`
//! so views read `cx.theme().background`, `cx.theme().foreground`, and every other palette slot
//! directly, while `Raised` tracks window-scoped elevation depth so nested controls step up their
//! surface fills without prop drilling.

use std::{collections::BTreeMap, ops::Deref, rc::Rc, time::Duration};

use gpui::{
    AnyElement, AnyWindowHandle, App, Background, Bounds, Element, ElementId, Fill, FontWeight,
    Global, GlobalElementId, Hsla, InspectorElementId, IntoElement, LayoutId, Pixels, Rems, Rgba,
    SharedString, Window, hsla, px, rems,
};
use rustc_hash::FxHashMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

const BASE_REM: f32 = 16.;
const LOOK_JSON: &str = include_str!("../../themes/look.json");
const PILL_RADIUS_PX: f32 = 9999.;

/// Access the active [`Theme`] from a GPUI [`App`].
pub trait ActiveTheme {
    fn theme(&self) -> &Theme;
}

impl ActiveTheme for App {
    fn theme(&self) -> &Theme {
        Theme::global(self)
    }
}

/// Color manipulation helpers on [`Hsla`] and [`ColorToken`].
pub trait Colorize {
    /// Scales the alpha channel by `factor` (clamped to `0.0..=1.0`).
    fn opacity(&self, factor: f32) -> Hsla;

    /// Replaces the alpha channel with `alpha` (clamped to `0.0..=1.0`).
    fn alpha(&self, alpha: f32) -> Hsla;

    /// Composites `other` over `self` using Porter-Duff source-over blending.
    fn blend(&self, other: Hsla) -> Hsla;

    /// Reduces lightness proportionally by `amount` (`0.0..=1.0`).
    fn darken(&self, amount: f32) -> Hsla;

    /// Increases lightness toward white by `amount` (`0.0..=1.0`).
    fn lighten(&self, amount: f32) -> Hsla;

    /// Blends in OKLab perceptual space: `weight = 1.0` returns `self`, `0.0` returns `other`.
    fn mix_oklab(&self, other: Hsla, weight: f32) -> Hsla;

    /// Strips saturation while keeping lightness and alpha.
    fn grayscale(&self) -> Hsla;

    /// Flips lightness around `0.5` while keeping hue, saturation, and alpha.
    fn invert_l(&self) -> Hsla;
}

impl Colorize for Hsla {
    fn opacity(&self, factor: f32) -> Hsla {
        hsla(self.h, self.s, self.l, (self.a * factor).clamp(0., 1.))
    }

    fn alpha(&self, alpha: f32) -> Hsla {
        hsla(self.h, self.s, self.l, alpha.clamp(0., 1.))
    }

    fn blend(&self, other: Hsla) -> Hsla {
        Hsla::blend(*self, other)
    }

    fn darken(&self, amount: f32) -> Hsla {
        let l = (self.l * (1. - amount.clamp(0., 1.))).clamp(0., 1.);
        hsla(self.h, self.s, l, self.a)
    }

    fn lighten(&self, amount: f32) -> Hsla {
        let l = (self.l + (1. - self.l) * amount.clamp(0., 1.)).clamp(0., 1.);
        hsla(self.h, self.s, l, self.a)
    }

    fn mix_oklab(&self, other: Hsla, weight: f32) -> Hsla {
        let w = weight.clamp(0., 1.);
        let (l1, a1, b1) = hsla_to_oklab(*self);
        let (l0, a0, b0) = hsla_to_oklab(other);
        let l = l0 * (1. - w) + l1 * w;
        let a = a0 * (1. - w) + a1 * w;
        let b = b0 * (1. - w) + b1 * w;
        let alpha = (other.a * (1. - w) + self.a * w).clamp(0., 1.);
        oklab_to_hsla(l, a, b, alpha)
    }

    fn grayscale(&self) -> Hsla {
        hsla(self.h, 0., self.l, self.a)
    }

    fn invert_l(&self) -> Hsla {
        hsla(self.h, self.s, (1. - self.l).clamp(0., 1.), self.a)
    }
}

/// Converts OKLCH (`l` in `0..=1`, `c >= 0`, `h` in degrees) into an opaque sRGB [`Hsla`].
pub fn oklch(l: f32, c: f32, h: f32) -> Hsla {
    let l = l.clamp(0., 1.);
    let c = c.max(0.);
    let radians = h.to_radians();
    let a = c * radians.cos();
    let b = c * radians.sin();
    oklab_to_hsla(l, a, b, 1.)
}

fn srgb_to_linear(channel: f32) -> f32 {
    if channel <= 0.04045 {
        channel / 12.92
    } else {
        ((channel + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(channel: f32) -> f32 {
    let channel = channel.clamp(0., 1.);
    if channel <= 0.003_130_8 {
        12.92 * channel
    } else {
        1.055 * channel.powf(1. / 2.4) - 0.055
    }
}

fn hsla_to_oklab(color: Hsla) -> (f32, f32, f32) {
    let rgb = color.to_rgb();
    let r = srgb_to_linear(rgb.r);
    let g = srgb_to_linear(rgb.g);
    let b = srgb_to_linear(rgb.b);
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    (
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    )
}

fn oklab_to_hsla(l: f32, a: f32, b: f32, alpha: f32) -> Hsla {
    let l_ = l + 0.396_337_78 * a + 0.215_803_76 * b;
    let m_ = l - 0.105_561_346 * a - 0.063_854_17 * b;
    let s_ = l - 0.089_484_18 * a - 1.291_485_5 * b;
    let l3 = l_ * l_ * l_;
    let m3 = m_ * m_ * m_;
    let s3 = s_ * s_ * s_;
    let r = linear_to_srgb(4.076_741_7 * l3 - 3.307_711_6 * m3 + 0.230_969_93 * s3);
    let g = linear_to_srgb(-1.268_438 * l3 + 2.609_757_4 * m3 - 0.341_319_4 * s3);
    let bl = linear_to_srgb(-0.004_196_086_3 * l3 - 0.703_418_6 * m3 + 1.707_614_7 * s3);
    Rgba {
        r,
        g,
        b: bl,
        a: alpha.clamp(0., 1.),
    }
    .into()
}

/// Thin token wrapper around [`Hsla`] so semantic token slots work directly with `.bg(...)`,
/// [`Colorize`], `Into<Background>`, and deref `*token`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ColorToken(pub Hsla);

impl Deref for ColorToken {
    type Target = Hsla;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl From<Hsla> for ColorToken {
    fn from(value: Hsla) -> Self {
        Self(value)
    }
}

impl From<ColorToken> for Hsla {
    fn from(value: ColorToken) -> Self {
        value.0
    }
}

impl From<ColorToken> for Background {
    fn from(value: ColorToken) -> Self {
        value.0.into()
    }
}

impl From<ColorToken> for Fill {
    fn from(value: ColorToken) -> Self {
        value.0.into()
    }
}

impl Colorize for ColorToken {
    fn opacity(&self, factor: f32) -> Hsla {
        self.0.opacity(factor)
    }

    fn alpha(&self, alpha: f32) -> Hsla {
        self.0.alpha(alpha)
    }

    fn blend(&self, other: Hsla) -> Hsla {
        self.0.blend(other)
    }

    fn darken(&self, amount: f32) -> Hsla {
        self.0.darken(amount)
    }

    fn lighten(&self, amount: f32) -> Hsla {
        self.0.lighten(amount)
    }

    fn mix_oklab(&self, other: Hsla, weight: f32) -> Hsla {
        self.0.mix_oklab(other, weight)
    }

    fn grayscale(&self) -> Hsla {
        self.0.grayscale()
    }

    fn invert_l(&self) -> Hsla {
        self.0.invert_l()
    }
}

/// Light or dark theme polarity.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    Light,
    #[default]
    Dark,
}

impl ThemeMode {
    pub const fn is_dark(self) -> bool {
        matches!(self, Self::Dark)
    }

    pub const fn is_light(self) -> bool {
        matches!(self, Self::Light)
    }
}

/// Caret blink policy projected to text inputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CursorBlink {
    pub interval: Duration,
    pub idle_timeout: Option<Duration>,
    pub steady: bool,
}

impl Default for CursorBlink {
    fn default() -> Self {
        Self {
            interval: Duration::from_millis(530),
            idle_timeout: None,
            steady: false,
        }
    }
}

impl CursorBlink {
    pub const fn steady() -> Self {
        Self {
            interval: Duration::ZERO,
            idle_timeout: None,
            steady: true,
        }
    }

    pub const fn with_interval(mut self, interval: Duration) -> Self {
        self.interval = interval;
        self
    }

    pub const fn with_idle_timeout(mut self, timeout: Duration) -> Self {
        self.idle_timeout = Some(timeout);
        self
    }

    pub const fn is_steady(self) -> bool {
        self.steady
    }
}

/// Margins around the toast notification stack.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThemeNotificationMargins {
    pub top: Pixels,
    pub right: Pixels,
    pub bottom: Pixels,
    pub left: Pixels,
}

impl Default for ThemeNotificationMargins {
    fn default() -> Self {
        Self {
            top: px(48.),    // px: clear the title bar by default
            right: px(16.),  // px: default toast margin
            bottom: px(16.), // px: default toast margin
            left: px(16.),   // px: default toast margin
        }
    }
}

/// Toast notification geometry and stacking limits.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThemeNotification {
    pub width: Pixels,
    pub max_items: usize,
    pub margins: ThemeNotificationMargins,
}

impl Default for ThemeNotification {
    fn default() -> Self {
        Self {
            width: px(360.), // px: default toast width
            max_items: 3,
            margins: ThemeNotificationMargins::default(),
        }
    }
}

/// Easing curve stored on [`ThemeMotion`].
#[derive(Clone)]
pub enum ThemeEasing {
    Linear,
    EaseOut,
    EaseInOut,
    Custom(Rc<dyn Fn(f32) -> f32>),
}

impl std::fmt::Debug for ThemeEasing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Linear => f.write_str("Linear"),
            Self::EaseOut => f.write_str("EaseOut"),
            Self::EaseInOut => f.write_str("EaseInOut"),
            Self::Custom(_) => f.write_str("Custom(..)"),
        }
    }
}

impl ThemeEasing {
    pub fn apply(&self, t: f32) -> f32 {
        let t = t.clamp(0., 1.);
        match self {
            Self::Linear => t,
            Self::EaseOut => 1. - (1. - t).powi(3),
            Self::EaseInOut => {
                if t < 0.5 {
                    4. * t * t * t
                } else {
                    1. - (-2. * t + 2.).powi(3) / 2.
                }
            }
            Self::Custom(f) => f(t),
        }
    }
}

/// Spring timing parameters stored on [`ThemeMotion`] and [`ThemeMotionTokens`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpringSpec {
    pub duration: Duration,
    pub bounce: f32,
}

impl SpringSpec {
    pub const fn new(duration: Duration) -> Self {
        Self {
            duration,
            bounce: 0.,
        }
    }

    pub const fn with_bounce(mut self, bounce: f32) -> Self {
        self.bounce = bounce;
        self
    }
}

/// Mutable motion settings configured on [`Theme`].
#[derive(Debug, Clone)]
pub struct ThemeMotion {
    pub duration_fast: Duration,
    pub duration_normal: Duration,
    pub duration_slow: Duration,
    pub easing_enter: ThemeEasing,
    pub easing_exit: ThemeEasing,
    pub easing_move: ThemeEasing,
    pub distance_short: Rems,
    pub spring_control: SpringSpec,
}

impl Default for ThemeMotion {
    fn default() -> Self {
        Self {
            duration_fast: Duration::from_millis(100),
            duration_normal: Duration::from_millis(150),
            duration_slow: Duration::from_millis(250),
            easing_enter: ThemeEasing::EaseOut,
            easing_exit: ThemeEasing::EaseOut,
            easing_move: ThemeEasing::EaseInOut,
            distance_short: rems(4. / BASE_REM),
            spring_control: SpringSpec::new(Duration::from_millis(126)),
        }
    }
}

/// Snapshot of motion tokens exposed by [`Theme::motion_tokens`].
#[derive(Debug, Clone)]
pub struct ThemeMotionTokens {
    pub duration_fast: Duration,
    pub duration_normal: Duration,
    pub duration_slow: Duration,
    pub easing_enter: ThemeEasing,
    pub easing_exit: ThemeEasing,
    pub easing_move: ThemeEasing,
    pub distance_short: Rems,
    pub spring_control: SpringSpec,
}

impl From<&ThemeMotion> for ThemeMotionTokens {
    fn from(motion: &ThemeMotion) -> Self {
        Self {
            duration_fast: motion.duration_fast,
            duration_normal: motion.duration_normal,
            duration_slow: motion.duration_slow,
            easing_enter: motion.easing_enter.clone(),
            easing_exit: motion.easing_exit.clone(),
            easing_move: motion.easing_move.clone(),
            distance_short: motion.distance_short,
            spring_control: motion.spring_control,
        }
    }
}

/// Derived control tokens projected from [`ThemeColor`].
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ThemeTokens {
    pub background: ColorToken,
    pub popover: ColorToken,
    pub description_list_label: ColorToken,
    pub slider_bar: ColorToken,
    pub slider_thumb: ColorToken,
    pub hover_wash: ColorToken,
    pub press_wash: ColorToken,
    pub disabled_surface: ColorToken,
    pub disabled_foreground: ColorToken,
}

impl ThemeTokens {
    fn from_colors(colors: &ThemeColor) -> Self {
        Self {
            background: ColorToken(colors.background),
            popover: ColorToken(colors.popover),
            description_list_label: ColorToken(colors.description_list_label),
            slider_bar: ColorToken(colors.slider_bar),
            slider_thumb: ColorToken(colors.slider_thumb),
            hover_wash: ColorToken(colors.hover_wash),
            press_wash: ColorToken(colors.press_wash),
            disabled_surface: ColorToken(colors.disabled_surface),
            disabled_foreground: ColorToken(colors.disabled_foreground),
        }
    }
}

/// Style for a single syntax highlight token from `look.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SyntaxStyle {
    #[serde(default, with = "hex_opt")]
    pub color: Option<Hsla>,
    #[serde(default)]
    pub font_style: Option<String>,
    #[serde(default)]
    pub font_weight: Option<u16>,
}

impl SyntaxStyle {
    pub fn is_italic(&self) -> bool {
        self.font_style
            .as_deref()
            .is_some_and(|s| s.eq_ignore_ascii_case("italic"))
    }

    pub fn weight(&self) -> Option<FontWeight> {
        self.font_weight.map(|w| FontWeight(f32::from(w)))
    }
}

/// Editor and code-block syntax highlight palette parsed from `look.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HighlightTheme {
    #[serde(rename = "editor.foreground", default, with = "hex_opt")]
    pub editor_foreground: Option<Hsla>,
    #[serde(rename = "editor.background", default, with = "hex_opt")]
    pub editor_background: Option<Hsla>,
    #[serde(rename = "editor.active_line.background", default, with = "hex_opt")]
    pub editor_active_line: Option<Hsla>,
    #[serde(rename = "editor.line_number", default, with = "hex_opt")]
    pub editor_line_number: Option<Hsla>,
    #[serde(rename = "editor.active_line_number", default, with = "hex_opt")]
    pub editor_active_line_number: Option<Hsla>,
    #[serde(rename = "editor.invisible", default, with = "hex_opt")]
    pub editor_invisible: Option<Hsla>,
    #[serde(default, with = "hex_opt")]
    pub conflict: Option<Hsla>,
    #[serde(default, with = "hex_opt")]
    pub created: Option<Hsla>,
    #[serde(default, with = "hex_opt")]
    pub deleted: Option<Hsla>,
    #[serde(default, with = "hex_opt")]
    pub error: Option<Hsla>,
    #[serde(default, with = "hex_opt")]
    pub hidden: Option<Hsla>,
    #[serde(default, with = "hex_opt")]
    pub hint: Option<Hsla>,
    #[serde(default, with = "hex_opt")]
    pub ignored: Option<Hsla>,
    #[serde(default, with = "hex_opt")]
    pub info: Option<Hsla>,
    #[serde(default, with = "hex_opt")]
    pub modified: Option<Hsla>,
    #[serde(default, with = "hex_opt")]
    pub predictive: Option<Hsla>,
    #[serde(default, with = "hex_opt")]
    pub renamed: Option<Hsla>,
    #[serde(default, with = "hex_opt")]
    pub success: Option<Hsla>,
    #[serde(default, with = "hex_opt")]
    pub unreachable: Option<Hsla>,
    #[serde(default, with = "hex_opt")]
    pub warning: Option<Hsla>,
    #[serde(default)]
    pub syntax: BTreeMap<String, SyntaxStyle>,
}

impl HighlightTheme {
    /// Looks up a syntax token style, falling back from `"a.b"` to `"a"`.
    pub fn style_for(&self, token: &str) -> Option<&SyntaxStyle> {
        if let Some(style) = self.syntax.get(token) {
            return Some(style);
        }
        let (prefix, _) = token.rsplit_once('.')?;
        self.syntax.get(prefix)
    }
}

/// Full semantic color palette of a [`Theme`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ThemeColor {
    #[serde(with = "hex_hsla")]
    pub background: Hsla,
    #[serde(with = "hex_hsla")]
    pub foreground: Hsla,
    #[serde(with = "hex_hsla")]
    pub border: Hsla,
    #[serde(with = "hex_hsla")]
    pub input: Hsla,
    #[serde(with = "hex_hsla")]
    pub ring: Hsla,
    #[serde(with = "hex_hsla")]
    pub caret: Hsla,
    #[serde(with = "hex_hsla")]
    pub selection: Hsla,
    #[serde(with = "hex_hsla")]
    pub overlay: Hsla,

    #[serde(with = "hex_hsla")]
    pub muted: Hsla,
    #[serde(with = "hex_hsla")]
    pub muted_foreground: Hsla,
    #[serde(with = "hex_hsla")]
    pub accent: Hsla,
    #[serde(with = "hex_hsla")]
    pub accent_foreground: Hsla,
    #[serde(with = "hex_hsla")]
    pub list_hover: Hsla,

    #[serde(with = "hex_hsla")]
    pub title_bar: Hsla,
    #[serde(with = "hex_hsla")]
    pub title_bar_border: Hsla,
    #[serde(with = "hex_hsla")]
    pub popover: Hsla,
    #[serde(with = "hex_hsla")]
    pub popover_foreground: Hsla,
    #[serde(with = "hex_hsla")]
    pub sidebar: Hsla,
    #[serde(with = "hex_hsla")]
    pub sidebar_foreground: Hsla,
    #[serde(with = "hex_hsla")]
    pub sidebar_border: Hsla,
    #[serde(with = "hex_hsla")]
    pub sidebar_accent: Hsla,
    #[serde(with = "hex_hsla")]
    pub sidebar_accent_foreground: Hsla,
    #[serde(with = "hex_hsla")]
    pub sidebar_primary: Hsla,
    #[serde(with = "hex_hsla")]
    pub sidebar_primary_foreground: Hsla,

    #[serde(with = "hex_hsla")]
    pub button: Hsla,
    #[serde(with = "hex_hsla")]
    pub button_hover: Hsla,
    #[serde(with = "hex_hsla")]
    pub button_active: Hsla,
    #[serde(with = "hex_hsla")]
    pub button_foreground: Hsla,
    #[serde(with = "hex_hsla")]
    pub secondary: Hsla,
    #[serde(with = "hex_hsla")]
    pub secondary_hover: Hsla,
    #[serde(with = "hex_hsla")]
    pub secondary_active: Hsla,
    #[serde(with = "hex_hsla")]
    pub secondary_foreground: Hsla,

    #[serde(with = "hex_hsla")]
    pub primary: Hsla,
    #[serde(with = "hex_hsla")]
    pub primary_hover: Hsla,
    #[serde(with = "hex_hsla")]
    pub primary_active: Hsla,
    #[serde(with = "hex_hsla")]
    pub primary_foreground: Hsla,
    #[serde(with = "hex_hsla")]
    pub button_primary: Hsla,
    #[serde(with = "hex_hsla")]
    pub button_primary_hover: Hsla,
    #[serde(with = "hex_hsla")]
    pub button_primary_active: Hsla,
    #[serde(with = "hex_hsla")]
    pub button_primary_foreground: Hsla,
    #[serde(with = "hex_hsla")]
    pub link: Hsla,
    #[serde(with = "hex_hsla")]
    pub link_hover: Hsla,
    #[serde(with = "hex_hsla")]
    pub link_active: Hsla,

    #[serde(with = "hex_hsla")]
    pub danger: Hsla,
    #[serde(with = "hex_hsla")]
    pub danger_hover: Hsla,
    #[serde(with = "hex_hsla")]
    pub danger_active: Hsla,
    #[serde(with = "hex_hsla")]
    pub danger_foreground: Hsla,
    #[serde(with = "hex_hsla")]
    pub button_danger: Hsla,
    #[serde(with = "hex_hsla")]
    pub button_danger_hover: Hsla,
    #[serde(with = "hex_hsla")]
    pub button_danger_active: Hsla,
    #[serde(with = "hex_hsla")]
    pub button_danger_foreground: Hsla,

    #[serde(with = "hex_hsla")]
    pub success: Hsla,
    #[serde(with = "hex_hsla")]
    pub success_foreground: Hsla,
    #[serde(with = "hex_hsla")]
    pub warning: Hsla,
    #[serde(with = "hex_hsla")]
    pub warning_foreground: Hsla,
    #[serde(with = "hex_hsla")]
    pub info: Hsla,
    #[serde(with = "hex_hsla")]
    pub info_foreground: Hsla,

    #[serde(with = "hex_hsla")]
    pub switch: Hsla,
    #[serde(with = "hex_hsla")]
    pub switch_thumb: Hsla,
    #[serde(with = "hex_hsla")]
    pub scrollbar: Hsla,
    #[serde(with = "hex_hsla")]
    pub scrollbar_thumb: Hsla,
    #[serde(with = "hex_hsla")]
    pub scrollbar_thumb_hover: Hsla,

    #[serde(with = "hex_hsla")]
    pub red: Hsla,
    #[serde(with = "hex_hsla")]
    pub green: Hsla,
    #[serde(with = "hex_hsla")]
    pub blue: Hsla,
    #[serde(with = "hex_hsla")]
    pub yellow: Hsla,
    #[serde(with = "hex_hsla")]
    pub magenta: Hsla,
    #[serde(with = "hex_hsla")]
    pub cyan: Hsla,

    #[serde(with = "hex_hsla")]
    pub transparent: Hsla,
    #[serde(with = "hex_hsla")]
    pub description_list_label: Hsla,
    #[serde(with = "hex_hsla")]
    pub description_list_label_foreground: Hsla,
    #[serde(with = "hex_hsla")]
    pub table_head: Hsla,
    #[serde(with = "hex_hsla")]
    pub table_head_foreground: Hsla,
    #[serde(with = "hex_hsla")]
    pub table_hover: Hsla,
    #[serde(with = "hex_hsla")]
    pub slider_bar: Hsla,
    #[serde(with = "hex_hsla")]
    pub slider_thumb: Hsla,

    /// Explicit hover state wash over neutral surfaces (replaces `.opacity(...)` hover hacks).
    #[serde(with = "hex_hsla")]
    pub hover_wash: Hsla,
    /// Explicit press state wash over neutral surfaces.
    #[serde(with = "hex_hsla")]
    pub press_wash: Hsla,
    /// Solid muted fill for disabled controls (replaces `.opacity(...)` on the whole control).
    #[serde(with = "hex_hsla")]
    pub disabled_surface: Hsla,
    /// Solid subdued ink for disabled labels that stays distinct without dropping contrast.
    #[serde(with = "hex_hsla")]
    pub disabled_foreground: Hsla,
}

impl ThemeColor {
    /// Parses Lobby's built-in dark palette from `themes/look.json`.
    pub fn dark() -> Self {
        Theme::from_look_json(LOOK_JSON)
            .expect("built-in look.json is valid")
            .colors
    }

    /// Stepped surface fill for `Raised` elevation depth (`0` = page, `1` = overlay, `2+` = inner).
    pub fn raised_surface(&self, depth: u8) -> Hsla {
        match depth {
            0 => self.background,
            1 => self.popover,
            _ => self.accent,
        }
    }
}

impl Default for ThemeColor {
    fn default() -> Self {
        Self::dark()
    }
}

/// Raw JSON theme file structure matching `themes/look.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ThemeSet {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub themes: Vec<ThemeConfig>,
}

/// One theme entry inside a [`ThemeSet`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ThemeConfig {
    #[serde(default)]
    pub is_default: bool,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub mode: ThemeMode,
    #[serde(default)]
    pub colors: BTreeMap<String, String>,
    #[serde(default)]
    pub highlight: Option<HighlightTheme>,
}

impl ThemeConfig {
    /// Materializes a complete [`ThemeColor`] from this config's `"colors"` map.
    pub fn resolve_colors(&self) -> Result<ThemeColor, String> {
        let get = |key: &str| -> Result<Option<Hsla>, String> {
            match self.colors.get(key) {
                Some(hex) => parse_hex_color(hex)
                    .map(Some)
                    .map_err(|err| format!("{key}: {err}")),
                None => Ok(None),
            }
        };
        let req = |key: &str| -> Result<Hsla, String> {
            get(key)?.ok_or_else(|| format!("missing required color slot `{key}`"))
        };

        let background = req("background")?;
        let foreground = req("foreground")?;
        let border = req("border")?;
        let input = req("input.border")?;
        let ring = req("ring")?;
        let caret = req("caret")?;
        let selection = req("selection.background")?;
        let overlay = req("overlay")?;

        let muted = req("muted.background")?;
        let muted_foreground = req("muted.foreground")?;
        let accent = req("accent.background")?;
        let accent_foreground = req("accent.foreground")?;
        let list_hover = req("list.hover.background")?;

        let title_bar = req("title_bar.background")?;
        let title_bar_border = req("title_bar.border")?;
        let popover = req("popover.background")?;
        let popover_foreground = req("popover.foreground")?;
        let sidebar = req("sidebar.background")?;
        let sidebar_foreground = req("sidebar.foreground")?;
        let sidebar_border = req("sidebar.border")?;
        let sidebar_accent = req("sidebar.accent.background")?;
        let sidebar_accent_foreground = req("sidebar.accent.foreground")?;
        let sidebar_primary = req("sidebar.primary.background")?;
        let sidebar_primary_foreground = req("sidebar.primary.foreground")?;

        let button = req("button.background")?;
        let button_hover = req("button.hover.background")?;
        let button_active = req("button.active.background")?;
        let button_foreground = req("button.foreground")?;
        let secondary = req("secondary.background")?;
        let secondary_hover = req("secondary.hover.background")?;
        let secondary_active = req("secondary.active.background")?;
        let secondary_foreground = req("secondary.foreground")?;

        let primary = req("primary.background")?;
        let primary_hover = req("primary.hover.background")?;
        let primary_active = req("primary.active.background")?;
        let primary_foreground = req("primary.foreground")?;
        let button_primary = get("button.primary.background")?.unwrap_or(primary);
        let button_primary_hover = get("button.primary.hover.background")?.unwrap_or(primary_hover);
        let button_primary_active =
            get("button.primary.active.background")?.unwrap_or(primary_active);
        let button_primary_foreground =
            get("button.primary.foreground")?.unwrap_or(primary_foreground);

        let link = req("link")?;
        let link_hover = req("link.hover")?;
        let link_active = req("link.active")?;

        let danger = req("danger.background")?;
        let danger_hover = req("danger.hover.background")?;
        let danger_active = req("danger.active.background")?;
        let danger_foreground = req("danger.foreground")?;
        let button_danger = req("button.danger.background")?;
        let button_danger_hover = req("button.danger.hover.background")?;
        let button_danger_active = req("button.danger.active.background")?;
        let button_danger_foreground = req("button.danger.foreground")?;

        let success = req("success.background")?;
        let success_foreground = req("success.foreground")?;
        let warning = req("warning.background")?;
        let warning_foreground = req("warning.foreground")?;
        let info = req("info.background")?;
        let info_foreground = req("info.foreground")?;

        let switch = req("switch.background")?;
        let switch_thumb = req("switch.thumb.background")?;
        let scrollbar = req("scrollbar.background")?;
        let scrollbar_thumb = req("scrollbar.thumb.background")?;
        let scrollbar_thumb_hover = req("scrollbar.thumb.hover.background")?;

        let red = req("base.red")?;
        let green = req("base.green")?;
        let blue = req("base.blue")?;
        let yellow = req("base.yellow")?;
        let magenta = req("base.magenta")?;
        let cyan = req("base.cyan")?;

        let description_list_label = get("description_list.label.background")?.unwrap_or(muted);
        let description_list_label_foreground =
            get("description_list.label.foreground")?.unwrap_or(muted_foreground);
        let table_head = get("table.head.background")?.unwrap_or(muted);
        let table_head_foreground = get("table.head.foreground")?.unwrap_or(muted_foreground);
        let table_hover = get("table.hover.background")?.unwrap_or(list_hover);
        let slider_bar = get("slider.bar.background")?.unwrap_or(primary);
        let slider_thumb = get("slider.thumb.background")?.unwrap_or(switch_thumb);

        let hover_alpha = if self.mode.is_dark() { 0.06 } else { 0.05 };
        let press_alpha = if self.mode.is_dark() { 0.11 } else { 0.09 };
        let hover_wash = get("hover.wash")?.unwrap_or_else(|| foreground.alpha(hover_alpha));
        let press_wash = get("press.wash")?.unwrap_or_else(|| foreground.alpha(press_alpha));
        let disabled_surface =
            get("disabled.surface")?.unwrap_or_else(|| muted.mix_oklab(background, 0.5));
        let disabled_foreground = get("disabled.foreground")?
            .unwrap_or_else(|| muted_foreground.mix_oklab(background, 0.85));

        Ok(ThemeColor {
            background,
            foreground,
            border,
            input,
            ring,
            caret,
            selection,
            overlay,
            muted,
            muted_foreground,
            accent,
            accent_foreground,
            list_hover,
            title_bar,
            title_bar_border,
            popover,
            popover_foreground,
            sidebar,
            sidebar_foreground,
            sidebar_border,
            sidebar_accent,
            sidebar_accent_foreground,
            sidebar_primary,
            sidebar_primary_foreground,
            button,
            button_hover,
            button_active,
            button_foreground,
            secondary,
            secondary_hover,
            secondary_active,
            secondary_foreground,
            primary,
            primary_hover,
            primary_active,
            primary_foreground,
            button_primary,
            button_primary_hover,
            button_primary_active,
            button_primary_foreground,
            link,
            link_hover,
            link_active,
            danger,
            danger_hover,
            danger_active,
            danger_foreground,
            button_danger,
            button_danger_hover,
            button_danger_active,
            button_danger_foreground,
            success,
            success_foreground,
            warning,
            warning_foreground,
            info,
            info_foreground,
            switch,
            switch_thumb,
            scrollbar,
            scrollbar_thumb,
            scrollbar_thumb_hover,
            red,
            green,
            blue,
            yellow,
            magenta,
            cyan,
            transparent: hsla(0., 0., 0., 0.),
            description_list_label,
            description_list_label_foreground,
            table_head,
            table_head_foreground,
            table_hover,
            slider_bar,
            slider_thumb,
            hover_wash,
            press_wash,
            disabled_surface,
            disabled_foreground,
        })
    }
}

/// Error returned when loading a theme JSON file fails.
#[derive(Debug, thiserror::Error)]
pub enum ThemeLoadError {
    #[error("invalid theme json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("theme set contains no themes")]
    EmptyThemeSet,
    #[error("invalid theme color: {0}")]
    Color(String),
}

/// Application-wide active theme stored as a GPUI [`Global`].
#[derive(Debug, Clone)]
pub struct Theme {
    pub mode: ThemeMode,
    pub colors: ThemeColor,
    pub tokens: ThemeTokens,
    pub highlight_theme: Rc<HighlightTheme>,
    pub dark_theme: Rc<ThemeConfig>,
    pub light_theme: Rc<ThemeConfig>,
    pub font_family: SharedString,
    pub font_size: Pixels,
    pub mono_font_family: SharedString,
    pub mono_font_size: Pixels,
    pub radius: Pixels,
    pub radius_lg: Pixels,
    pub window_radius: Pixels,
    pub notification: ThemeNotification,
    pub motion: ThemeMotion,
    pub cursor_blink: CursorBlink,
}

impl Global for Theme {}

impl Deref for Theme {
    type Target = ThemeColor;

    fn deref(&self) -> &Self::Target {
        &self.colors
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::from_look_json(LOOK_JSON).expect("built-in look.json is valid")
    }
}

impl Theme {
    /// Installs the default [`Theme`] as a GPUI global if none is registered yet.
    pub fn init(cx: &mut App) {
        if cx.try_global::<Self>().is_none() {
            cx.set_global(Self::default());
        }
    }

    pub fn global(cx: &App) -> &Self {
        cx.global::<Self>()
    }

    pub fn global_mut(cx: &mut App) -> &mut Self {
        cx.global_mut::<Self>()
    }

    /// Mutates the global [`Theme`] and keeps derived [`ThemeTokens`] synchronized.
    pub fn update(cx: &mut App, f: impl FnOnce(&mut Self)) {
        Self::init(cx);
        let theme = cx.global_mut::<Self>();
        f(theme);
        theme.tokens = ThemeTokens::from_colors(&theme.colors);
    }

    /// Switches mode, re-applying the matching `dark_theme` or `light_theme` config.
    pub fn change(mode: ThemeMode, window: Option<&mut Window>, cx: &mut App) {
        Self::init(cx);
        let theme = cx.global_mut::<Self>();
        theme.mode = mode;
        let config = match mode {
            ThemeMode::Dark => Rc::clone(&theme.dark_theme),
            ThemeMode::Light => Rc::clone(&theme.light_theme),
        };
        if let Ok(colors) = config.resolve_colors() {
            theme.colors = colors;
            theme.tokens = ThemeTokens::from_colors(&theme.colors);
        }
        if let Some(highlight) = &config.highlight {
            theme.highlight_theme = Rc::new(highlight.clone());
        }
        if let Some(window) = window {
            window.refresh();
        }
    }

    /// Parses a `look.json`-formatted [`ThemeSet`] and builds a ready [`Theme`].
    pub fn from_look_json(json: &str) -> Result<Self, ThemeLoadError> {
        let set: ThemeSet = serde_json::from_str(json)?;
        let config = set
            .themes
            .iter()
            .find(|t| t.is_default)
            .or_else(|| set.themes.first())
            .cloned()
            .ok_or(ThemeLoadError::EmptyThemeSet)?;
        let colors = config.resolve_colors().map_err(ThemeLoadError::Color)?;
        let tokens = ThemeTokens::from_colors(&colors);
        let highlight_theme = Rc::new(config.highlight.clone().unwrap_or_default());
        let mode = config.mode;
        let config_rc = Rc::new(config);
        Ok(Self {
            mode,
            colors,
            tokens,
            highlight_theme,
            dark_theme: Rc::clone(&config_rc),
            light_theme: config_rc,
            font_family: SharedString::new_static(".SystemUIFont"),
            font_size: px(BASE_REM), // px: theme base rem size
            mono_font_family: SharedString::new_static(if cfg!(target_os = "windows") {
                "Consolas"
            } else if cfg!(target_os = "macos") {
                "Menlo"
            } else {
                "monospace"
            }),
            mono_font_size: px(13.), // px: theme monospace base size
            radius: px(8.),          // px: theme control radius
            radius_lg: px(8.),       // px: theme large radius
            window_radius: px(0.),   // px: theme window radius
            notification: ThemeNotification::default(),
            motion: ThemeMotion::default(),
            cursor_blink: CursorBlink::default(),
        })
    }

    pub const fn is_dark(&self) -> bool {
        self.mode.is_dark()
    }

    /// Background fill for text fields and checkboxes: subtly stepped between `background` and
    /// `muted` so it reads cleanly against both without dropping text contrast.
    pub fn input_background(&self) -> Hsla {
        self.colors.muted.mix_oklab(self.colors.background, 0.45)
    }

    /// Pill corner radius.
    pub fn radius_full(&self) -> Pixels {
        px(PILL_RADIUS_PX) // px: pill cap
    }

    /// Snapshot of motion timing tokens for transitions and springs.
    pub fn motion_tokens(&self) -> ThemeMotionTokens {
        ThemeMotionTokens::from(&self.motion)
    }

    /// Surface fill for the given [`Raised`] elevation depth.
    pub fn surface_at(&self, depth: u8) -> Hsla {
        self.colors.raised_surface(depth)
    }

    /// Alias for [`Self::surface_at`].
    pub fn raised_surface(&self, depth: u8) -> Hsla {
        self.surface_at(depth)
    }
}

/// Window-scoped stack of [`Raised`] elevation depths.
#[derive(Default)]
struct ElevationStack(FxHashMap<AnyWindowHandle, u8>);

impl Global for ElevationStack {}

fn push_elevation(window: &Window, cx: &mut App) -> u8 {
    let handle = window.window_handle();
    if cx.try_global::<ElevationStack>().is_none() {
        cx.set_global(ElevationStack::default());
    }
    let entry = cx
        .global_mut::<ElevationStack>()
        .0
        .entry(handle)
        .or_insert(0);
    let prev = *entry;
    *entry = prev.saturating_add(1);
    prev
}

fn restore_elevation(window: &Window, prev: u8, cx: &mut App) {
    let handle = window.window_handle();
    if cx.has_global::<ElevationStack>() {
        let stack = cx.global_mut::<ElevationStack>();
        if prev == 0 {
            stack.0.remove(&handle);
        } else {
            stack.0.insert(handle, prev);
        }
    }
}

/// Elevation wrapper that increments the window's surface depth for its subtree during layout,
/// prepaint, and paint so controls inside dialogs or popovers step up their fills automatically.
pub struct Raised {
    child: AnyElement,
}

impl Raised {
    pub fn new(child: impl IntoElement) -> Self {
        Self {
            child: child.into_any_element(),
        }
    }

    /// Current elevation depth in `window` (`0` on the base page, `1` inside one `Raised`, etc.).
    pub fn depth(window: &Window, cx: &App) -> u8 {
        cx.try_global::<ElevationStack>()
            .and_then(|stack| stack.0.get(&window.window_handle()).copied())
            .unwrap_or(0)
    }

    /// Runs `f` with the window's elevation depth incremented by one, then restores it. Useful for
    /// eager builders that read [`Raised::depth`] before returning an element.
    pub fn scope<R>(
        window: &mut Window,
        cx: &mut App,
        f: impl FnOnce(u8, &mut Window, &mut App) -> R,
    ) -> R {
        let prev = push_elevation(window, cx);
        let depth = prev.saturating_add(1);
        let result = f(depth, window, cx);
        restore_elevation(window, prev, cx);
        result
    }
}

impl Element for Raised {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let prev = push_elevation(window, cx);
        let layout_id = self.child.request_layout(window, cx);
        restore_elevation(window, prev, cx);
        (layout_id, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let prev = push_elevation(window, cx);
        self.child.prepaint(window, cx);
        restore_elevation(window, prev, cx);
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let prev = push_elevation(window, cx);
        self.child.paint(window, cx);
        restore_elevation(window, prev, cx);
    }
}

/// Parses `#rgb`, `#rgba`, `#rrggbb`, or `#rrggbbaa` into an [`Hsla`].
pub fn parse_hex_color(input: &str) -> Result<Hsla, String> {
    let hex = input
        .trim()
        .strip_prefix('#')
        .ok_or_else(|| format!("expected leading `#` in `{input}`"))?;
    let (r, g, b, a) = match hex.len() {
        3 => {
            let r = parse_hex_nibble(&hex[0..1])?;
            let g = parse_hex_nibble(&hex[1..2])?;
            let b = parse_hex_nibble(&hex[2..3])?;
            (r * 17, g * 17, b * 17, 255)
        }
        4 => {
            let r = parse_hex_nibble(&hex[0..1])?;
            let g = parse_hex_nibble(&hex[1..2])?;
            let b = parse_hex_nibble(&hex[2..3])?;
            let a = parse_hex_nibble(&hex[3..4])?;
            (r * 17, g * 17, b * 17, a * 17)
        }
        6 => (
            parse_hex_byte(&hex[0..2])?,
            parse_hex_byte(&hex[2..4])?,
            parse_hex_byte(&hex[4..6])?,
            255,
        ),
        8 => (
            parse_hex_byte(&hex[0..2])?,
            parse_hex_byte(&hex[2..4])?,
            parse_hex_byte(&hex[4..6])?,
            parse_hex_byte(&hex[6..8])?,
        ),
        other => return Err(format!("invalid hex length {other} in `{input}`")),
    };
    Ok(Rgba {
        r: f32::from(r) / 255.,
        g: f32::from(g) / 255.,
        b: f32::from(b) / 255.,
        a: f32::from(a) / 255.,
    }
    .into())
}

fn parse_hex_nibble(s: &str) -> Result<u8, String> {
    u8::from_str_radix(s, 16).map_err(|_| format!("invalid hex digit `{s}`"))
}

fn parse_hex_byte(s: &str) -> Result<u8, String> {
    u8::from_str_radix(s, 16).map_err(|_| format!("invalid hex byte `{s}`"))
}

fn format_hex_color(color: Hsla) -> String {
    let rgb = color.to_rgb();
    let r = (rgb.r.clamp(0., 1.) * 255.).round() as u8;
    let g = (rgb.g.clamp(0., 1.) * 255.).round() as u8;
    let b = (rgb.b.clamp(0., 1.) * 255.).round() as u8;
    let a = (rgb.a.clamp(0., 1.) * 255.).round() as u8;
    format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
}

mod hex_hsla {
    use super::*;

    pub fn serialize<S: Serializer>(color: &Hsla, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&format_hex_color(*color))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Hsla, D::Error> {
        let s = String::deserialize(deserializer)?;
        parse_hex_color(&s).map_err(serde::de::Error::custom)
    }
}

mod hex_opt {
    use super::*;

    pub fn serialize<S: Serializer>(
        color: &Option<Hsla>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match color {
            Some(c) => serializer.serialize_some(&format_hex_color(*c)),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Hsla>, D::Error> {
        let opt = Option::<String>::deserialize(deserializer)?;
        opt.map(|s| parse_hex_color(&s).map_err(serde::de::Error::custom))
            .transpose()
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui::{Context, ParentElement as _, Render, RenderOnce, TestAppContext, div};

    use super::*;

    fn relative_luminance(rgb: [f64; 3]) -> f64 {
        let [r, g, b] = rgb.map(|c| {
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    fn contrast_ratio(ink: Hsla, surface: Hsla) -> f64 {
        let over = surface.blend(ink).to_rgb();
        let base = surface.to_rgb();
        let l1 = relative_luminance([f64::from(over.r), f64::from(over.g), f64::from(over.b)]);
        let l2 = relative_luminance([f64::from(base.r), f64::from(base.g), f64::from(base.b)]);
        (l1.max(l2) + 0.05) / (l1.min(l2) + 0.05)
    }

    #[test]
    fn look_json_parses_with_every_color_slot_populated() {
        let theme = Theme::from_look_json(LOOK_JSON).expect("look.json parses");
        assert!(theme.is_dark());
        assert_eq!(theme.dark_theme.name, "Lobby");
        assert!(!theme.highlight_theme.syntax.is_empty());
        assert!(theme.highlight_theme.style_for("keyword").is_some());
        assert!(theme.highlight_theme.style_for("comment.doc").is_some());

        let serialized = serde_json::to_value(theme.colors).expect("ThemeColor serializes");
        let map = serialized.as_object().expect("color object");
        let allowed_clear = ["title_bar_border", "scrollbar", "transparent"];
        let empty_slots: Vec<&str> = map
            .iter()
            .filter(|(slot, hex)| {
                let hex = hex.as_str().unwrap();
                hex.ends_with("00") && !allowed_clear.contains(&slot.as_str())
            })
            .map(|(slot, _)| slot.as_str())
            .collect();
        assert!(
            empty_slots.is_empty(),
            "unexpected transparent slots: {empty_slots:?}"
        );
    }

    #[test]
    fn look_json_meets_wcag_aa_on_normal_and_raised_surfaces() {
        let theme = Theme::from_look_json(LOOK_JSON).expect("look.json parses");
        let surfaces = [
            ("depth 0 (background)", theme.surface_at(0)),
            ("depth 1 (popover)", theme.surface_at(1)),
            ("depth 2 (accent)", theme.surface_at(2)),
            ("disabled_surface", theme.disabled_surface),
            ("input_background", theme.input_background()),
        ];
        let text_inks = [
            ("foreground", theme.foreground),
            ("muted_foreground", theme.muted_foreground),
            ("disabled_foreground", theme.disabled_foreground),
            ("link", theme.link),
            ("link_hover", theme.link_hover),
            ("link_active", theme.link_active),
            ("danger", theme.danger),
        ];
        for (surface_name, surface) in surfaces {
            for (ink_name, ink) in text_inks {
                let got = contrast_ratio(ink, surface);
                assert!(
                    got >= 4.5,
                    "{ink_name} on {surface_name} is {got:.2}:1 (needs >= 4.5:1)"
                );
            }
            for (mark_name, mark) in [
                ("ring", theme.ring),
                ("caret", theme.caret),
                ("success", theme.success),
                ("warning", theme.warning),
                ("info", theme.info),
                ("danger", theme.danger),
            ] {
                let got = contrast_ratio(mark, surface);
                assert!(
                    got >= 3.0,
                    "{mark_name} on {surface_name} is {got:.2}:1 (needs >= 3.0:1)"
                );
            }
        }

        // Semantic wash states keep primary foreground legible across every elevation depth.
        for depth in 0..=2 {
            let base = theme.surface_at(depth);
            for (wash_name, wash) in [
                ("hover_wash", theme.hover_wash),
                ("press_wash", theme.press_wash),
            ] {
                let washed = base.blend(wash);
                let got = contrast_ratio(theme.foreground, washed);
                assert!(
                    got >= 4.5,
                    "foreground on depth {depth} + {wash_name} is {got:.2}:1"
                );
            }
        }
    }

    #[test]
    fn oklch_bounds_and_round_trip() {
        let black = oklch(0., 0., 0.).to_rgb();
        assert!(black.r < 0.01 && black.g < 0.01 && black.b < 0.01);

        let white = oklch(1., 0., 0.).to_rgb();
        assert!(white.r > 0.99 && white.g > 0.99 && white.b > 0.99);

        // Out-of-range inputs clamp cleanly instead of producing NaN.
        let clamped = oklch(1.5, 0.9, 720.).to_rgb();
        for ch in [clamped.r, clamped.g, clamped.b, clamped.a] {
            assert!(ch.is_finite() && (0.0..=1.0).contains(&ch));
        }

        // In-gamut OKLCH colors round-trip accurately through sRGB -> OKLab.
        for hue in [0_f32, 60., 145., 240., 310.] {
            let c = oklch(0.65, 0.08, hue);
            let (l, a, b) = hsla_to_oklab(c);
            let chroma = (a * a + b * b).sqrt();
            assert!((l - 0.65).abs() < 0.015, "hue {hue}: l={l}");
            assert!((chroma - 0.08).abs() < 0.015, "hue {hue}: c={chroma}");
        }
    }

    #[test]
    fn colorize_mix_oklab_endpoints_and_midpoint() {
        let from = oklch(0.25, 0.04, 240.);
        let to = oklch(0.85, 0.04, 240.);

        let at_zero = to.mix_oklab(from, 0.).to_rgb();
        let from_rgb = from.to_rgb();
        assert!((at_zero.r - from_rgb.r).abs() < 0.01);
        assert!((at_zero.b - from_rgb.b).abs() < 0.01);

        let at_one = to.mix_oklab(from, 1.).to_rgb();
        let to_rgb = to.to_rgb();
        assert!((at_one.r - to_rgb.r).abs() < 0.01);
        assert!((at_one.b - to_rgb.b).abs() < 0.01);

        let mid = to.mix_oklab(from, 0.5);
        let (mid_l, _, _) = hsla_to_oklab(mid);
        assert!((mid_l - 0.55).abs() < 0.02, "mid_l={mid_l}");
    }

    #[derive(IntoElement)]
    struct DepthProbe {
        label: &'static str,
        log: Rc<RefCell<Vec<(&'static str, u8)>>>,
        child: Option<AnyElement>,
    }

    impl RenderOnce for DepthProbe {
        fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
            self.log
                .borrow_mut()
                .push((self.label, Raised::depth(window, cx)));
            div().children(self.child)
        }
    }

    struct RaisedTestView {
        log: Rc<RefCell<Vec<(&'static str, u8)>>>,
    }

    impl Render for RaisedTestView {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let probe = |label, child: Option<AnyElement>| DepthProbe {
                label,
                log: Rc::clone(&self.log),
                child,
            };
            div()
                .child(probe("before", None))
                .child(Raised::new(probe(
                    "level-1",
                    Some(Raised::new(probe("level-2", None)).into_any_element()),
                )))
                .child(probe("after", None))
        }
    }

    #[gpui::test]
    fn raised_increments_and_restores_depth_across_nested_elements(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        let log = Rc::new(RefCell::new(Vec::new()));
        let seen = Rc::clone(&log);
        let (_, visual) = cx.add_window_view(move |_, _| RaisedTestView { log: seen });
        visual.update(|window, cx| {
            log.borrow_mut().clear();
            window.refresh();
            window.draw(cx).clear(cx);
            assert_eq!(Raised::depth(window, cx), 0);
            let scoped = Raised::scope(window, cx, |depth, window, cx| {
                assert_eq!(depth, 1);
                assert_eq!(Raised::depth(window, cx), 1);
                Raised::scope(window, cx, |inner, window, cx| {
                    assert_eq!(inner, 2);
                    assert_eq!(Raised::depth(window, cx), 2);
                    cx.theme().surface_at(inner)
                })
            });
            assert_eq!(Raised::depth(window, cx), 0);
            assert_eq!(scoped, cx.theme().accent);
        });
        assert_eq!(
            *log.borrow(),
            vec![("before", 0), ("level-1", 1), ("level-2", 2), ("after", 0)]
        );
    }
}
