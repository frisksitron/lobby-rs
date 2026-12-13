//! OKLCH / OKLab color math, Colorize helpers, and #hex parsing/serde.

use gpui::{Hsla, Rgba, hsla};
use serde::{Deserialize, Deserializer, Serializer};

/// Color manipulation helpers on [`Hsla`].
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

pub(super) mod hex_hsla {
    use super::*;

    pub fn serialize<S: Serializer>(color: &Hsla, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&format_hex_color(*color))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Hsla, D::Error> {
        let s = String::deserialize(deserializer)?;
        parse_hex_color(&s).map_err(serde::de::Error::custom)
    }
}

pub(super) mod hex_opt {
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
    use super::*;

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
}
