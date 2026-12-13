//! Lobby's self-owned dark theme, color math, and semantic washes.
//!
//! `Theme` dereferences to `ThemeColor` so views read `cx.theme().background`,
//! `cx.theme().foreground`, and every other palette slot directly.

mod color;
pub use color::{Colorize, oklch};

use std::{collections::BTreeMap, ops::Deref, rc::Rc, time::Duration};

use gpui::{App, FontWeight, Global, Hsla, Pixels, Rems, SharedString, hsla, px, rems, rgb, rgba};

use crate::ui::motion::Easing;

const BASE_REM: f32 = 16.;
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

/// Spring timing parameters stored on [`ThemeMotion`].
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

/// Motion timing settings configured on [`Theme`].
#[derive(Debug, Clone)]
pub struct ThemeMotion {
    pub duration_fast: Duration,
    pub duration_normal: Duration,
    pub duration_slow: Duration,
    pub easing_enter: Easing,
    pub easing_exit: Easing,
    pub easing_move: Easing,
    pub distance_short: Rems,
    pub spring_control: SpringSpec,
}

impl Default for ThemeMotion {
    fn default() -> Self {
        Self {
            duration_fast: Duration::from_millis(100),
            duration_normal: Duration::from_millis(150),
            duration_slow: Duration::from_millis(250),
            easing_enter: Easing::EaseOut,
            easing_exit: Easing::EaseOut,
            easing_move: Easing::EaseInOut,
            distance_short: rems(4. / BASE_REM),
            spring_control: SpringSpec::new(Duration::from_millis(126)),
        }
    }
}

/// Style for a single syntax highlight token.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SyntaxStyle {
    pub color: Option<Hsla>,
    pub italic: bool,
    pub font_weight: Option<u16>,
}

impl SyntaxStyle {
    fn color(hex: u32) -> Self {
        Self {
            color: Some(rgb(hex).into()),
            italic: false,
            font_weight: None,
        }
    }

    pub fn is_italic(&self) -> bool {
        self.italic
    }

    pub fn weight(&self) -> Option<FontWeight> {
        self.font_weight.map(|w| FontWeight(f32::from(w)))
    }
}

/// Code-block syntax highlight palette.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HighlightTheme {
    pub editor_foreground: Option<Hsla>,
    pub syntax: BTreeMap<&'static str, SyntaxStyle>,
}

