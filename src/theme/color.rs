//! RGB colors: parsing, mixing and the xterm palette.

use ratatui::style::Color;
use serde::{Deserialize, Serialize};

/// Compact 24-bit RGB color tuple matching upstream `oh-my-soup` truecolor tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RgbColor(pub u8, pub u8, pub u8);

impl RgbColor {
    /// Construct an RGB color from components.
    pub const fn new(red: u8, green: u8, blue: u8) -> Self {
        Self(red, green, blue)
    }

    /// Convert into `ratatui::style::Color::Rgb`.
    pub const fn to_ratatui(self) -> Color {
        Color::Rgb(self.0, self.1, self.2)
    }

    /// Parse `#rrggbb` or `#rgb` hex color string.
    pub fn from_hex(raw: &str) -> Option<Self> {
        let hex = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
        if !hex.is_ascii() {
            return None;
        }
        match hex.len() {
            6 => {
                let red = u8::from_str_radix(hex.get(0..2)?, 16).ok()?;
                let green = u8::from_str_radix(hex.get(2..4)?, 16).ok()?;
                let blue = u8::from_str_radix(hex.get(4..6)?, 16).ok()?;
                Some(Self(red, green, blue))
            }
            3 => {
                let red = u8::from_str_radix(hex.get(0..1)?, 16).ok()?;
                let green = u8::from_str_radix(hex.get(1..2)?, 16).ok()?;
                let blue = u8::from_str_radix(hex.get(2..3)?, 16).ok()?;
                Some(Self(red * 17, green * 17, blue * 17))
            }
            _ => None,
        }
    }

    /// Format as lowercase `#rrggbb`.
    pub fn to_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.0, self.1, self.2)
    }

    /// Linearly interpolate toward pure white (`#ffffff`) by `intensity` in `[0.0, 1.0]`,
    /// matching `towardWhite` in `pixel-logo.ts`.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "interpolating u8 channels by a share in 0..=1 stays within 0..=255"
    )]
    pub fn toward_white(self, intensity: f64) -> Self {
        let share = intensity.clamp(0.0, 1.0);
        let red = (f64::from(self.0) + (255.0 - f64::from(self.0)) * share).round() as u8;
        let green = (f64::from(self.1) + (255.0 - f64::from(self.1)) * share).round() as u8;
        let blue = (f64::from(self.2) + (255.0 - f64::from(self.2)) * share).round() as u8;
        Self(red, green, blue)
    }

    /// Linearly mix `self` toward `other` by `share` in `[0.0, 1.0]`, matching `mixHex` in `assistant.ts`.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "interpolating u8 channels by a share in 0..=1 stays within 0..=255"
    )]
    pub fn mix(self, other: Self, share: f64) -> Self {
        let ratio = share.clamp(0.0, 1.0);
        let red =
            (f64::from(self.0) + (f64::from(other.0) - f64::from(self.0)) * ratio).round() as u8;
        let green =
            (f64::from(self.1) + (f64::from(other.1) - f64::from(self.1)) * ratio).round() as u8;
        let blue =
            (f64::from(self.2) + (f64::from(other.2) - f64::from(self.2)) * ratio).round() as u8;
        Self(red, green, blue)
    }

    /// Dim saturation/value in HSV space (`s *= s_scale`, `v *= v_scale`), matching `adjustHsv` in `top.ts`.
    pub fn dim_hsv(self, s_scale: f64, v_scale: f64) -> Self {
        let red = f64::from(self.0) / 255.0;
        let green = f64::from(self.1) / 255.0;
        let blue = f64::from(self.2) / 255.0;
        let max = red.max(green).max(blue);
        let min = red.min(green).min(blue);
        let delta = max - min;

        let hue = if delta <= f64::EPSILON {
            0.0
        } else if (max - red).abs() <= f64::EPSILON {
            60.0 * (((green - blue) / delta).rem_euclid(6.0))
        } else if (max - green).abs() <= f64::EPSILON {
            60.0 * (((blue - red) / delta) + 2.0)
        } else {
            60.0 * (((red - green) / delta) + 4.0)
        };
        let saturation = if max <= f64::EPSILON {
            0.0
        } else {
            delta / max
        };

        let dim_saturation = (saturation * s_scale).clamp(0.0, 1.0);
        let dim_value = (max * v_scale).clamp(0.0, 1.0);
        Self::from_hsv(hue, dim_saturation, dim_value)
    }

    /// Construct RGB from HSV (`h` in `[0, 360)`, `s` in `[0, 1]`, `v` in `[0, 1]`).
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "each channel is clamped to 0..=255 before the cast"
    )]
    pub fn from_hsv(angle: f64, saturation: f64, value: f64) -> Self {
        let hue = angle.rem_euclid(360.0);
        let chroma = value * saturation;
        let x = chroma * (1.0 - ((hue / 60.0).rem_euclid(2.0) - 1.0).abs());
        let floor = value - chroma;
        let (r1, g1, b1) = if hue < 60.0 {
            (chroma, x, 0.0)
        } else if hue < 120.0 {
            (x, chroma, 0.0)
        } else if hue < 180.0 {
            (0.0, chroma, x)
        } else if hue < 240.0 {
            (0.0, x, chroma)
        } else if hue < 300.0 {
            (x, 0.0, chroma)
        } else {
            (chroma, 0.0, x)
        };
        Self(
            ((r1 + floor) * 255.0).round().clamp(0.0, 255.0) as u8,
            ((g1 + floor) * 255.0).round().clamp(0.0, 255.0) as u8,
            ((b1 + floor) * 255.0).round().clamp(0.0, 255.0) as u8,
        )
    }

    /// Construct RGB from HSL (`h` in `[0, 360)`, `s` in `[0, 1]`, `l` in `[0, 1]`),
    /// used for the rainbow `NEW!` badge in `welcome.ts`.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "each channel is clamped to 0..=255 before the cast"
    )]
    pub fn from_hsl(angle: f64, saturation: f64, lightness: f64) -> Self {
        let hue = angle.rem_euclid(360.0);
        let chroma = (1.0 - (2.0 * lightness - 1.0).abs()) * saturation;
        let x = chroma * (1.0 - ((hue / 60.0).rem_euclid(2.0) - 1.0).abs());
        let floor = lightness - chroma / 2.0;
        let (r1, g1, b1) = if hue < 60.0 {
            (chroma, x, 0.0)
        } else if hue < 120.0 {
            (x, chroma, 0.0)
        } else if hue < 180.0 {
            (0.0, chroma, x)
        } else if hue < 240.0 {
            (0.0, x, chroma)
        } else if hue < 300.0 {
            (x, 0.0, chroma)
        } else {
            (chroma, 0.0, x)
        };
        Self(
            ((r1 + floor) * 255.0).round().clamp(0.0, 255.0) as u8,
            ((g1 + floor) * 255.0).round().clamp(0.0, 255.0) as u8,
            ((b1 + floor) * 255.0).round().clamp(0.0, 255.0) as u8,
        )
    }
}

