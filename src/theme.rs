//! Authentic `oh-my-soup` Theme & Symbol Preset Engine (`dark.json`, `light.json`,
//! `alabaster`, `amethyst`, custom JSON themes, and `symbols.json` presets).

use std::collections::BTreeMap;

use ratatui::style::Color;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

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

/// Errors returned when parsing a custom `oh-my-soup` theme JSON document.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ThemeError {
    #[error("invalid theme JSON: {0}")]
    Json(String),
    #[error("missing required theme field `{0}`")]
    MissingField(String),
    #[error("invalid color token `{key}` value `{value}`")]
    InvalidColor { key: String, value: String },
}

/// Reasoning effort level controlling the status bar pie glyph and composer border color.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ThinkingEffort {
    Off,
    Minimal,
    Low,
    Medium,
    #[default]
    High,
    Xhigh,
    Max,
}

impl ThinkingEffort {
    /// Parse a reasoning effort name (`off`, `minimal`, `low`, `medium`, `high`, `xhigh`, `max`).
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "off" | "none" => Some(Self::Off),
            "min" | "minimal" => Some(Self::Minimal),
            "low" => Some(Self::Low),
            "med" | "medium" => Some(Self::Medium),
            "high" => Some(Self::High),
            "xhigh" | "xhi" => Some(Self::Xhigh),
            "max" => Some(Self::Max),
            _ => None,
        }
    }

    /// Cycle to the next reasoning effort (`Shift+Tab`).
    pub const fn cycle_next(self) -> Self {
        match self {
            Self::Off => Self::Minimal,
            Self::Minimal => Self::Low,
            Self::Low => Self::Medium,
            Self::Medium => Self::High,
            Self::High => Self::Xhigh,
            Self::Xhigh => Self::Max,
            Self::Max => Self::Off,
        }
    }

    /// Canonical label name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Minimal => "minimal",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Xhigh => "xhigh",
            Self::Max => "max",
        }
    }
}

/// Symbol preset (`unicode` default, `nerd`, `ascii`) from `symbols.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SymbolPreset {
    #[default]
    Unicode,
    Nerd,
    Ascii,
}

impl SymbolPreset {
    /// Parse preset name (`unicode`, `nerd`, `ascii`).
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "unicode" => Some(Self::Unicode),
            "nerd" => Some(Self::Nerd),
            "ascii" => Some(Self::Ascii),
            _ => None,
        }
    }

    /// Return the static symbol table for this preset.
    pub const fn symbols(self) -> &'static SymbolTable {
        match self {
            Self::Unicode => &UNICODE_SYMBOLS,
            Self::Nerd => &NERD_SYMBOLS,
            Self::Ascii => &ASCII_SYMBOLS,
        }
    }
}

/// Rounded/sharp box drawing glyphs for a symbol preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoxGlyphs {
    pub top_left: &'static str,
    pub top_right: &'static str,
    pub bottom_left: &'static str,
    pub bottom_right: &'static str,
    pub horizontal: &'static str,
    pub vertical: &'static str,
    pub tee_right: &'static str,
    pub tee_left: &'static str,
    pub dotted_horizontal: &'static str,
}

/// Complete symbol table for one `SymbolPreset` matching `packages/tui/src/theme/data/symbols.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SymbolTable {
    pub oms: &'static str,
    pub folder: &'static str,
    pub scratch_folder: &'static str,
    pub git: &'static str,
    pub esc: &'static str,
    pub throughput: &'static str,
    pub shield: &'static str,
    pub settings: &'static str,
    pub powerline_left: &'static str,
    pub powerline_right: &'static str,
    pub powerline_thin_left: &'static str,
    pub powerline_thin_right: &'static str,
    pub powerline_cap_left: &'static str,
    pub context_speculation: &'static str,
    pub context_compaction: &'static str,
    pub context_shrink: &'static str,
    pub status_success: &'static str,
    pub status_error: &'static str,
    pub status_warning: &'static str,
    pub status_running: &'static str,
    pub status_pending: &'static str,
    pub nav_cursor: &'static str,
    pub bullet: &'static str,
    pub quote_border: &'static str,
    pub bracket_left: &'static str,
    pub bracket_right: &'static str,
    pub dot_sep: &'static str,
    pub box_round: BoxGlyphs,
    pub thinking_pies: [&'static str; 7],
    pub status_spinners: &'static [&'static str],
    pub pulse_frames: &'static [&'static str],
}

impl SymbolTable {
    /// Thinking effort pie icon (`○`, `◔`, `◑`, `◒`, `◕`, `◉`) for the top status bar.
    pub const fn effort_pie(&self, effort: ThinkingEffort) -> &'static str {
        match effort {
            ThinkingEffort::Off => self.thinking_pies[0],
            ThinkingEffort::Minimal => self.thinking_pies[1],
            ThinkingEffort::Low => self.thinking_pies[2],
            ThinkingEffort::Medium => self.thinking_pies[3],
            ThinkingEffort::High => self.thinking_pies[4],
            ThinkingEffort::Xhigh => self.thinking_pies[5],
            ThinkingEffort::Max => self.thinking_pies[6],
        }
    }

    /// Language badge icon for fenced Markdown code blocks.
    pub fn language_icon(&self, lang: &str, preset: SymbolPreset) -> &'static str {
        let lower = lang.trim().to_ascii_lowercase();
        match preset {
            SymbolPreset::Unicode => match lower.as_str() {
                "rust" | "rs" => "🦀",
                "typescript" | "ts" | "tsx" => "🟦",
                "javascript" | "js" | "jsx" => "🟨",
                "python" | "py" => "🐍",
                "bash" | "sh" | "zsh" | "shell" => "💻",
                "json" | "toml" => "🧾",
                "markdown" | "md" => "📝",
                "go" => "🐹",
                _ => "⌘",
            },
            SymbolPreset::Nerd => match lower.as_str() {
                "rust" | "rs" => "\u{e7a8}",
                "typescript" | "ts" | "tsx" => "\u{e628}",
                "javascript" | "js" | "jsx" => "\u{e60c}",
                "python" | "py" => "\u{e606}",
                "bash" | "sh" | "zsh" | "shell" => "\u{e795}",
                "json" | "toml" => "\u{e60b}",
                _ => "\u{f121}",
            },
            SymbolPreset::Ascii => match lower.as_str() {
                "rust" | "rs" => "rs",
                "typescript" | "ts" | "tsx" => "ts",
                "javascript" | "js" | "jsx" => "js",
                "python" | "py" => "py",
                "bash" | "sh" | "zsh" | "shell" => "sh",
                _ => "code",
            },
        }
    }

    /// Status spinner glyph at `now_ms`.
    #[expect(
        clippy::indexing_slicing,
        reason = "idx is reduced modulo the non-empty slice length"
    )]
    pub fn spinner_at(&self, now_ms: u64) -> &'static str {
        if self.status_spinners.is_empty() {
            self.status_running
        } else {
            let idx = ((now_ms / 80) as usize) % self.status_spinners.len();
            self.status_spinners[idx]
        }
    }

    /// Thinking pulse glyph (`✻`/`✼`/`❉`/`❊`/`✺`/`✹`/`✸`/`✶`) at `now_ms`.
    #[expect(
        clippy::indexing_slicing,
        reason = "idx is reduced modulo the non-empty slice length"
    )]
    pub fn pulse_at(&self, now_ms: u64) -> &'static str {
        if self.pulse_frames.is_empty() {
            "*"
        } else {
            let idx = ((now_ms / 150) as usize) % self.pulse_frames.len();
            self.pulse_frames[idx]
        }
    }
}