impl HighlightTheme {
    /// Built-in Lobby dark code-block syntax palette.
    pub fn dark() -> Self {
        let mut syntax = BTreeMap::new();
        for (name, hex) in [
            ("attribute", 0xe5c890),
            ("boolean", 0xf2a66b),
            ("comment", 0xa19489),
            ("comment.doc", 0xa19489),
            ("constant", 0xf2a66b),
            ("constructor", 0xc3b0fd),
            ("embedded", 0xeef0f6),
            ("function", 0xf0c27a),
            ("keyword", 0xd7a4e8),
            ("link_text", 0xc3b0fd),
            ("number", 0xf2a66b),
            ("property", 0xe4d2ad),
            ("string", 0xa8cf8a),
            ("string.escape", 0x8fc7a0),
            ("string.regex", 0x8fc7a0),
            ("string.special", 0x8fc7a0),
            ("string.special.symbol", 0x8fc7a0),
            ("tag", 0xe8a27c),
            ("text.literal", 0xa8cf8a),
            ("type", 0xc3b0fd),
            ("variable.special", 0xf2947b),
        ] {
            syntax.insert(name, SyntaxStyle::color(hex));
        }
        syntax.insert(
            "emphasis",
            SyntaxStyle {
                color: None,
                italic: true,
                font_weight: None,
            },
        );
        syntax.insert(
            "emphasis.strong",
            SyntaxStyle {
                color: None,
                italic: false,
                font_weight: Some(700),
            },
        );
        syntax.insert(
            "link_uri",
            SyntaxStyle {
                color: Some(rgb(0xa39486).into()),
                italic: true,
                font_weight: None,
            },
        );
        syntax.insert(
            "title",
            SyntaxStyle {
                color: Some(rgb(0xf0c27a).into()),
                italic: false,
                font_weight: Some(600),
            },
        );
        Self {
            editor_foreground: Some(rgb(0xeef0f6).into()),
            syntax,
        }
    }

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
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThemeColor {
    pub background: Hsla,
    pub foreground: Hsla,
    pub border: Hsla,
    pub input: Hsla,
    pub ring: Hsla,
    pub caret: Hsla,
    pub selection: Hsla,
    pub overlay: Hsla,
    /// Solid fill shown behind a Member banner when no custom picture is set.
    pub banner_default: Hsla,

    pub muted: Hsla,
    pub muted_foreground: Hsla,
    pub accent: Hsla,
    pub accent_foreground: Hsla,
    pub list_hover: Hsla,

    pub title_bar: Hsla,
    pub title_bar_border: Hsla,
    pub popover: Hsla,
    pub popover_foreground: Hsla,
    pub sidebar: Hsla,
    pub sidebar_foreground: Hsla,
    pub sidebar_border: Hsla,
    pub sidebar_accent: Hsla,
    pub sidebar_accent_foreground: Hsla,
    pub sidebar_primary: Hsla,
    pub sidebar_primary_foreground: Hsla,

    pub button: Hsla,
    pub button_hover: Hsla,
    pub button_active: Hsla,
    pub button_foreground: Hsla,
    pub secondary: Hsla,
    pub secondary_hover: Hsla,
    pub secondary_active: Hsla,
    pub secondary_foreground: Hsla,

    pub primary: Hsla,
    pub primary_hover: Hsla,
    pub primary_active: Hsla,
    pub primary_foreground: Hsla,
    pub button_primary: Hsla,
    pub button_primary_hover: Hsla,
    pub button_primary_active: Hsla,
    pub button_primary_foreground: Hsla,

    pub link: Hsla,
    pub link_hover: Hsla,
    pub link_active: Hsla,

    pub danger: Hsla,
    pub danger_hover: Hsla,
    pub danger_active: Hsla,
    pub danger_foreground: Hsla,
    pub button_danger: Hsla,
    pub button_danger_hover: Hsla,
    pub button_danger_active: Hsla,
    pub button_danger_foreground: Hsla,

    pub success: Hsla,
    pub success_foreground: Hsla,
    pub warning: Hsla,
    pub warning_foreground: Hsla,
    pub info: Hsla,
    pub info_foreground: Hsla,

    pub switch: Hsla,
    pub switch_thumb: Hsla,
    pub scrollbar: Hsla,
    pub scrollbar_thumb: Hsla,
    pub scrollbar_thumb_hover: Hsla,

    pub red: Hsla,
    pub green: Hsla,
    pub blue: Hsla,
    pub yellow: Hsla,
    pub magenta: Hsla,
    pub cyan: Hsla,

    pub transparent: Hsla,
    pub description_list_label: Hsla,
    pub description_list_label_foreground: Hsla,
    pub table_head: Hsla,
    pub table_head_foreground: Hsla,
    pub table_hover: Hsla,
    pub slider_bar: Hsla,
    pub slider_thumb: Hsla,

    /// Explicit hover state wash over neutral surfaces.
    pub hover_wash: Hsla,
    /// Explicit press state wash over neutral surfaces.
    pub press_wash: Hsla,
    /// Solid muted fill for disabled controls (replaces `.opacity(...)` on the whole control).
    pub disabled_surface: Hsla,
    /// Solid subdued ink for disabled labels that stays distinct without dropping contrast.
    pub disabled_foreground: Hsla,
}

impl ThemeColor {
    /// Lobby's built-in dark palette.
    pub fn dark() -> Self {
        let background: Hsla = rgb(0x0b0e17).into();
        let foreground: Hsla = rgb(0xeef0f6).into();
        let muted: Hsla = rgb(0x1d202d).into();
        let muted_foreground: Hsla = rgb(0xa8acbb).into();
        let list_hover: Hsla = rgb(0x1f2230).into();
        let primary: Hsla = rgb(0x58359d).into();
        let primary_hover: Hsla = rgb(0x6441ae).into();
        let primary_active: Hsla = rgb(0x4c2c8b).into();
        let primary_foreground: Hsla = rgb(0xeef0f6).into();
        let switch_thumb: Hsla = rgb(0xeef0f6).into();

        Self {
            background,
            foreground,
            border: rgba(0xffffff14).into(),
            input: rgba(0xffffff29).into(),
            ring: rgb(0xc3b0fd).into(),
            caret: rgb(0xc3b0fd).into(),
            selection: rgba(0xc3b0fd4d).into(),
            overlay: rgba(0x05060c99).into(),
            banner_default: rgb(0x2d3047).into(),

            muted,
            muted_foreground,
            accent: rgb(0x272a39).into(),
            accent_foreground: rgb(0xeef0f6).into(),
            list_hover,

            title_bar: rgb(0x1a1c2c).into(),
            title_bar_border: rgba(0x00000000).into(),
            popover: rgb(0x1a1d2a).into(),
            popover_foreground: rgb(0xeef0f6).into(),
            sidebar: rgb(0x1a1c2c).into(),
            sidebar_foreground: rgb(0xeef0f6).into(),
            sidebar_border: rgba(0xffffff14).into(),
            sidebar_accent: rgb(0x35275f).into(),
            sidebar_accent_foreground: rgb(0xeef0f6).into(),
            sidebar_primary: rgb(0x58359d).into(),
            sidebar_primary_foreground: rgb(0xeef0f6).into(),

            button: rgb(0x272a39).into(),
            button_hover: rgb(0x323646).into(),
            button_active: rgb(0x3c4052).into(),
            button_foreground: rgb(0xeef0f6).into(),
            secondary: rgb(0x272a39).into(),
            secondary_hover: rgb(0x323646).into(),
            secondary_active: rgb(0x3c4052).into(),
            secondary_foreground: rgb(0xeef0f6).into(),

            primary,
            primary_hover,
            primary_active,
            primary_foreground,
            button_primary: primary,
            button_primary_hover: primary_hover,
            button_primary_active: primary_active,
            button_primary_foreground: primary_foreground,

            link: rgb(0xc3b0fd).into(),
            link_hover: rgb(0xd4c6ff).into(),
            link_active: rgb(0xb09bee).into(),

            danger: rgb(0xff7485).into(),
            danger_hover: rgb(0xff8c98).into(),
            danger_active: rgb(0xf26074).into(),
            danger_foreground: rgb(0x250e10).into(),
            button_danger: rgb(0x4d1b21).into(),
            button_danger_hover: rgb(0x5d232b).into(),
            button_danger_active: rgb(0x6d2b33).into(),
            button_danger_foreground: rgb(0xff99a3).into(),

            success: rgb(0x5edb81).into(),
            success_foreground: rgb(0x071b0c).into(),
            warning: rgb(0xfaab3f).into(),
            warning_foreground: rgb(0x211201).into(),
            info: rgb(0xc3b0fd).into(),
            info_foreground: rgb(0x171226).into(),

            switch: rgb(0x3c4052).into(),
            switch_thumb,
            scrollbar: rgba(0x0b0e1700).into(),
            scrollbar_thumb: rgba(0xffffff33).into(),
            scrollbar_thumb_hover: rgba(0xffffff55).into(),

            red: rgb(0xff645f).into(),
            green: rgb(0x5edb81).into(),
            blue: rgb(0x82b9f2).into(),
            yellow: rgb(0xf2ce59).into(),
            magenta: rgb(0xe19ae5).into(),
            cyan: rgb(0x6fd4d4).into(),

            transparent: hsla(0., 0., 0., 0.),
            description_list_label: muted,
            description_list_label_foreground: muted_foreground,
            table_head: muted,
            table_head_foreground: muted_foreground,
            table_hover: list_hover,
            slider_bar: primary,
            slider_thumb: switch_thumb,

            hover_wash: foreground.alpha(0.06),
            press_wash: foreground.alpha(0.11),
            disabled_surface: muted.mix_oklab(background, 0.5),
            disabled_foreground: muted_foreground.mix_oklab(background, 0.85),
        }
    }
}

impl Default for ThemeColor {
    fn default() -> Self {
        Self::dark()
    }
}

/// Application-wide active theme stored as a GPUI [`Global`].
#[derive(Debug, Clone)]
pub struct Theme {
    pub colors: ThemeColor,
    pub highlight_theme: Rc<HighlightTheme>,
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
        Self {
            colors: ThemeColor::dark(),
            highlight_theme: Rc::new(HighlightTheme::dark()),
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
        }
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

