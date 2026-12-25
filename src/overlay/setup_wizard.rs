//! 6-scene interactive TUI first-run setup wizard (`SetupWizardState`):
//! `Welcome -> ProviderAuth -> ModelEffort -> ModulesTools -> ThemeKeybindings -> Confirm`.
//!
//! **Security Note (`CS-54`, `R19`)**: The wizard NEVER stores or logs raw API secret values in
//! `Debug`/`Display`; it records only the selected auth method and environment-variable name.

use std::fmt;

use crate::{
    keybindings::KeybindingScope,
    theme::{SymbolPreset, ThinkingEffort},
    tsp::sanitize_single_line,
};

/// Ordered 6 scenes of the interactive first-run setup wizard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SetupWizardScene {
    Welcome,
    ProviderAuth,
    ModelEffort,
    ModulesTools,
    ThemeKeybindings,
    Confirm,
}

impl SetupWizardScene {
    /// All 6 scenes in linear onboarding order.
    pub const ALL: [Self; 6] = [
        Self::Welcome,
        Self::ProviderAuth,
        Self::ModelEffort,
        Self::ModulesTools,
        Self::ThemeKeybindings,
        Self::Confirm,
    ];

    /// 0-based index of this scene (`0..=5`).
    pub const fn index(self) -> usize {
        match self {
            Self::Welcome => 0,
            Self::ProviderAuth => 1,
            Self::ModelEffort => 2,
            Self::ModulesTools => 3,
            Self::ThemeKeybindings => 4,
            Self::Confirm => 5,
        }
    }

    pub const fn title(self) -> &'static str {
        match self {
            Self::Welcome => "Welcome to OMS",
            Self::ProviderAuth => "Provider & Authentication",
            Self::ModelEffort => "Model & Reasoning Effort",
            Self::ModulesTools => "Modules & Tool Pack",
            Self::ThemeKeybindings => "Theme, Symbols & Keybindings",
            Self::Confirm => "Review & Apply Setup",
        }
    }

    pub const fn step_label(self) -> &'static str {
        match self {
            Self::Welcome => "Welcome",
            Self::ProviderAuth => "Provider",
            Self::ModelEffort => "Model",
            Self::ModulesTools => "Tools",
            Self::ThemeKeybindings => "Theme",
            Self::Confirm => "Confirm",
        }
    }

    pub const fn next(self) -> Option<Self> {
        match self {
            Self::Welcome => Some(Self::ProviderAuth),
            Self::ProviderAuth => Some(Self::ModelEffort),
            Self::ModelEffort => Some(Self::ModulesTools),
            Self::ModulesTools => Some(Self::ThemeKeybindings),
            Self::ThemeKeybindings => Some(Self::Confirm),
            Self::Confirm => None,
        }
    }

    pub const fn prev(self) -> Option<Self> {
        match self {
            Self::Welcome => None,
            Self::ProviderAuth => Some(Self::Welcome),
            Self::ModelEffort => Some(Self::ProviderAuth),
            Self::ModulesTools => Some(Self::ModelEffort),
            Self::ThemeKeybindings => Some(Self::ModulesTools),
            Self::Confirm => Some(Self::ThemeKeybindings),
        }
    }
}

/// Authentication mechanism chosen during Scene 2 (`ProviderAuth`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SetupAuthMethod {
    EnvApiKey,
    OAuthDeviceFlow,
    LocalEndpoint,
}

impl SetupAuthMethod {
    pub const ALL: [Self; 3] = [Self::EnvApiKey, Self::OAuthDeviceFlow, Self::LocalEndpoint];

    pub const fn label(self) -> &'static str {
        match self {
            Self::EnvApiKey => "Environment API Key",
            Self::OAuthDeviceFlow => "OAuth Device Sign-In",
            Self::LocalEndpoint => "Local / No-Auth Endpoint",
        }
    }
}

/// Keybinding profile offered during Scene 5 (`ThemeKeybindings`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum KeybindingProfile {
    #[default]
    Standard,
    Vim,
}