pub const UNICODE_SYMBOLS: SymbolTable = SymbolTable {
    oms: "🍜",
    folder: "📁",
    scratch_folder: "🗑",
    git: "⎇",
    esc: "⎋",
    throughput: "⚡",
    shield: "🛡",
    settings: "🎛",
    powerline_left: "▶",
    powerline_right: "◀",
    powerline_thin_left: ">",
    powerline_thin_right: "<",
    powerline_cap_left: "",
    context_speculation: "╎",
    context_compaction: "┃",
    context_shrink: "⇲",
    status_success: "✔",
    status_error: "✘",
    status_warning: "⚠",
    status_running: "⟳",
    status_pending: "⏳",
    nav_cursor: "❯",
    bullet: "•",
    quote_border: "▏",
    bracket_left: "⟦",
    bracket_right: "⟧",
    dot_sep: " · ",
    box_round: BoxGlyphs {
        top_left: "╭",
        top_right: "╮",
        bottom_left: "╰",
        bottom_right: "╯",
        horizontal: "─",
        vertical: "│",
        tee_right: "├",
        tee_left: "┤",
        dotted_horizontal: "┄",
    },
    thinking_pies: ["○", "○", "◔", "◑", "◒", "◕", "◉"],
    status_spinners: &["⣾", "⣽", "⣻", "⢿", "⡿", "⣟", "⣯", "⣷"],
    pulse_frames: &["✻", "✼", "❉", "❊", "✺", "✹", "✸", "✶"],
};

pub const NERD_SYMBOLS: SymbolTable = SymbolTable {
    oms: "🍜",
    folder: "\u{f115}",
    scratch_folder: "\u{f1f8}",
    git: "\u{f1d3}",
    esc: "\u{f12b7}",
    throughput: "\u{f0e4}",
    shield: "\u{f132}",
    settings: "\u{f1de}",
    powerline_left: "\u{e0b0}",
    powerline_right: "\u{e0b2}",
    powerline_thin_left: "\u{e0b1}",
    powerline_thin_right: "\u{e0b3}",
    powerline_cap_left: "\u{e0b6}",
    context_speculation: "\u{f055d}",
    context_compaction: "\u{f0068}",
    context_shrink: "\u{f0615}",
    status_success: "\u{f00c}",
    status_error: "\u{f00d}",
    status_warning: "\u{f12a}",
    status_running: "\u{f110}",
    status_pending: "\u{f254}",
    nav_cursor: "\u{f054}",
    bullet: "\u{f111}",
    quote_border: "│",
    bracket_left: "⟨",
    bracket_right: "⟩",
    dot_sep: " · ",
    box_round: BoxGlyphs {
        top_left: "╭",
        top_right: "╮",
        bottom_left: "╰",
        bottom_right: "╯",
        horizontal: "─",
        vertical: "│",
        tee_right: "├",
        tee_left: "┤",
        dotted_horizontal: "┄",
    },
    thinking_pies: [
        "\u{f0a9e}",
        "\u{f0a9e}",
        "\u{f0a9f}",
        "\u{f0aa1}",
        "\u{f0aa3}",
        "\u{f0aa5}",
        "\u{f06d}",
    ],
    status_spinners: &[
        "\u{f1456}",
        "\u{f144b}",
        "\u{f144c}",
        "\u{f144d}",
        "\u{f144e}",
        "\u{f144f}",
        "\u{f1450}",
        "\u{f1451}",
        "\u{f1452}",
        "\u{f1453}",
        "\u{f1454}",
        "\u{f1455}",
    ],
    pulse_frames: &["✻", "✼", "❉", "❊", "✺", "✹", "✸", "✶"],
};

pub const ASCII_SYMBOLS: SymbolTable = SymbolTable {
    oms: "pi",
    folder: "[D]",
    scratch_folder: "[T]",
    git: "git:",
    esc: "esc",
    throughput: "tok/s:",
    shield: "[S]",
    settings: "[*]",
    powerline_left: ">",
    powerline_right: "<",
    powerline_thin_left: ">",
    powerline_thin_right: "<",
    powerline_cap_left: "",
    context_speculation: ":",
    context_compaction: "|",
    context_shrink: "<",
    status_success: "[+]",
    status_error: "[-]",
    status_warning: "[!]",
    status_running: "[~]",
    status_pending: "[ ]",
    nav_cursor: ">",
    bullet: "*",
    quote_border: "|",
    bracket_left: "[",
    bracket_right: "]",
    dot_sep: " - ",
    box_round: BoxGlyphs {
        top_left: "+",
        top_right: "+",
        bottom_left: "+",
        bottom_right: "+",
        horizontal: "-",
        vertical: "|",
        tee_right: "+",
        tee_left: "+",
        dotted_horizontal: "-",
    },
    thinking_pies: [
        "[min]", "[min]", "[low]", "[med]", "[high]", "[xhi]", "[max]",
    ],
    status_spinners: &["[|]", "[/]", "[-]", "[\\]"],
    pulse_frames: &["*", "+", "x", "+"],
};

