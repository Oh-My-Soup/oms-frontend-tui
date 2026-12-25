//! Registry of all 103 built-in `oh-my-soup` themes (`dark`, `light`, and the 101 palettes
//! from `defaults.json`) plus ergonomic short aliases and auto light/dark selection.

use std::{collections::BTreeMap, path::Path, sync::OnceLock};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{OmsTheme, loader::load_theme_by_name};

/// Total number of canonical built-in themes (`dark` + `light` + 101 `defaults.json` palettes).
pub const BUILTIN_THEME_COUNT: usize = 103;

/// Embedded compact JSON bundle containing the 101 additional upstream `oh-my-soup` themes.
const DEFAULTS_THEMES_JSON: &str = include_str!("defaults_data.json");

/// All 103 canonical built-in theme names (`dark`, `light`, `alabaster`, `amethyst` lead for
/// Wave 1 cycling backwards-compatibility, followed alphabetically by the remaining 99 palettes).
pub const BUILTIN_THEME_NAMES: [&str; BUILTIN_THEME_COUNT] = [
    "dark",
    "light",
    "alabaster",
    "amethyst",
    "anthracite",
    "basalt",
    "birch",
    "dark-abyss",
    "dark-arctic",
    "dark-aurora",
    "dark-catppuccin",
    "dark-cavern",
    "dark-celestial",
    "dark-copper",
    "dark-cosmos",
    "dark-cyberpunk",
    "dark-dracula",
    "dark-eclipse",
    "dark-ember",
    "dark-equinox",
    "dark-forest",
    "dark-github",
    "dark-gruvbox",
    "dark-lavender",
    "dark-lunar",
    "dark-midnight",
    "dark-monochrome",
    "dark-monokai",
    "dark-nebula",
    "dark-neon-noir",
    "dark-nord",
    "dark-ocean",
    "dark-one",
    "dark-poimandres",
    "dark-rainforest",
    "dark-reef",
    "dark-retro",
    "dark-rose-pine",
    "dark-sakura",
    "dark-slate",
    "dark-solarized",
    "dark-solstice",
    "dark-starfall",
    "dark-sunset",
    "dark-swamp",
    "dark-synthwave",
    "dark-taiga",
    "dark-terminal",
    "dark-tokyo-night",
    "dark-tundra",
    "dark-twilight",
    "dark-volcanic",
    "graphite",
    "light-arctic",
    "light-aurora-day",
    "light-canyon",
    "light-catppuccin",
    "light-cirrus",
    "light-coral",
    "light-cyberpunk",
    "light-dawn",
    "light-dunes",
    "light-eucalyptus",
    "light-forest",
    "light-frost",
    "light-github",
    "light-glacier",
    "light-gruvbox",
    "light-haze",
    "light-honeycomb",
    "light-lagoon",
    "light-lavender",
    "light-meadow",
    "light-mint",
    "light-monochrome",
    "light-ocean",
    "light-one",
    "light-opal",
    "light-orchard",
    "light-paper",
    "light-poimandres",
    "light-prism",
    "light-retro",
    "light-sand",
    "light-savanna",
    "light-solarized",
    "light-soleil",
    "light-sunset",
    "light-synthwave",
    "light-tokyo-night",
    "light-wetland",
    "light-zenith",
    "limestone",
    "mahogany",
    "marble",
    "obsidian",
    "onyx",
    "pearl",
    "porcelain",
    "quartz",
    "sandstone",
    "soup",
    "titanium",
];

static PARSED_DEFAULTS: OnceLock<BTreeMap<String, OmsTheme>> = OnceLock::new();

fn defaults_cache() -> &'static BTreeMap<String, OmsTheme> {
    PARSED_DEFAULTS.get_or_init(|| {
        let mut map = BTreeMap::new();
        if let Ok(Value::Object(entries)) = serde_json::from_str::<Value>(DEFAULTS_THEMES_JSON) {
            for (key, value) in entries {
                if let Ok(theme) = OmsTheme::from_json_value(&value) {
                    map.insert(key, theme);
                }
            }
        }
        map
    })
}

/// Resolve an ergonomic short alias (e.g. `"catppuccin"`, `"tokyo-night"`, `"one-dark"`) to a
/// canonical built-in theme name.
pub fn resolve_theme_alias(raw: &str) -> &str {
    match raw {
        "catppuccin" | "catppuccin-mocha" => "dark-catppuccin",
        "catppuccin-latte" => "light-catppuccin",
        "tokyo-night" | "tokyonight" => "dark-tokyo-night",
        "tokyo-day" | "tokyo-night-light" => "light-tokyo-night",
        "gruvbox" | "gruvbox-dark" => "dark-gruvbox",
        "gruvbox-light" => "light-gruvbox",
        "dracula" => "dark-dracula",
        "nord" => "dark-nord",
        "rose-pine" | "rosepine" => "dark-rose-pine",
        "kanagawa" => "dark-ocean",
        "solarized" | "solarized-dark" => "dark-solarized",
        "solarized-light" => "light-solarized",
        "one-dark" | "onedark" => "dark-one",
        "one-light" | "onelight" => "light-one",
        "monokai" => "dark-monokai",
        "github" | "github-dark" => "dark-github",
        "github-light" => "light-github",
        "poimandres" => "dark-poimandres",
        "synthwave" => "dark-synthwave",
        "cyberpunk" => "dark-cyberpunk",
        other => other,
    }
}