impl KeybindingProfile {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Standard => "Standard (Readline + oh-my-soup)",
            Self::Vim => "Vim Modal Editing",
        }
    }

    pub const fn vim_enabled(self) -> bool {
        matches!(self, Self::Vim)
    }
}

/// Validated configuration output emitted when the user confirms Scene 6 (`Confirm`).
#[derive(Clone, PartialEq, Eq)]
pub struct SetupWizardResult {
    pub provider: String,
    pub auth_method: SetupAuthMethod,
    pub auth_env_var: String,
    pub model_id: String,
    pub thinking_effort: ThinkingEffort,
    pub tool_pack: String,
    pub enabled_modules: Vec<String>,
    pub theme_name: String,
    pub symbol_preset: SymbolPreset,
    pub keybinding_profile: KeybindingProfile,
    pub keybinding_scope_hint: KeybindingScope,
}

impl fmt::Debug for SetupWizardResult {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SetupWizardResult")
            .field("provider", &self.provider)
            .field("auth_method", &self.auth_method)
            .field("auth_env_var", &self.auth_env_var)
            .field("model_id", &self.model_id)
            .field("thinking_effort", &self.thinking_effort)
            .field("tool_pack", &self.tool_pack)
            .field("enabled_modules", &self.enabled_modules)
            .field("theme_name", &self.theme_name)
            .field("symbol_preset", &self.symbol_preset)
            .field("keybinding_profile", &self.keybinding_profile)
            .field("keybinding_scope_hint", &self.keybinding_scope_hint)
            .finish()
    }
}

struct ProviderPreset {
    id: &'static str,
    auth_env_var: &'static str,
    models: &'static [&'static str],
}

const PROVIDERS: [ProviderPreset; 5] = [
    ProviderPreset {
        id: "anthropic",
        auth_env_var: "ANTHROPIC_API_KEY",
        models: &["claude-sonnet-4-5", "claude-opus-4-1", "claude-haiku-3-5"],
    },
    ProviderPreset {
        id: "openai",
        auth_env_var: "OPENAI_API_KEY",
        models: &["gpt-5", "gpt-5-mini", "o3"],
    },
    ProviderPreset {
        id: "gemini",
        auth_env_var: "GEMINI_API_KEY",
        models: &[
            "gemini-2.5-pro",
            "gemini-2.5-flash",
            "gemini-2.5-flash-lite",
        ],
    },
    ProviderPreset {
        id: "local-vllm",
        auth_env_var: "VLLM_API_KEY",
        models: &["Qwen3-32B-FP8", "Qwen3-14B", "DeepSeek-R1-Distill-32B"],
    },
    ProviderPreset {
        id: "ollama",
        auth_env_var: "OLLAMA_API_KEY",
        models: &["qwen3:32b", "qwen3:14b", "llama3.3:70b"],
    },
];

const EFFORTS: [ThinkingEffort; 7] = [
    ThinkingEffort::Off,
    ThinkingEffort::Minimal,
    ThinkingEffort::Low,
    ThinkingEffort::Medium,
    ThinkingEffort::High,
    ThinkingEffort::Xhigh,
    ThinkingEffort::Max,
];

const TOOL_PACKS: [&str; 4] = ["standard", "safe", "full", "none"];

const OPTIONAL_MODULES: [&str; 4] = ["memory", "browser", "mcp", "mesh"];

const FEATURED_THEMES: [&str; 12] = [
    "dark",
    "light",
    "alabaster",
    "amethyst",
    "dark-catppuccin",
    "dark-tokyo-night",
    "dark-gruvbox",
    "dark-dracula",
    "dark-nord",
    "dark-rose-pine",
    "dark-solarized",
    "dark-one",
];

/// Stateful 6-scene first-run interactive setup wizard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetupWizardState {
    scene: SetupWizardScene,
    provider_idx: usize,
    auth_idx: usize,
    model_idx: usize,
    model_id: String,
    effort_idx: usize,
    tool_pack_idx: usize,
    module_flags: [bool; 4],
    theme_idx: usize,
    symbol_idx: usize,
    vim_enabled: bool,
    focused_row: usize,
    completed: bool,
}