/// Soup-bowl logo palette (`SOUP_LOGO_DEFAULTS` from `schema.ts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SoupLogoPalette {
    /// `B` (`welcomeLogoBowl`): `#e9a83b`
    pub bowl: RgbColor,
    /// `D` (`welcomeLogoSpeckle`): `#6e4f14`
    pub speckle: RgbColor,
    /// `R` (`welcomeLogoRim`): `#8c6a1f`
    pub rim: RgbColor,
    /// `O` (`welcomeLogoOh`): `#23407c`
    pub oh: RgbColor,
    /// `M` (`welcomeLogoMy`): `#c43a2c`
    pub my: RgbColor,
    /// `Y` (`welcomeLogoMyAlt`): `#f2adb0`
    pub my_alt: RgbColor,
}

impl Default for SoupLogoPalette {
    fn default() -> Self {
        Self::SOUP_DEFAULTS
    }
}

impl SoupLogoPalette {
    /// Canonical `SOUP_LOGO_DEFAULTS` from `packages/tui/src/theme/schema.ts`.
    pub const SOUP_DEFAULTS: Self = Self {
        bowl: RgbColor::new(0xe9, 0xa8, 0x3b),
        speckle: RgbColor::new(0x6e, 0x4f, 0x14),
        rim: RgbColor::new(0x8c, 0x6a, 0x1f),
        oh: RgbColor::new(0x23, 0x40, 0x7c),
        my: RgbColor::new(0xc4, 0x3a, 0x2c),
        my_alt: RgbColor::new(0xf2, 0xad, 0xb0),
    };
}

/// Complete `oh-my-soup` color & symbol theme (`dark`, `light`, `alabaster`, `amethyst`, or custom JSON).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OmsTheme {
    pub name: String,
    pub symbol_preset: SymbolPreset,
    pub terminal_bg: RgbColor,
    pub terminal_fg: RgbColor,
    pub terminal_widget: RgbColor,
    pub accent: RgbColor,
    pub border: RgbColor,
    pub border_accent: RgbColor,
    pub border_muted: RgbColor,
    pub success: RgbColor,
    pub error: RgbColor,
    pub warning: RgbColor,
    pub muted: RgbColor,
    pub dim: RgbColor,
    pub text: RgbColor,
    pub thinking_text: RgbColor,
    pub selected_bg: RgbColor,
    pub user_message_bg: RgbColor,
    pub user_message_text: RgbColor,
    pub custom_message_bg: RgbColor,
    pub custom_message_label: RgbColor,
    pub tool_pending_bg: RgbColor,
    pub tool_success_bg: RgbColor,
    pub tool_error_bg: RgbColor,
    pub tool_output: RgbColor,
    pub tool_diff_added: RgbColor,
    pub tool_diff_removed: RgbColor,
    pub tool_diff_context: RgbColor,
    pub md_heading: RgbColor,
    pub md_link: RgbColor,
    pub md_link_url: RgbColor,
    pub md_code: RgbColor,
    pub md_code_block: RgbColor,
    pub md_code_block_border: RgbColor,
    pub md_quote: RgbColor,
    pub md_quote_border: RgbColor,
    pub md_hr: RgbColor,
    pub md_list_bullet: RgbColor,
    pub syntax_comment: RgbColor,
    pub syntax_keyword: RgbColor,
    pub syntax_function: RgbColor,
    pub syntax_variable: RgbColor,
    pub syntax_string: RgbColor,
    pub syntax_number: RgbColor,
    pub syntax_type: RgbColor,
    pub thinking_off: RgbColor,
    pub thinking_minimal: RgbColor,
    pub thinking_low: RgbColor,
    pub thinking_medium: RgbColor,
    pub thinking_high: RgbColor,
    pub thinking_xhigh: RgbColor,
    pub thinking_max: RgbColor,
    pub bash_mode: RgbColor,
    pub python_mode: RgbColor,
    pub btw_mode: RgbColor,
    pub status_line_bg: RgbColor,
    pub status_line_sep: RgbColor,
    pub status_line_model: RgbColor,
    pub status_line_path: RgbColor,
    pub status_line_git_clean: RgbColor,
    pub status_line_git_dirty: RgbColor,
    pub status_line_context: RgbColor,
    pub status_line_spend: RgbColor,
    pub welcome_gradient_start: RgbColor,
    pub welcome_gradient_end: RgbColor,
    pub logo: SoupLogoPalette,
}

/// Names and descriptions of the built-in themes, in the order in which `/theme` cycles through
/// them.
pub(crate) const BUILTIN_THEMES: [(&str, &str); 4] = [
    ("dark", "Default oh-my-soup dark palette (#18181e)"),
    ("light", "Clean high-contrast daylight palette (#f8f8f8)"),
    (
        "alabaster",
        "Warm chiseled alabaster paper palette (#fdfcfb)",
    ),
    ("amethyst", "Deep violet crystal cave palette (#140f18)"),
];

impl Default for OmsTheme {
    fn default() -> Self {
        Self::dark()
    }
}