    /// Mutates the global [`Theme`].
    pub fn update(cx: &mut App, f: impl FnOnce(&mut Self)) {
        Self::init(cx);
        f(cx.global_mut::<Self>());
    }

    pub const fn is_dark(&self) -> bool {
        true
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
}

#[cfg(test)]
mod tests {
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
    fn dark_theme_meets_wcag_aa_on_normal_and_overlay_surfaces() {
        let theme = Theme::default();
        assert!(theme.is_dark());
        assert!(theme.highlight_theme.style_for("keyword").is_some());
        assert!(theme.highlight_theme.style_for("comment.doc").is_some());

        let surfaces = [
            ("background", theme.background),
            ("popover", theme.popover),
            ("accent", theme.accent),
            ("disabled_surface", theme.disabled_surface),
            ("input_background", theme.input_background()),
        ];
        for (ink_name, ink) in [
            ("foreground", theme.foreground),
            ("muted_foreground", theme.muted_foreground),
        ] {
            let got = contrast_ratio(ink, theme.banner_default);
            assert!(
                got >= 4.5,
                "{ink_name} on banner_default is {got:.2}:1 (needs >= 4.5:1)"
            );
        }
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

        for (name, base) in [
            ("background", theme.background),
            ("popover", theme.popover),
            ("accent", theme.accent),
        ] {
            for (wash_name, wash) in [
                ("hover_wash", theme.hover_wash),
                ("press_wash", theme.press_wash),
            ] {
                let washed = base.blend(wash);
                let got = contrast_ratio(theme.foreground, washed);
                assert!(
                    got >= 4.5,
                    "foreground on {name} + {wash_name} is {got:.2}:1"
                );
            }
        }
    }
}
