//! Colour roles whose ink must survive the surfaces a control can stand on.

use gpui_kit::{App, Global, Hsla, Rgba};

use crate::kit::{Colorize as _, Theme};

pub(crate) const TEXT: f64 = 4.5;
pub(crate) const MARK: f64 = 3.;
const COLOUR_STEPS: u32 = 255;
const SAMPLES: usize = COLOUR_STEPS as usize + 1;
const FOCUS_ALPHA: u8 = 128;
pub(crate) const MENTION_FILL_OPACITY: f32 = 0.16;
pub(crate) const SHIMMER_LAYERS: usize = 12;
pub(crate) fn luminance(rgb: [f64; 3]) -> f64 {
    let [r, g, b] = rgb.map(|c| {
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

pub(crate) fn ratio(ink: [u8; 4], fill: [u8; 4]) -> f64 {
    let alpha = f64::from(ink[3]) / 255.;
    let rgb = |c: [u8; 4]| [c[0], c[1], c[2]].map(|v| f64::from(v) / 255.);
    let background = rgb(fill);
    let drawn = std::array::from_fn(|i| rgb(ink)[i] * alpha + background[i] * (1. - alpha));
    let rounded = drawn.map(|v| (v * 255.).round() / 255.);
    ratio_rgb(drawn, background).min(ratio_rgb(rounded, background))
}

pub(crate) fn ratio_rgb(ink: [f64; 3], fill: [f64; 3]) -> f64 {
    let (a, b) = (luminance(ink), luminance(fill));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// Raise alpha, then step toward black or white only as far as every fill needs.
pub(crate) fn raised(ink: [u8; 4], fills: &[[u8; 4]], floor: f64) -> [u8; 4] {
    raised_where(ink, floor, |candidate| {
        fills
            .iter()
            .map(|fill| ratio(candidate, *fill))
            .fold(f64::INFINITY, f64::min)
    })
}

pub(crate) fn raised_where(ink: [u8; 4], floor: f64, score: impl Fn([u8; 4]) -> f64) -> [u8; 4] {
    let mut fallback = ink;
    let mut best_score = score(ink);
    if best_score >= floor {
        return ink;
    }
    for alpha in u16::from(ink[3]) + 1..=255 {
        let candidate = [ink[0], ink[1], ink[2], alpha as u8];
        let value = score(candidate);
        if value >= floor {
            return candidate;
        }
        if value > best_score {
            fallback = candidate;
            best_score = value;
        }
    }
    let distance = |candidate: [u8; 4]| {
        (0..3)
            .map(|i| (i32::from(candidate[i]) - i32::from(ink[i])).pow(2))
            .sum::<i32>()
    };
    let mut best = None;
    for end in [0., 255.] {
        for step in 1..=COLOUR_STEPS {
            let amount = f64::from(step) / f64::from(COLOUR_STEPS);
            let candidate = std::array::from_fn(|i| {
                if i == 3 {
                    255
                } else {
                    (f64::from(ink[i]) * (1. - amount) + end * amount).round() as u8
                }
            });
            let value = score(candidate);
            if value > best_score {
                fallback = candidate;
                best_score = value;
            }
            if value >= floor {
                if best.is_none_or(|previous| distance(candidate) < distance(previous)) {
                    best = Some(candidate);
                }
                break;
            }
        }
    }
    best.unwrap_or(fallback)
}

pub(crate) fn bytes(ink: Hsla) -> [u8; 4] {
    let c = ink.to_rgb();
    [c.r, c.g, c.b, c.a].map(|v| (v * 255.).round() as u8)
}

pub(crate) fn colour(ink: [u8; 4]) -> Hsla {
    let [r, g, b, a] = ink.map(|v| f32::from(v) / 255.);
    Rgba { r, g, b, a }.into()
}

pub(super) fn key_ink(ink: Hsla, wash: Hsla, theme: &Theme) -> Hsla {
    use super::surface::chrome_tint;
    let tint = chrome_tint(theme);
    let darkest = gpui_kit::black().blend(tint);
    let lightest = gpui_kit::white().blend(tint);
    let fills = [
        theme.background,
        theme.popover,
        theme.sidebar,
        theme.accent,
        darkest,
        lightest,
    ]
    .map(|surface| bytes(surface.blend(wash)));
    colour(raised(bytes(ink), &fills, TEXT + 0.05))
}

/// Applied once with the look. Animation frames only index the sampled colours.
pub(crate) struct Colours {
    pub field_edge: Hsla,
    pub focus: Hsla,
    pub own_mention: Hsla,
    pub dnd_bar: Hsla,
    pub cached_dnd_bar: Hsla,
    pub offline_ring: Hsla,
    pub slider_track: Hsla,
    pub slider_pressed: Hsla,
    pub meter_unlit: Hsla,
    pub waiting_text: Hsla,
    pub picture_backdrop: Hsla,
    pub shimmer_band: Hsla,
    pub switch_tracks: [Hsla; SAMPLES],
    pub switch_thumbs: [Hsla; SAMPLES],
    pub new_labels: [Hsla; SAMPLES],
}

impl Global for Colours {}

impl Colours {
    pub(crate) fn new(theme: &Theme) -> Self {
        let pages = [theme.background, theme.sidebar, theme.popover].map(bytes);
        let surfaces = [
            theme.background,
            theme.sidebar,
            theme.popover,
            theme.sidebar_accent,
        ]
        .map(bytes);
        let raise = |ink, fills: &[[u8; 4]], floor| colour(raised(bytes(ink), fills, floor));
        let mark = |ink, fill| raise(ink, &[bytes(fill)], MARK);
        let mut focus = bytes(theme.ring);
        focus[3] = FOCUS_ALPHA;
        let off_thumb = theme.switch_thumb;
        let off_track = colour(raised_where(bytes(theme.switch), MARK, |track| {
            let thumb = bytes(off_thumb);
            let visible = surfaces
                .iter()
                .map(|page| ratio(track, *page).max(ratio(thumb, *page)))
                .fold(f64::INFINITY, f64::min);
            ratio(thumb, track).min(visible)
        }));
        let on_thumb = if ratio(bytes(off_thumb), bytes(theme.primary)) >= MARK {
            off_thumb
        } else {
            theme.primary_foreground
        };
        let slider_track = |alpha| {
            let ink = theme.tokens.slider_bar.opacity(alpha);
            colour(raised_where(bytes(ink), MARK, |candidate| {
                pages
                    .iter()
                    .map(|page| {
                        let track = colour(*page).blend(colour(candidate));
                        ratio(bytes(*theme.tokens.slider_bar), bytes(track))
                    })
                    .fold(f64::INFINITY, f64::min)
            }))
        };
        let backdrop = theme.background.darken(0.4);
        let shimmer = theme.foreground.mix_oklab(theme.background, 0.2);
        let shimmer = raise(
            shimmer,
            &[
                bytes(theme.background),
                bytes(theme.background.blend(theme.muted.opacity(0.5))),
            ],
            TEXT,
        );
        let peak: f32 = if theme.is_dark() { 0.6 } else { 0.75 };
        let layer_alpha = 1. - (1. - peak).powf(1. / SHIMMER_LAYERS as f32);
        Self {
            field_edge: raise(theme.input, &pages, MARK),
            focus: colour(raised(focus, &surfaces, MARK)),
            own_mention: raise(
                theme.foreground,
                &[bytes(
                    theme
                        .primary
                        .blend(gpui_kit::white().opacity(MENTION_FILL_OPACITY)),
                )],
                TEXT,
            ),
            dnd_bar: mark(theme.foreground, theme.red),
            cached_dnd_bar: mark(theme.foreground, theme.muted_foreground),
            offline_ring: raise(theme.muted_foreground.opacity(0.7), &surfaces, MARK),
            slider_track: slider_track(0.2),
            slider_pressed: slider_track(0.4),
            meter_unlit: mark(theme.muted, theme.primary),
            waiting_text: raise(theme.muted_foreground, &[bytes(backdrop)], TEXT),
            picture_backdrop: backdrop,
            shimmer_band: shimmer.opacity(layer_alpha),
            switch_tracks: std::array::from_fn(|i| {
                super::motion::mix(off_track, theme.primary, i as f32 / COLOUR_STEPS as f32)
            }),
            switch_thumbs: std::array::from_fn(|i| {
                super::motion::mix(off_thumb, on_thumb, i as f32 / COLOUR_STEPS as f32)
            }),
            new_labels: std::array::from_fn(|i| {
                let ink = super::motion::mix(
                    theme.danger,
                    theme.muted_foreground,
                    i as f32 / COLOUR_STEPS as f32,
                );
                raise(ink, &[bytes(theme.background), bytes(theme.sidebar)], TEXT)
            }),
        }
    }
}

pub(crate) fn colours(cx: &App) -> &Colours {
    cx.global::<Colours>()
}

pub(crate) fn sample(amount: f32) -> usize {
    (amount.clamp(0., 1.) * COLOUR_STEPS as f32).round() as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kit::ActiveTheme as _;
    use crate::ui::{
        Size, Variant,
        button::look,
        key::lip,
        surface::{
            chrome_secondary, chrome_tint, voice_control_active, voice_control_hover,
            voice_control_well, voice_group,
        },
    };

    #[gpui_kit::test]
    fn chrome_text_reads_over_a_white_desktop(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::appearance::apply(&lobby_client::Settings::default(), cx);
            let theme = cx.theme();
            let tint = chrome_tint(theme).to_rgb();
            let a = f64::from(tint.a);
            let lightest = [tint.r, tint.g, tint.b].map(|c| f64::from(c) * a + (1. - a));
            for ink in [theme.foreground, chrome_secondary()] {
                let ink = ink.to_rgb();
                assert_eq!(ink.a, 1.);
                let ratio = ratio_rgb([ink.r, ink.g, ink.b].map(f64::from), lightest);
                assert!(ratio >= TEXT, "chrome text contrast is {ratio:.2}:1");
            }
        });
    }

    #[gpui_kit::test]
    fn keys_read_on_the_page_and_over_the_chrome_range(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::appearance::apply(&lobby_client::Settings::default(), cx);
            let theme = cx.theme();
            let tint = chrome_tint(theme);
            let darkest = gpui_kit::black().blend(tint);
            let lightest = gpui_kit::white().blend(tint);
            let surfaces = [
                ("page", theme.background, false),
                ("popover", theme.popover, false),
                ("dark chrome", darkest, true),
                ("light chrome", lightest, true),
            ];
            for variant in [
                Variant::Other,
                Variant::Main,
                Variant::Destructive,
                Variant::Quiet,
            ] {
                let look = look(variant, Size::Page, cx);
                let states = [
                    ("rest", look.paint),
                    ("hover", look.hover),
                    ("pressed", look.active),
                    ("selected", look.selected),
                    ("unavailable", look.disabled),
                ];
                for (surface_name, surface, chrome) in surfaces {
                    for (state, paint) in states {
                        let label = format!("{variant:?} {state} on {surface_name}");
                        let fill = paint.bg.as_solid().unwrap();
                        let face = surface.blend(fill);
                        let text = ratio(bytes(paint.fg), bytes(face));
                        if variant != Variant::Quiet || state != "unavailable" {
                            assert!(text >= TEXT, "{label} label is {text:.2}:1");
                        }
                        if variant == Variant::Other && matches!(state, "selected" | "unavailable")
                        {
                            for ink in [theme.danger, theme.link] {
                                let ink = key_ink(ink, fill, theme);
                                let icon = ratio(bytes(ink), bytes(face));
                                assert!(icon >= TEXT, "{label} icon is {icon:.2}:1");
                            }
                        }
                        if state == "rest" && variant != Variant::Quiet {
                            let rim = ratio(bytes(face.blend(paint.edge.unwrap())), bytes(surface));
                            assert!(rim >= MARK, "{label} outer edge is {rim:.2}:1");
                        }
                        if state == "rest" && variant == Variant::Other {
                            let raised = ratio(bytes(fill), bytes(surface));
                            assert!(raised >= 1.5, "{label} face is {raised:.2}:1");
                            let wall = lip(paint.bg, chrome, cx).to_rgb();
                            let base = surface.to_rgb();
                            let luma = |c: Rgba| luminance([c.r, c.g, c.b].map(f64::from));
                            assert!(luma(wall) < luma(base), "{label} lip is too light");
                        }
                    }
                }
            }
            let quiet = look(Variant::Quiet, Size::Bar, cx);
            for surface in [darkest, lightest, theme.sidebar] {
                let voice = surface.blend(voice_group());
                let well = voice.blend(voice_control_well());
                for (paint, ink) in [
                    (quiet.paint, theme.foreground),
                    (quiet.hover, theme.foreground),
                    (quiet.active, theme.foreground),
                    (quiet.disabled, chrome_secondary()),
                ] {
                    let fill = bytes(voice.blend(paint.bg.as_solid().unwrap()));
                    let label = ratio(bytes(ink), fill);
                    assert!(label >= TEXT, "Join Voice text and phone are {label:.2}:1");
                    let ring = ratio(bytes(crate::ui::voice_join_ring(cx)), fill);
                    assert!(ring >= MARK, "Join Voice ring is {ring:.2}:1");
                }
                for wash in [
                    theme.transparent,
                    voice_control_hover(),
                    voice_control_active(),
                ] {
                    let fill = bytes(well.blend(wash));
                    for ink in [theme.secondary_foreground, theme.link] {
                        let icon = ratio(bytes(ink), fill);
                        assert!(icon >= MARK, "Voice control well icon is {icon:.2}:1");
                    }
                }
                for (bg, ink) in [
                    (theme.button_danger, theme.button_danger_foreground),
                    (theme.button_danger_hover, theme.button_danger_foreground),
                    (theme.button_danger_active, theme.button_danger_foreground),
                    (theme.button_primary, theme.button_primary_foreground),
                    (theme.button_primary_hover, theme.button_primary_foreground),
                    (theme.button_primary_active, theme.button_primary_foreground),
                ] {
                    let icon = ratio(bytes(ink), bytes(well.blend(bg)));
                    assert!(icon >= MARK, "Voice semantic control icon is {icon:.2}:1");
                }
            }
        });
    }

    #[gpui_kit::test]
    fn look_json_text_and_mark_pairs_meet_wcag_aa(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::appearance::apply(&lobby_client::Settings::default(), cx);
            let theme = cx.theme();
            let derived = colours(cx);

            let check = |name: &str, ink: Hsla, surface: Hsla, floor: f64| {
                let got = ratio(bytes(ink), bytes(surface));
                assert!(
                    got >= floor,
                    "{name} contrast is {got:.2}:1 (needs >= {floor:.1}:1)"
                );
            };

            let surfaces = [
                ("background", theme.background),
                ("sidebar", theme.sidebar),
                ("popover", theme.popover),
                ("accent", theme.accent),
                ("muted", theme.muted),
                ("list_hover", theme.list_hover),
                ("title_bar", theme.title_bar),
            ];
            let inks = [
                ("body", theme.foreground),
                ("muted", theme.muted_foreground),
                ("secondary", theme.secondary_foreground),
                ("destructive", theme.danger),
                ("link", theme.link),
                ("link.hover", theme.link_hover),
                ("link.active", theme.link_active),
            ];
            for (surface_name, surface) in surfaces {
                for (ink_name, ink) in inks {
                    check(
                        &format!("{ink_name} text on {surface_name}"),
                        ink,
                        surface,
                        TEXT,
                    );
                }
            }

            let paired_text = [
                ("popover text", theme.popover_foreground, theme.popover),
                ("sidebar text", theme.sidebar_foreground, theme.sidebar),
                (
                    "sidebar accent text",
                    theme.sidebar_accent_foreground,
                    theme.sidebar_accent,
                ),
                (
                    "sidebar primary text",
                    theme.sidebar_primary_foreground,
                    theme.sidebar_primary,
                ),
                ("accent text", theme.accent_foreground, theme.accent),
                ("primary rest", theme.primary_foreground, theme.primary),
                (
                    "primary hover",
                    theme.primary_foreground,
                    theme.primary_hover,
                ),
                (
                    "primary active",
                    theme.primary_foreground,
                    theme.primary_active,
                ),
                (
                    "button primary rest",
                    theme.button_primary_foreground,
                    theme.button_primary,
                ),
                (
                    "button primary hover",
                    theme.button_primary_foreground,
                    theme.button_primary_hover,
                ),
                (
                    "button primary active",
                    theme.button_primary_foreground,
                    theme.button_primary_active,
                ),
                (
                    "button danger rest",
                    theme.button_danger_foreground,
                    theme.button_danger,
                ),
                (
                    "button danger hover",
                    theme.button_danger_foreground,
                    theme.button_danger_hover,
                ),
                (
                    "button danger active",
                    theme.button_danger_foreground,
                    theme.button_danger_active,
                ),
                ("button rest", theme.button_foreground, theme.button),
                ("button hover", theme.button_foreground, theme.button_hover),
                (
                    "button active",
                    theme.button_foreground,
                    theme.button_active,
                ),
                (
                    "secondary rest",
                    theme.secondary_foreground,
                    theme.secondary,
                ),
                (
                    "secondary hover",
                    theme.secondary_foreground,
                    theme.secondary_hover,
                ),
                (
                    "secondary active",
                    theme.secondary_foreground,
                    theme.secondary_active,
                ),
                ("danger badge", theme.danger_foreground, theme.danger),
                (
                    "danger badge hover",
                    theme.danger_foreground,
                    theme.danger_hover,
                ),
                (
                    "danger badge active",
                    theme.danger_foreground,
                    theme.danger_active,
                ),
                ("success badge", theme.success_foreground, theme.success),
                ("warning badge", theme.warning_foreground, theme.warning),
                ("info badge", theme.info_foreground, theme.info),
            ];
            for (name, ink, bg) in paired_text {
                check(name, ink, bg, TEXT);
            }

            let normal_and_elevated = [
                ("background", theme.background),
                ("sidebar", theme.sidebar),
                ("popover", theme.popover),
                ("accent", theme.accent),
            ];
            for (surface_name, surface) in normal_and_elevated {
                for (mark_name, mark) in [
                    ("ring", theme.ring),
                    ("caret", theme.caret),
                    ("danger mark", theme.danger),
                    ("success mark", theme.success),
                    ("warning mark", theme.warning),
                    ("info mark", theme.info),
                ] {
                    check(
                        &format!("{mark_name} on {surface_name}"),
                        mark,
                        surface,
                        MARK,
                    );
                }
            }

            for (surface_name, surface) in [
                ("background", theme.background),
                ("sidebar", theme.sidebar),
                ("popover", theme.popover),
            ] {
                check(
                    &format!("field_edge on {surface_name}"),
                    derived.field_edge,
                    surface,
                    MARK,
                );
            }
            for (surface_name, surface) in [
                ("background", theme.background),
                ("sidebar", theme.sidebar),
                ("popover", theme.popover),
                ("sidebar_accent", theme.sidebar_accent),
            ] {
                check(
                    &format!("focus ring on {surface_name}"),
                    derived.focus,
                    surface,
                    MARK,
                );
                check(
                    &format!("offline_ring on {surface_name}"),
                    derived.offline_ring,
                    surface,
                    MARK,
                );
            }
            check("dnd_bar on red", derived.dnd_bar, theme.red, MARK);
            check(
                "cached_dnd_bar on muted_foreground",
                derived.cached_dnd_bar,
                theme.muted_foreground,
                MARK,
            );
            check(
                "meter_unlit vs primary",
                derived.meter_unlit,
                theme.primary,
                MARK,
            );
            check(
                "own_mention on mention fill",
                derived.own_mention,
                theme
                    .primary
                    .blend(gpui_kit::white().opacity(MENTION_FILL_OPACITY)),
                TEXT,
            );
            check(
                "waiting_text on picture_backdrop",
                derived.waiting_text,
                derived.picture_backdrop,
                TEXT,
            );
            check(
                "switch thumb on off track",
                derived.switch_thumbs[0],
                derived.switch_tracks[0],
                MARK,
            );
            check(
                "switch thumb on on track",
                derived.switch_thumbs[SAMPLES - 1],
                derived.switch_tracks[SAMPLES - 1],
                MARK,
            );
            for (i, &ink) in derived.new_labels.iter().enumerate() {
                check(
                    &format!("new_labels[{i}] on background"),
                    ink,
                    theme.background,
                    TEXT,
                );
                check(
                    &format!("new_labels[{i}] on sidebar"),
                    ink,
                    theme.sidebar,
                    TEXT,
                );
            }
        });
    }
}