impl OmsTheme {
    /// Built-in `"dark"` theme matching `packages/tui/src/theme/data/dark.json` 1:1.
    pub fn dark() -> Self {
        Self {
            name: "dark".to_owned(),
            symbol_preset: SymbolPreset::Unicode,
            terminal_bg: RgbColor::new(0x18, 0x18, 0x1e),
            terminal_fg: RgbColor::new(0xd4, 0xd4, 0xd4),
            terminal_widget: RgbColor::new(0x1e, 0x1e, 0x24),
            accent: RgbColor::new(0xfe, 0xbc, 0x38),
            border: RgbColor::new(0x30, 0xa6, 0xd3),
            border_accent: RgbColor::new(0x4c, 0xa1, 0xff),
            border_muted: RgbColor::new(0x3d, 0x42, 0x4a),
            success: RgbColor::new(0x89, 0xd2, 0x81),
            error: RgbColor::new(0xff, 0x5c, 0x61),
            warning: RgbColor::new(0xe1, 0xd2, 0x2a),
            muted: RgbColor::new(0xa2, 0xa8, 0xb4),
            dim: RgbColor::new(0x8f, 0x97, 0xa5),
            text: RgbColor::new(0xd4, 0xd4, 0xd4),
            thinking_text: RgbColor::new(0xa2, 0xa8, 0xb4),
            selected_bg: RgbColor::new(0x29, 0x2d, 0x36),
            user_message_bg: RgbColor::new(0x22, 0x1d, 0x1a),
            user_message_text: RgbColor::new(0xd4, 0xd4, 0xd4),
            custom_message_bg: RgbColor::new(0x2a, 0x25, 0x30),
            custom_message_label: RgbColor::new(0xb2, 0x81, 0xd6),
            tool_pending_bg: RgbColor::new(0x1d, 0x21, 0x29),
            tool_success_bg: RgbColor::new(0x16, 0x1a, 0x1f),
            tool_error_bg: RgbColor::new(0x29, 0x1d, 0x1d),
            tool_output: RgbColor::new(0xa2, 0xa8, 0xb4),
            tool_diff_added: RgbColor::new(0x89, 0xd2, 0x81),
            tool_diff_removed: RgbColor::new(0xff, 0x5c, 0x61),
            tool_diff_context: RgbColor::new(0xa2, 0xa8, 0xb4),
            md_heading: RgbColor::new(0xfe, 0xbc, 0x38),
            md_link: RgbColor::new(0x4c, 0xa1, 0xff),
            md_link_url: RgbColor::new(0x8f, 0x97, 0xa5),
            md_code: RgbColor::new(0xe0, 0xb7, 0xff),
            md_code_block: RgbColor::new(0x98, 0xdb, 0xff),
            md_code_block_border: RgbColor::new(0xa2, 0xa8, 0xb4),
            md_quote: RgbColor::new(0xa2, 0xa8, 0xb4),
            md_quote_border: RgbColor::new(0x3d, 0x42, 0x4a),
            md_hr: RgbColor::new(0x3d, 0x42, 0x4a),
            md_list_bullet: RgbColor::new(0xfe, 0xbc, 0x38),
            syntax_comment: RgbColor::new(0x71, 0xa0, 0x5c),
            syntax_keyword: RgbColor::new(0x56, 0x9c, 0xd6),
            syntax_function: RgbColor::new(0xe1, 0xdc, 0x8d),
            syntax_variable: RgbColor::new(0x98, 0xdb, 0xff),
            syntax_string: RgbColor::new(0xe5, 0x94, 0x6f),
            syntax_number: RgbColor::new(0xa7, 0xd4, 0x8e),
            syntax_type: RgbColor::new(0x4e, 0xc9, 0xb0),
            thinking_off: RgbColor::new(0x8f, 0x97, 0xa5),
            thinking_minimal: RgbColor::new(0x98, 0xa0, 0xae),
            thinking_low: RgbColor::new(0x30, 0xa6, 0xd3),
            thinking_medium: RgbColor::new(0x4c, 0xa1, 0xff),
            thinking_high: RgbColor::new(0xb2, 0x81, 0xd6),
            thinking_xhigh: RgbColor::new(0xe0, 0xb7, 0xff),
            thinking_max: RgbColor::new(0xe0, 0xb7, 0xff),
            bash_mode: RgbColor::new(0x4c, 0xa1, 0xff),
            python_mode: RgbColor::new(0xe1, 0xd2, 0x2a),
            btw_mode: RgbColor::new(0xfe, 0xbc, 0x38),
            status_line_bg: RgbColor::new(0x12, 0x12, 0x12),
            status_line_sep: xterm_256_to_rgb(244),
            status_line_model: RgbColor::new(0xd7, 0x87, 0xaf),
            status_line_path: RgbColor::new(0x00, 0xaf, 0xaf),
            status_line_git_clean: RgbColor::new(0x5f, 0xaf, 0x5f),
            status_line_git_dirty: RgbColor::new(0xd7, 0xaf, 0x5f),
            status_line_context: RgbColor::new(0x98, 0x96, 0xda),
            status_line_spend: RgbColor::new(0x49, 0xb8, 0xb8),
            welcome_gradient_start: RgbColor::new(0xff, 0x5c, 0xc8),
            welcome_gradient_end: RgbColor::new(0x78, 0xff, 0xdc),
            logo: SoupLogoPalette::SOUP_DEFAULTS,
        }
    }

