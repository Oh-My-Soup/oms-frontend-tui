//! Authentic `oh-my-soup` themes: all 103 built-in palettes (`dark`, `light`, `alabaster`,
//! `amethyst`, and the full `defaults.json` catalog), `~/.oms/themes/*.json` custom theme
//! loading, auto light/dark selection, and `SymbolPreset` tables.

mod catalog;
mod color;
mod json;
mod loader;
mod symbols;

use serde::{Deserialize, Serialize};

pub(crate) use self::catalog::terminal_is_light_from_env;
pub use self::{
    catalog::{
        AutoThemeSelector, BUILTIN_THEME_COUNT, BUILTIN_THEME_NAMES, ThemeAppearance,
        builtin_theme_description, detect_light_background_from_colorfgbg, resolve_theme_alias,
    },
    color::{RgbColor, xterm_256_to_rgb},
    json::ThemeError,
    loader::{
        MAX_THEME_JSON_BYTES, default_custom_themes_dir, list_available_themes,
        load_custom_theme_from_dir, load_theme_by_name,
    },
    symbols::{ASCII_SYMBOLS, BoxGlyphs, NERD_SYMBOLS, SymbolPreset, SymbolTable, UNICODE_SYMBOLS},
};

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

    /// Look up any of the 103 built-in themes by name (case-insensitive, plus short aliases like
    /// `"catppuccin"`, `"tokyo-night"`, `"gruvbox"`, `"dracula"`, `"nord"`, `"rose-pine"`,
    /// `"kanagawa"`, `"solarized"`, `"one-dark"`), returning `None` if unknown.
    pub fn builtin(name: &str) -> Option<Self> {
        catalog::lookup_builtin_theme(name)
    }

    /// Return all 103 canonical built-in theme names.
    pub const fn builtin_names() -> &'static [&'static str] {
        &BUILTIN_THEME_NAMES
    }

    /// Total number of canonical built-in themes (103).
    pub const fn builtin_count() -> usize {
        BUILTIN_THEME_COUNT
    }

    /// Whether this theme has a light terminal background (perceived luminance >= 128).
    pub const fn is_light(&self) -> bool {
        // Integer approximation of Rec. 709 luminance: (2126*R + 7152*G + 722*B) / 10000 >= 128.
        let weighted = (self.terminal_bg.0 as u32) * 2126
            + (self.terminal_bg.1 as u32) * 7152
            + (self.terminal_bg.2 as u32) * 722;
        weighted >= 1_280_000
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
}