/// Look up any of the 103 built-in themes (case-insensitive, supporting short aliases).
pub(super) fn lookup_builtin_theme(raw: &str) -> Option<OmsTheme> {
    let normalized = raw.trim().to_ascii_lowercase().replace('_', "-");
    let canonical = resolve_theme_alias(&normalized);
    match canonical {
        "dark" => Some(OmsTheme::dark()),
        "light" => Some(OmsTheme::light()),
        "alabaster" => Some(OmsTheme::alabaster()),
        "amethyst" => Some(OmsTheme::amethyst()),
        other => defaults_cache().get(other).cloned(),
    }
}

/// Short description for any canonical built-in theme name (used by `/settings`).
pub fn builtin_theme_description(name: &str) -> &'static str {
    match name {
        "dark" => "Default oh-my-soup dark palette (#18181e)",
        "light" => "Clean high-contrast daylight palette (#f8f8f8)",
        "alabaster" => "Warm chiseled alabaster paper palette (#fdfcfb)",
        "amethyst" => "Deep violet crystal cave palette (#140f18)",
        other if other.starts_with("light-") => "Built-in light palette from oh-my-soup",
        other if other.starts_with("dark-") => "Built-in dark palette from oh-my-soup",
        "birch" | "limestone" | "marble" | "pearl" | "porcelain" | "quartz" | "sandstone" => {
            "Built-in mineral light palette from oh-my-soup"
        }
        _ => "Built-in signature palette from oh-my-soup",
    }
}

/// Automatic vs forced appearance mode for [`AutoThemeSelector`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ThemeAppearance {
    #[default]
    Auto,
    Dark,
    Light,
}

impl ThemeAppearance {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "dark" => Some(Self::Dark),
            "light" => Some(Self::Light),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }
}

/// Automatic light/dark theme selector pairing a preferred dark theme and light theme.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoThemeSelector {
    pub appearance: ThemeAppearance,
    pub dark_theme: String,
    pub light_theme: String,
}

impl Default for AutoThemeSelector {
    fn default() -> Self {
        Self {
            appearance: ThemeAppearance::Auto,
            dark_theme: "dark".to_owned(),
            light_theme: "light".to_owned(),
        }
    }
}

impl AutoThemeSelector {
    /// Construct a selector using explicit dark and light theme names.
    pub fn new(
        appearance: ThemeAppearance,
        dark_theme: impl Into<String>,
        light_theme: impl Into<String>,
    ) -> Self {
        Self {
            appearance,
            dark_theme: dark_theme.into(),
            light_theme: light_theme.into(),
        }
    }

    /// Return whether this selector chooses the light theme for `terminal_is_light`.
    pub const fn uses_light(&self, terminal_is_light: bool) -> bool {
        match self.appearance {
            ThemeAppearance::Auto => terminal_is_light,
            ThemeAppearance::Dark => false,
            ThemeAppearance::Light => true,
        }
    }

    /// Return the configured theme name selected for `terminal_is_light`.
    pub fn selected_theme_name(&self, terminal_is_light: bool) -> &str {
        if self.uses_light(terminal_is_light) {
            &self.light_theme
        } else {
            &self.dark_theme
        }
    }

    /// Resolve the active built-in [`OmsTheme`] purely in memory without touching the filesystem.
    pub fn resolve_builtin(&self, terminal_is_light: bool) -> OmsTheme {
        let use_light = self.uses_light(terminal_is_light);
        let chosen = self.selected_theme_name(terminal_is_light);
        OmsTheme::builtin(chosen).unwrap_or_else(|| {
            if use_light {
                OmsTheme::light()
            } else {
                OmsTheme::dark()
            }
        })
    }

    /// Resolve the active [`OmsTheme`] given whether the host terminal reports a light background.
    pub fn resolve(&self, terminal_is_light: bool, custom_dir: Option<&Path>) -> OmsTheme {
        let use_light = self.uses_light(terminal_is_light);
        let chosen = self.selected_theme_name(terminal_is_light);
        load_theme_by_name(chosen, custom_dir).unwrap_or_else(|_| {
            if use_light {
                OmsTheme::light()
            } else {
                OmsTheme::dark()
            }
        })
    }
}

/// Process-cached terminal light-background detection from `COLORFGBG` so frame rendering never
/// performs per-frame environment lookups.
pub(crate) fn terminal_is_light_from_env() -> bool {
    static LIGHT_BG: OnceLock<bool> = OnceLock::new();
    *LIGHT_BG.get_or_init(|| {
        detect_light_background_from_colorfgbg(std::env::var("COLORFGBG").ok().as_deref())
            .unwrap_or(false)
    })
}

/// Infer whether a terminal uses a light background from a `COLORFGBG` environment value
/// (e.g. `"0;15"` -> `Some(true)`, `"15;0"` -> `Some(false)`).
pub fn detect_light_background_from_colorfgbg(raw: Option<&str>) -> Option<bool> {
    let value = raw?.trim();
    if value.is_empty() {
        return None;
    }
    let bg_str = value.rsplit(';').next()?.trim();
    let bg_idx = bg_str.parse::<u8>().ok()?;
    // Standard ANSI color indices: 7 (white) and 15 (bright white) indicate a light background.
    Some(matches!(bg_idx, 7 | 15))
}