    /// Built-in `"light"` theme matching `packages/tui/src/theme/data/light.json` 1:1.
    pub fn light() -> Self {
        Self {
            name: "light".to_owned(),
            symbol_preset: SymbolPreset::Unicode,
            terminal_bg: RgbColor::new(0xf8, 0xf8, 0xf8),
            terminal_fg: RgbColor::new(0x3b, 0x3b, 0x3b),
            terminal_widget: RgbColor::new(0xff, 0xff, 0xff),
            accent: RgbColor::new(0x43, 0x68, 0x68),
            border: RgbColor::new(0x49, 0x71, 0x9a),
            border_accent: RgbColor::new(0x43, 0x68, 0x68),
            border_muted: RgbColor::new(0xb0, 0xb0, 0xb0),
            success: RgbColor::new(0x49, 0x75, 0x49),
            error: RgbColor::new(0xa2, 0x4e, 0x4e),
            warning: RgbColor::new(0x8e, 0x67, 0x16),
            muted: RgbColor::new(0x67, 0x67, 0x67),
            dim: RgbColor::new(0x6d, 0x6d, 0x6d),
            text: RgbColor::new(0x3b, 0x3b, 0x3b),
            thinking_text: RgbColor::new(0x67, 0x67, 0x67),
            selected_bg: RgbColor::new(0xf0, 0xf0, 0xff),
            user_message_bg: RgbColor::new(0xf1, 0xf1, 0xf1),
            user_message_text: RgbColor::new(0x3b, 0x3b, 0x3b),
            custom_message_bg: RgbColor::new(0xf5, 0xef, 0xfe),
            custom_message_label: RgbColor::new(0x79, 0x52, 0xbd),
            tool_pending_bg: RgbColor::new(0xf0, 0xf0, 0xf8),
            tool_success_bg: RgbColor::new(0xeb, 0xf3, 0xeb),
            tool_error_bg: RgbColor::new(0xf7, 0xef, 0xef),
            tool_output: RgbColor::new(0x67, 0x67, 0x67),
            tool_diff_added: RgbColor::new(0x49, 0x75, 0x49),
            tool_diff_removed: RgbColor::new(0xa2, 0x4e, 0x4e),
            tool_diff_context: RgbColor::new(0x67, 0x67, 0x67),
            md_heading: RgbColor::new(0x8e, 0x67, 0x16),
            md_link: RgbColor::new(0x49, 0x71, 0x9a),
            md_link_url: RgbColor::new(0x6d, 0x6d, 0x6d),
            md_code: RgbColor::new(0x43, 0x68, 0x68),
            md_code_block: RgbColor::new(0x49, 0x75, 0x49),
            md_code_block_border: RgbColor::new(0x67, 0x67, 0x67),
            md_quote: RgbColor::new(0x67, 0x67, 0x67),
            md_quote_border: RgbColor::new(0x67, 0x67, 0x67),
            md_hr: RgbColor::new(0x67, 0x67, 0x67),
            md_list_bullet: RgbColor::new(0x49, 0x75, 0x49),
            syntax_comment: RgbColor::new(0x00, 0x80, 0x00),
            syntax_keyword: RgbColor::new(0x00, 0x00, 0xff),
            syntax_function: RgbColor::new(0x79, 0x5e, 0x26),
            syntax_variable: RgbColor::new(0x00, 0x10, 0x80),
            syntax_string: RgbColor::new(0xa3, 0x15, 0x15),
            syntax_number: RgbColor::new(0x00, 0x7e, 0x52),
            syntax_type: RgbColor::new(0x1b, 0x77, 0x91),
            thinking_off: RgbColor::new(0x6d, 0x6d, 0x6d),
            thinking_minimal: RgbColor::new(0x6d, 0x6d, 0x6d),
            thinking_low: RgbColor::new(0x49, 0x71, 0x9a),
            thinking_medium: RgbColor::new(0x43, 0x68, 0x68),
            thinking_high: RgbColor::new(0x87, 0x5f, 0x87),
            thinking_xhigh: RgbColor::new(0x8b, 0x00, 0x8b),
            thinking_max: RgbColor::new(0x8b, 0x00, 0x8b),
            bash_mode: RgbColor::new(0x49, 0x75, 0x49),
            python_mode: RgbColor::new(0x8e, 0x67, 0x16),
            btw_mode: RgbColor::new(0x43, 0x68, 0x68),
            status_line_bg: RgbColor::new(0xf1, 0xf1, 0xf1),
            status_line_sep: RgbColor::new(0x80, 0x80, 0x80),
            status_line_model: RgbColor::new(0x81, 0x59, 0x81),
            status_line_path: RgbColor::new(0x00, 0x5f, 0x87),
            status_line_git_clean: RgbColor::new(0x00, 0x5f, 0x00),
            status_line_git_dirty: RgbColor::new(0x9c, 0x54, 0x00),
            status_line_context: RgbColor::new(0x5f, 0x5f, 0x87),
            status_line_spend: RgbColor::new(0x00, 0x5f, 0x5f),
            welcome_gradient_start: RgbColor::new(0xff, 0x5c, 0xc8),
            welcome_gradient_end: RgbColor::new(0x78, 0xff, 0xdc),
            logo: SoupLogoPalette::SOUP_DEFAULTS,
        }
    }