impl Default for SetupWizardState {
    fn default() -> Self {
        Self::new()
    }
}

impl SetupWizardState {
    /// Start a fresh 6-scene setup wizard at Scene 1 (`Welcome`).
    pub fn new() -> Self {
        Self {
            scene: SetupWizardScene::Welcome,
            provider_idx: 0,
            auth_idx: 0,
            model_idx: 0,
            model_id: PROVIDERS[0]
                .models
                .first()
                .copied()
                .unwrap_or("claude-sonnet-4-5")
                .to_owned(),
            effort_idx: 4,    // High
            tool_pack_idx: 0, // standard
            module_flags: [true, false, true, false],
            theme_idx: 0,  // dark
            symbol_idx: 0, // unicode
            vim_enabled: false,
            focused_row: 0,
            completed: false,
        }
    }

    pub const fn scene(&self) -> SetupWizardScene {
        self.scene
    }

    pub const fn scene_index(&self) -> usize {
        self.scene.index()
    }

    pub const fn total_scenes(&self) -> usize {
        SetupWizardScene::ALL.len()
    }

    pub const fn is_completed(&self) -> bool {
        self.completed
    }

    pub const fn can_go_back(&self) -> bool {
        self.scene.prev().is_some()
    }

    pub const fn can_finish(&self) -> bool {
        matches!(self.scene, SetupWizardScene::Confirm)
    }

    pub const fn focused_row(&self) -> usize {
        self.focused_row
    }

    /// Advance to the next scene. Returns `true` if the scene changed.
    pub fn next_scene(&mut self) -> bool {
        if let Some(next) = self.scene.next() {
            self.scene = next;
            self.focused_row = 0;
            true
        } else {
            false
        }
    }

    /// Return to the previous scene. Returns `true` if the scene changed.
    pub fn prev_scene(&mut self) -> bool {
        if let Some(prev) = self.scene.prev() {
            self.scene = prev;
            self.focused_row = 0;
            true
        } else {
            false
        }
    }

    /// Move focus to the next option row inside the current scene.
    pub fn select_next(&mut self) {
        let rows = self.current_scene_row_count();
        if rows > 0 {
            self.focused_row = (self.focused_row + 1) % rows;
        }
    }

    /// Move focus to the previous option row inside the current scene.
    pub fn select_prev(&mut self) {
        let rows = self.current_scene_row_count();
        if rows > 0 {
            self.focused_row = self.focused_row.checked_sub(1).unwrap_or(rows - 1);
        }
    }

    /// Cycle or toggle the currently focused setting inside the active scene.
    pub fn cycle_focused(&mut self, forward: bool) {
        match self.scene {
            SetupWizardScene::Welcome | SetupWizardScene::Confirm => {}
            SetupWizardScene::ProviderAuth => match self.focused_row {
                0 => {
                    self.provider_idx = step_index(self.provider_idx, PROVIDERS.len(), forward);
                    self.model_idx = 0;
                    if let Some(default_model) = PROVIDERS
                        .get(self.provider_idx)
                        .and_then(|preset| preset.models.first())
                    {
                        (*default_model).clone_into(&mut self.model_id);
                    }
                    if self.selected_provider() == "local-vllm"
                        || self.selected_provider() == "ollama"
                    {
                        self.auth_idx = 2; // LocalEndpoint
                    }
                }
                _ => {
                    self.auth_idx = step_index(self.auth_idx, SetupAuthMethod::ALL.len(), forward);
                }
            },
            SetupWizardScene::ModelEffort => match self.focused_row {
                0 => {
                    if let Some(models) =
                        PROVIDERS.get(self.provider_idx).map(|preset| preset.models)
                    {
                        if !models.is_empty() {
                            self.model_idx = step_index(self.model_idx, models.len(), forward);
                            if let Some(&next_model) = models.get(self.model_idx) {
                                next_model.clone_into(&mut self.model_id);
                            }
                        }
                    }
                }
                _ => {
                    self.effort_idx = step_index(self.effort_idx, EFFORTS.len(), forward);
                }
            },
            SetupWizardScene::ModulesTools => match self.focused_row {
                0 => {
                    self.tool_pack_idx = step_index(self.tool_pack_idx, TOOL_PACKS.len(), forward);
                }
                row => {
                    let mod_idx = row.saturating_sub(1);
                    if let Some(flag) = self.module_flags.get_mut(mod_idx) {
                        *flag = !*flag;
                    }
                }
            },
            SetupWizardScene::ThemeKeybindings => match self.focused_row {
                0 => {
                    self.theme_idx = step_index(self.theme_idx, FEATURED_THEMES.len(), forward);
                }
                1 => {
                    self.symbol_idx = step_index(self.symbol_idx, SymbolPreset::ALL.len(), forward);
                }
                _ => {
                    self.vim_enabled = !self.vim_enabled;
                }
            },
        }
    }

