//! The glyphs of the interface in three presets (`symbols.json`).

use serde::{Deserialize, Serialize};

use super::ThinkingEffort;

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
    /// All supported symbol presets in display order.
    pub const ALL: [Self; 3] = [Self::Unicode, Self::Nerd, Self::Ascii];
    /// Alias constant for [`Self::Nerd`] matching the `NerdFont` naming convention.
    pub const NERD_FONT: Self = Self::Nerd;

    /// Parse preset name (`unicode`, `nerd` / `nerdfont`, `ascii`).
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "unicode" => Some(Self::Unicode),
            "nerd" | "nerdfont" | "nerd-font" | "nerd_font" => Some(Self::Nerd),
            "ascii" => Some(Self::Ascii),
            _ => None,
        }
    }

    /// Canonical lowercase preset name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unicode => "unicode",
            Self::Nerd => "nerd",
            Self::Ascii => "ascii",
        }
    }

    /// Short description shown in `/settings` and the setup wizard.
    pub const fn description(self) -> &'static str {
        match self {
            Self::Unicode => "Box-drawing and Unicode symbols (default)",
            Self::Nerd => "Nerd Font powerline and developer icon glyphs",
            Self::Ascii => "Pure 7-bit ASCII glyphs for basic terminals",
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
    pub status_info: &'static str,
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
    status_info: "ℹ",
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
    status_info: "\u{f05a}",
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
    status_info: "[i]",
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