    /// Built-in `"alabaster"` theme matching `packages/tui/src/theme/data/defaults.json` 1:1.
    pub fn alabaster() -> Self {
        Self {
            name: "alabaster".to_owned(),
            symbol_preset: SymbolPreset::Unicode,
            terminal_bg: RgbColor::new(0xfd, 0xfc, 0xfb),
            terminal_fg: RgbColor::new(0x1a, 0x1c, 0x20),
            terminal_widget: RgbColor::new(0xff, 0xff, 0xff),
            accent: RgbColor::new(0x50, 0x58, 0x60),
            border: RgbColor::new(0xe8, 0xe8, 0xec),
            border_accent: RgbColor::new(0x50, 0x58, 0x60),
            border_muted: RgbColor::new(0xf0, 0xf0, 0xf4),
            success: RgbColor::new(0x40, 0x58, 0x40),
            error: RgbColor::new(0x70, 0x40, 0x40),
            warning: RgbColor::new(0x80, 0x68, 0x50),
            muted: RgbColor::new(0x57, 0x5d, 0x6d),
            dim: RgbColor::new(0x6e, 0x6e, 0x76),
            text: RgbColor::new(0x1a, 0x1c, 0x20),
            thinking_text: RgbColor::new(0x57, 0x5d, 0x6d),
            selected_bg: RgbColor::new(0xf4, 0xf3, 0xf4),
            user_message_bg: RgbColor::new(0xf5, 0xf4, 0xf5),
            user_message_text: RgbColor::new(0x1a, 0x1c, 0x20),
            custom_message_bg: RgbColor::new(0xf6, 0xf4, 0xf7),
            custom_message_label: RgbColor::new(0x50, 0x58, 0x60),
            tool_pending_bg: RgbColor::new(0xf3, 0xf3, 0xf8),
            tool_success_bg: RgbColor::new(0xf4, 0xf5, 0xf4),
            tool_error_bg: RgbColor::new(0xf8, 0xf3, 0xf3),
            tool_output: RgbColor::new(0x57, 0x5d, 0x6d),
            tool_diff_added: RgbColor::new(0x40, 0x58, 0x40),
            tool_diff_removed: RgbColor::new(0x70, 0x40, 0x40),
            tool_diff_context: RgbColor::new(0x57, 0x5d, 0x6d),
            md_heading: RgbColor::new(0x1a, 0x1c, 0x20),
            md_link: RgbColor::new(0x50, 0x58, 0x60),
            md_link_url: RgbColor::new(0x57, 0x5d, 0x6d),
            md_code: RgbColor::new(0x40, 0x48, 0x50),
            md_code_block: RgbColor::new(0x50, 0x58, 0x60),
            md_code_block_border: RgbColor::new(0xe8, 0xe8, 0xec),
            md_quote: RgbColor::new(0x57, 0x5d, 0x6d),
            md_quote_border: RgbColor::new(0xe8, 0xe8, 0xec),
            md_hr: RgbColor::new(0xe8, 0xe8, 0xec),
            md_list_bullet: RgbColor::new(0x50, 0x58, 0x60),
            syntax_comment: RgbColor::new(0x69, 0x70, 0x78),
            syntax_keyword: RgbColor::new(0x30, 0x38, 0x40),
            syntax_function: RgbColor::new(0x1a, 0x1c, 0x20),
            syntax_variable: RgbColor::new(0x1a, 0x1c, 0x20),
            syntax_string: RgbColor::new(0x84, 0x6a, 0x5a),
            syntax_number: RgbColor::new(0x50, 0x58, 0x60),
            syntax_type: RgbColor::new(0x30, 0x38, 0x40),
            thinking_off: RgbColor::new(0x6e, 0x6e, 0x76),
            thinking_minimal: RgbColor::new(0x6e, 0x6e, 0x76),
            thinking_low: RgbColor::new(0x6e, 0x6e, 0x7e),
            thinking_medium: RgbColor::new(0x60, 0x68, 0x70),
            thinking_high: RgbColor::new(0x50, 0x58, 0x60),
            thinking_xhigh: RgbColor::new(0x30, 0x38, 0x40),
            thinking_max: RgbColor::new(0x30, 0x38, 0x40),
            bash_mode: RgbColor::new(0x40, 0x58, 0x40),
            python_mode: RgbColor::new(0x8b, 0x6a, 0x00),
            btw_mode: RgbColor::new(0x50, 0x58, 0x60),
            status_line_bg: RgbColor::new(0xf2, 0xf2, 0xf6),
            status_line_sep: RgbColor::new(0xa0, 0xa0, 0xa8),
            status_line_model: RgbColor::new(0x50, 0x58, 0x60),
            status_line_path: RgbColor::new(0x40, 0x48, 0x50),
            status_line_git_clean: RgbColor::new(0x30, 0x50, 0x30),
            status_line_git_dirty: RgbColor::new(0x80, 0x60, 0x30),
            status_line_context: RgbColor::new(0x40, 0x48, 0x60),
            status_line_spend: RgbColor::new(0x40, 0x50, 0x50),
            welcome_gradient_start: RgbColor::new(0xff, 0x5c, 0xc8),
            welcome_gradient_end: RgbColor::new(0x78, 0xff, 0xdc),
            logo: SoupLogoPalette::SOUP_DEFAULTS,
        }
    }