    /// Override the model ID explicitly (sanitized single line).
    pub fn set_model_id(&mut self, model_id: impl AsRef<str>) {
        let clean = sanitize_single_line(model_id.as_ref());
        if !clean.is_empty() {
            if let Some(pos) = PROVIDERS
                .get(self.provider_idx)
                .and_then(|preset| preset.models.iter().position(|&entry| entry == clean))
            {
                self.model_idx = pos;
            }
            self.model_id = clean;
        }
    }

    pub fn selected_provider(&self) -> &'static str {
        PROVIDERS
            .get(self.provider_idx)
            .map_or("anthropic", |entry| entry.id)
    }

    pub fn selected_auth_env_var(&self) -> &'static str {
        PROVIDERS
            .get(self.provider_idx)
            .map_or("ANTHROPIC_API_KEY", |entry| entry.auth_env_var)
    }

    pub fn selected_auth_method(&self) -> SetupAuthMethod {
        SetupAuthMethod::ALL
            .get(self.auth_idx)
            .copied()
            .unwrap_or(SetupAuthMethod::EnvApiKey)
    }

    pub fn selected_model_id(&self) -> &str {
        &self.model_id
    }

    pub fn selected_effort(&self) -> ThinkingEffort {
        EFFORTS
            .get(self.effort_idx)
            .copied()
            .unwrap_or(ThinkingEffort::High)
    }

    pub fn selected_tool_pack(&self) -> &'static str {
        TOOL_PACKS
            .get(self.tool_pack_idx)
            .copied()
            .unwrap_or("standard")
    }

    pub fn enabled_modules(&self) -> Vec<String> {
        OPTIONAL_MODULES
            .iter()
            .zip(self.module_flags)
            .filter(|&(_, enabled)| enabled)
            .map(|(&name, _)| name.to_owned())
            .collect()
    }

    pub fn selected_theme_name(&self) -> &'static str {
        FEATURED_THEMES
            .get(self.theme_idx)
            .copied()
            .unwrap_or("dark")
    }

    pub fn selected_symbol_preset(&self) -> SymbolPreset {
        SymbolPreset::ALL
            .get(self.symbol_idx)
            .copied()
            .unwrap_or(SymbolPreset::Unicode)
    }

    pub const fn is_vim_enabled(&self) -> bool {
        self.vim_enabled
    }

    /// Confirm and finalize the wizard on Scene 6 (`Confirm`). Returns `None` if called before
    /// reaching `Confirm` (fail-closed).
    pub fn confirm(&mut self) -> Option<SetupWizardResult> {
        if self.scene != SetupWizardScene::Confirm {
            return None;
        }
        self.completed = true;
        Some(SetupWizardResult {
            provider: self.selected_provider().to_owned(),
            auth_method: self.selected_auth_method(),
            auth_env_var: self.selected_auth_env_var().to_owned(),
            model_id: self.model_id.clone(),
            thinking_effort: self.selected_effort(),
            tool_pack: self.selected_tool_pack().to_owned(),
            enabled_modules: self.enabled_modules(),
            theme_name: self.selected_theme_name().to_owned(),
            symbol_preset: self.selected_symbol_preset(),
            keybinding_profile: if self.vim_enabled {
                KeybindingProfile::Vim
            } else {
                KeybindingProfile::Standard
            },
            keybinding_scope_hint: KeybindingScope::Composer,
        })
    }

    /// Lines describing the active scene's choices for TUI rendering.
    pub fn scene_rows(&self) -> Vec<(String, String)> {
        match self.scene {
            SetupWizardScene::Welcome => vec![
                (
                    "Overview".to_owned(),
                    "Configure provider, model, tools, theme, and keybindings in 6 quick steps."
                        .to_owned(),
                ),
                (
                    "Security".to_owned(),
                    "Approvals stay physically isolated (R16); secrets stay in environment vars."
                        .to_owned(),
                ),
            ],
            SetupWizardScene::ProviderAuth => vec![
                ("Provider".to_owned(), self.selected_provider().to_owned()),
                (
                    "Auth Method".to_owned(),
                    format!(
                        "{} ({})",
                        self.selected_auth_method().label(),
                        self.selected_auth_env_var()
                    ),
                ),
            ],
            SetupWizardScene::ModelEffort => vec![
                ("Default Model".to_owned(), self.model_id.clone()),
                (
                    "Thinking Effort".to_owned(),
                    self.selected_effort().as_str().to_owned(),
                ),
            ],
            SetupWizardScene::ModulesTools => {
                let mut rows = vec![("Tool Pack".to_owned(), self.selected_tool_pack().to_owned())];
                for (&module, enabled) in OPTIONAL_MODULES.iter().zip(self.module_flags) {
                    rows.push((
                        format!("Module: {module}"),
                        if enabled { "enabled" } else { "disabled" }.to_owned(),
                    ));
                }
                rows
            }
            SetupWizardScene::ThemeKeybindings => vec![
                ("Theme".to_owned(), self.selected_theme_name().to_owned()),
                (
                    "Symbol Preset".to_owned(),
                    self.selected_symbol_preset().as_str().to_owned(),
                ),
                (
                    "Keybindings".to_owned(),
                    if self.vim_enabled {
                        KeybindingProfile::Vim.label()
                    } else {
                        KeybindingProfile::Standard.label()
                    }
                    .to_owned(),
                ),
            ],
            SetupWizardScene::Confirm => vec![
                (
                    "Provider & Auth".to_owned(),
                    format!(
                        "{} ({})",
                        self.selected_provider(),
                        self.selected_auth_method().label()
                    ),
                ),
                (
                    "Model & Effort".to_owned(),
                    format!("{} · {}", self.model_id, self.selected_effort().as_str()),
                ),
                (
                    "Tools & Modules".to_owned(),
                    format!(
                        "{} · [{}]",
                        self.selected_tool_pack(),
                        self.enabled_modules().join(", ")
                    ),
                ),
                (
                    "Look & Keys".to_owned(),
                    format!(
                        "{} · {} · {}",
                        self.selected_theme_name(),
                        self.selected_symbol_preset().as_str(),
                        if self.vim_enabled { "vim" } else { "standard" }
                    ),
                ),
            ],
        }
    }

    const fn current_scene_row_count(&self) -> usize {
        match self.scene {
            SetupWizardScene::Welcome
            | SetupWizardScene::ProviderAuth
            | SetupWizardScene::ModelEffort => 2,
            SetupWizardScene::ModulesTools => 5,
            SetupWizardScene::ThemeKeybindings => 3,
            SetupWizardScene::Confirm => 4,
        }
    }
}

const fn step_index(current: usize, len: usize, forward: bool) -> usize {
    if len == 0 {
        return 0;
    }
    if forward {
        (current + 1) % len
    } else if current == 0 {
        len - 1
    } else {
        current - 1
    }
}