/// Convert an xterm 256-color index (`0..=255`) into 24-bit RGB.
pub const fn xterm_256_to_rgb(idx: u8) -> RgbColor {
    match idx {
        0 => RgbColor::new(0x00, 0x00, 0x00),
        1 => RgbColor::new(0x80, 0x00, 0x00),
        2 => RgbColor::new(0x00, 0x80, 0x00),
        3 => RgbColor::new(0x80, 0x80, 0x00),
        4 => RgbColor::new(0x00, 0x00, 0x80),
        5 => RgbColor::new(0x80, 0x00, 0x80),
        6 => RgbColor::new(0x00, 0x80, 0x80),
        7 => RgbColor::new(0xc0, 0xc0, 0xc0),
        8 => RgbColor::new(0x80, 0x80, 0x80),
        9 => RgbColor::new(0xff, 0x00, 0x00),
        10 => RgbColor::new(0x00, 0xff, 0x00),
        11 => RgbColor::new(0xff, 0xff, 0x00),
        12 => RgbColor::new(0x00, 0x00, 0xff),
        13 => RgbColor::new(0xff, 0x00, 0xff),
        14 => RgbColor::new(0x00, 0xff, 0xff),
        15 => RgbColor::new(0xff, 0xff, 0xff),
        16..=231 => {
            let n = idx - 16;
            let ri = n / 36;
            let gi = (n / 6) % 6;
            let bi = n % 6;
            let red = if ri == 0 { 0 } else { 55 + 40 * ri };
            let green = if gi == 0 { 0 } else { 55 + 40 * gi };
            let blue = if bi == 0 { 0 } else { 55 + 40 * bi };
            RgbColor::new(red, green, blue)
        }
        232..=255 => {
            let gray = 8 + 10 * (idx - 232);
            RgbColor::new(gray, gray, gray)
        }
    }
}