    /// Built-in `"amethyst"` theme matching `packages/tui/src/theme/data/defaults.json` 1:1.
    pub fn amethyst() -> Self {
        Self {
            name: "amethyst".to_owned(),
            symbol_preset: SymbolPreset::Unicode,
            terminal_bg: RgbColor::new(0x14, 0x0f, 0x18),
            terminal_fg: RgbColor::new(0xf0, 0xe8, 0xf4),
            terminal_widget: RgbColor::new(0x1f, 0x18, 0x28),
            accent: RgbColor::new(0xb4, 0x8e, 0xff),
            border: RgbColor::new(0x6b, 0x4d, 0x9e),
            border_accent: RgbColor::new(0xb4, 0x8e, 0xff),
            border_muted: RgbColor::new(0x2a, 0x24, 0x35),
            success: RgbColor::new(0x6f, 0xc8, 0x84),
            error: RgbColor::new(0xe9, 0x70, 0x7b),
            warning: RgbColor::new(0xd4, 0xaf, 0x37),
            muted: RgbColor::new(0xb5, 0xa3, 0xc3),
            dim: RgbColor::new(0x97, 0x86, 0xa6),
            text: RgbColor::new(0xf0, 0xe8, 0xf4),
            thinking_text: RgbColor::new(0xb5, 0xa3, 0xc3),
            selected_bg: RgbColor::new(0x22, 0x1b, 0x28),
            user_message_bg: RgbColor::new(0x1a, 0x14, 0x20),
            user_message_text: RgbColor::new(0xf0, 0xe8, 0xf4),
            custom_message_bg: RgbColor::new(0x1f, 0x18, 0x28),
            custom_message_label: RgbColor::new(0xd0, 0xab, 0xf5),
            tool_pending_bg: RgbColor::new(0x1b, 0x16, 0x24),
            tool_success_bg: RgbColor::new(0x15, 0x12, 0x20),
            tool_error_bg: RgbColor::new(0x26, 0x14, 0x18),
            tool_output: RgbColor::new(0xb5, 0xa3, 0xc3),
            tool_diff_added: RgbColor::new(0x6f, 0xc8, 0x84),
            tool_diff_removed: RgbColor::new(0xe9, 0x70, 0x7b),
            tool_diff_context: RgbColor::new(0xb5, 0xa3, 0xc3),
            md_heading: RgbColor::new(0xb4, 0x8e, 0xff),
            md_link: RgbColor::new(0xa4, 0x77, 0xe4),
            md_link_url: RgbColor::new(0x97, 0x86, 0xa6),
            md_code: RgbColor::new(0xf1, 0xa1, 0xce),
            md_code_block: RgbColor::new(0xf0, 0xe8, 0xf4),
            md_code_block_border: RgbColor::new(0x2a, 0x24, 0x35),
            md_quote: RgbColor::new(0xb5, 0xa3, 0xc3),
            md_quote_border: RgbColor::new(0x2a, 0x24, 0x35),
            md_hr: RgbColor::new(0x2a, 0x24, 0x35),
            md_list_bullet: RgbColor::new(0xb4, 0x8e, 0xff),
            syntax_comment: RgbColor::new(0x97, 0x87, 0xa7),
            syntax_keyword: RgbColor::new(0xb4, 0x8e, 0xff),
            syntax_function: RgbColor::new(0xd4, 0xaf, 0x37),
            syntax_variable: RgbColor::new(0xd0, 0xab, 0xf5),
            syntax_string: RgbColor::new(0xf1, 0xa1, 0xce),
            syntax_number: RgbColor::new(0x88, 0xd9, 0xa5),
            syntax_type: RgbColor::new(0xa4, 0x77, 0xe4),
            thinking_off: RgbColor::new(0x90, 0x89, 0x9d),
            thinking_minimal: RgbColor::new(0x97, 0x86, 0xa6),
            thinking_low: RgbColor::new(0x9b, 0x7c, 0xd3),
            thinking_medium: RgbColor::new(0xa4, 0x77, 0xe4),
            thinking_high: RgbColor::new(0xb4, 0x8e, 0xff),
            thinking_xhigh: RgbColor::new(0xd0, 0xab, 0xf5),
            thinking_max: RgbColor::new(0xd0, 0xab, 0xf5),
            bash_mode: RgbColor::new(0xb4, 0x8e, 0xff),
            python_mode: RgbColor::new(0xd4, 0xaf, 0x37),
            btw_mode: RgbColor::new(0xb4, 0x8e, 0xff),
            status_line_bg: RgbColor::new(0x0f, 0x0b, 0x13),
            status_line_sep: xterm_256_to_rgb(240),
            status_line_model: RgbColor::new(0xf1, 0xa1, 0xce),
            status_line_path: RgbColor::new(0xa4, 0x77, 0xe4),
            status_line_git_clean: RgbColor::new(0x6f, 0xc8, 0x84),
            status_line_git_dirty: RgbColor::new(0xd4, 0xaf, 0x37),
            status_line_context: RgbColor::new(0xd0, 0xab, 0xf5),
            status_line_spend: RgbColor::new(0x9b, 0x7d, 0xd4),
            welcome_gradient_start: RgbColor::new(0xff, 0x5c, 0xc8),
            welcome_gradient_end: RgbColor::new(0x78, 0xff, 0xdc),
            logo: SoupLogoPalette::SOUP_DEFAULTS,
        }
    }

    /// Look up a built-in theme by name (`dark`, `light`, `alabaster`, `amethyst`), returning `None` if unknown.
    pub fn builtin(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "dark" => Some(Self::dark()),
            "light" => Some(Self::light()),
            "alabaster" => Some(Self::alabaster()),
            "amethyst" => Some(Self::amethyst()),
            _ => None,
        }
    }

    /// Resolve a built-in theme name, falling back to `"dark"` when unrecognized.
    pub fn by_name_or_dark(name: &str) -> Self {
        Self::builtin(name).unwrap_or_else(Self::dark)
    }

    /// Override the symbol preset on this theme.
    pub fn with_symbol_preset(mut self, preset: SymbolPreset) -> Self {
        self.symbol_preset = preset;
        self
    }

    /// Active symbol table for this theme.
    pub const fn symbols(&self) -> &'static SymbolTable {
        self.symbol_preset.symbols()
    }

    /// Color corresponding to a reasoning effort level (`thinkingColor` in `schema.ts`).
    pub const fn thinking_color(&self, effort: ThinkingEffort) -> RgbColor {
        match effort {
            ThinkingEffort::Off => self.thinking_off,
            ThinkingEffort::Minimal => self.thinking_minimal,
            ThinkingEffort::Low => self.thinking_low,
            ThinkingEffort::Medium => self.thinking_medium,
            ThinkingEffort::High => self.thinking_high,
            ThinkingEffort::Xhigh => self.thinking_xhigh,
            ThinkingEffort::Max => self.thinking_max,
        }
    }

    /// Parse an upstream `oh-my-soup` theme JSON file (`dark.json`, `light.json`, or custom user theme).
    pub fn from_json_str(raw: &str) -> Result<Self, ThemeError> {
        let root: Value =
            serde_json::from_str(raw).map_err(|error| ThemeError::Json(error.to_string()))?;
        let obj = root
            .as_object()
            .ok_or_else(|| ThemeError::Json("root value must be a JSON object".to_owned()))?;

        let name = obj
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| ThemeError::MissingField("name".to_owned()))?
            .to_owned();

        let mut vars: BTreeMap<String, RgbColor> = BTreeMap::new();
        if let Some(vars_obj) = obj.get("vars").and_then(Value::as_object) {
            for (key, value) in vars_obj {
                let rgb = resolve_raw_color(
                    key,
                    value,
                    &BTreeMap::new(),
                    RgbColor::new(0xd4, 0xd4, 0xd4),
                )?;
                vars.insert(key.clone(), rgb);
            }
        }

        let base = Self::dark();
        let term_obj = obj.get("terminal").and_then(Value::as_object);
        let terminal_bg = match term_obj.and_then(|terminal| terminal.get("background")) {
            Some(value) => {
                resolve_raw_color("terminal.background", value, &vars, base.terminal_bg)?
            }
            None => base.terminal_bg,
        };
        let foreground_rgb = match term_obj.and_then(|terminal| terminal.get("foreground")) {
            Some(value) => {
                resolve_raw_color("terminal.foreground", value, &vars, base.terminal_fg)?
            }
            None => base.terminal_fg,
        };
        let terminal_widget = match term_obj.and_then(|terminal| terminal.get("widget")) {
            Some(value) => resolve_raw_color("terminal.widget", value, &vars, terminal_bg)?,
            None => terminal_bg,
        };

        let colors = obj
            .get("colors")
            .and_then(Value::as_object)
            .ok_or_else(|| ThemeError::MissingField("colors".to_owned()))?;

        let req = |key: &str| -> Result<RgbColor, ThemeError> {
            let value = colors
                .get(key)
                .ok_or_else(|| ThemeError::MissingField(format!("colors.{key}")))?;
            resolve_raw_color(key, value, &vars, foreground_rgb)
        };
        let opt = |key: &str, fallback: RgbColor| -> Result<RgbColor, ThemeError> {
            match colors.get(key) {
                Some(value) => resolve_raw_color(key, value, &vars, fallback),
                None => Ok(fallback),
            }
        };

        let accent = req("accent")?;
        let thinking_xhigh = req("thinkingXhigh")?;
        let symbol_preset = obj
            .get("symbols")
            .and_then(Value::as_object)
            .and_then(|symbols| symbols.get("preset"))
            .and_then(Value::as_str)
            .and_then(SymbolPreset::parse)
            .unwrap_or(SymbolPreset::Unicode);

        Ok(Self {
            name,
            symbol_preset,
            terminal_bg,
            terminal_fg: foreground_rgb,
            terminal_widget,
            accent,
            border: req("border")?,
            border_accent: req("borderAccent")?,
            border_muted: req("borderMuted")?,
            success: req("success")?,
            error: req("error")?,
            warning: req("warning")?,
            muted: req("muted")?,
            dim: req("dim")?,
            text: opt("text", foreground_rgb)?,
            thinking_text: req("thinkingText")?,
            selected_bg: req("selectedBg")?,
            user_message_bg: req("userMessageBg")?,
            user_message_text: opt("userMessageText", foreground_rgb)?,
            custom_message_bg: req("customMessageBg")?,
            custom_message_label: req("customMessageLabel")?,
            tool_pending_bg: req("toolPendingBg")?,
            tool_success_bg: req("toolSuccessBg")?,
            tool_error_bg: req("toolErrorBg")?,
            tool_output: req("toolOutput")?,
            tool_diff_added: req("toolDiffAdded")?,
            tool_diff_removed: req("toolDiffRemoved")?,
            tool_diff_context: req("toolDiffContext")?,
            md_heading: req("mdHeading")?,
            md_link: req("mdLink")?,
            md_link_url: req("mdLinkUrl")?,
            md_code: req("mdCode")?,
            md_code_block: req("mdCodeBlock")?,
            md_code_block_border: req("mdCodeBlockBorder")?,
            md_quote: req("mdQuote")?,
            md_quote_border: req("mdQuoteBorder")?,
            md_hr: req("mdHr")?,
            md_list_bullet: req("mdListBullet")?,
            syntax_comment: req("syntaxComment")?,
            syntax_keyword: req("syntaxKeyword")?,
            syntax_function: req("syntaxFunction")?,
            syntax_variable: req("syntaxVariable")?,
            syntax_string: req("syntaxString")?,
            syntax_number: req("syntaxNumber")?,
            syntax_type: req("syntaxType")?,
            thinking_off: req("thinkingOff")?,
            thinking_minimal: req("thinkingMinimal")?,
            thinking_low: req("thinkingLow")?,
            thinking_medium: req("thinkingMedium")?,
            thinking_high: req("thinkingHigh")?,
            thinking_xhigh,
            thinking_max: opt("thinkingMax", thinking_xhigh)?,
            bash_mode: req("bashMode")?,
            python_mode: req("pythonMode")?,
            btw_mode: opt("btwMode", accent)?,
            status_line_bg: req("statusLineBg")?,
            status_line_sep: req("statusLineSep")?,
            status_line_model: req("statusLineModel")?,
            status_line_path: req("statusLinePath")?,
            status_line_git_clean: req("statusLineGitClean")?,
            status_line_git_dirty: req("statusLineGitDirty")?,
            status_line_context: req("statusLineContext")?,
            status_line_spend: req("statusLineSpend")?,
            welcome_gradient_start: opt("welcomeGradientStart", RgbColor::new(0xff, 0x5c, 0xc8))?,
            welcome_gradient_end: opt("welcomeGradientEnd", RgbColor::new(0x78, 0xff, 0xdc))?,
            logo: SoupLogoPalette {
                bowl: opt("welcomeLogoBowl", SoupLogoPalette::SOUP_DEFAULTS.bowl)?,
                speckle: opt("welcomeLogoSpeckle", SoupLogoPalette::SOUP_DEFAULTS.speckle)?,
                rim: opt("welcomeLogoRim", SoupLogoPalette::SOUP_DEFAULTS.rim)?,
                oh: opt("welcomeLogoOh", SoupLogoPalette::SOUP_DEFAULTS.oh)?,
                my: opt("welcomeLogoMy", SoupLogoPalette::SOUP_DEFAULTS.my)?,
                my_alt: opt("welcomeLogoMyAlt", SoupLogoPalette::SOUP_DEFAULTS.my_alt)?,
            },
        })
    }
}

fn resolve_raw_color(
    key: &str,
    val: &Value,
    vars: &BTreeMap<String, RgbColor>,
    empty_fallback: RgbColor,
) -> Result<RgbColor, ThemeError> {
    match val {
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return Ok(empty_fallback);
            }
            if let Some(&var_rgb) = vars.get(trimmed) {
                return Ok(var_rgb);
            }
            RgbColor::from_hex(trimmed).ok_or_else(|| ThemeError::InvalidColor {
                key: key.to_owned(),
                value: text.clone(),
            })
        }
        Value::Number(number) => {
            let idx = number
                .as_u64()
                .and_then(|wide| u8::try_from(wide).ok())
                .ok_or_else(|| ThemeError::InvalidColor {
                    key: key.to_owned(),
                    value: number.to_string(),
                })?;
            Ok(xterm_256_to_rgb(idx))
        }
        other => Err(ThemeError::InvalidColor {
            key: key.to_owned(),
            value: other.to_string(),
        }),
    }
}
