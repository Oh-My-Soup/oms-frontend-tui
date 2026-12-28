//! The settings that `/settings` shows and changes: their names, values and explanations.
//!
//! The interface itself owns its appearance. Everything else belongs to the program that hosts it,
//! which describes the settings in a [`SettingsSnapshot`] and applies the changes.

use crate::{
    app::UiChromeConfig,
    composer::ComposerShapeId,
    status_presets::StatusBarPreset,
    terminal_caps::ViewportMode,
    theme::{BUILTIN_THEME_NAMES, SymbolPreset, builtin_theme_description},
    tsp::sanitize_single_line,
};

/// How the session answers permission requests. Everything but the default is always visible in
/// the status bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ApprovalIndicator {
    /// Ask for what the rules of the runtime do not allow anyway.
    #[default]
    Default,
    /// Ask before every tool.
    AskAll,
    /// Ask only for restricted paths.
    Yolo,
    /// Never ask.
    AutoApprove,
}

impl ApprovalIndicator {
    /// The text in the status bar, or `None` for the default.
    pub const fn label(self) -> Option<&'static str> {
        match self {
            Self::Default => None,
            Self::AskAll => Some("ASK-ALL"),
            Self::Yolo => Some("YOLO"),
            Self::AutoApprove => Some("AUTO-APPROVE"),
        }
    }

    /// Whether tools run without anybody being asked.
    pub const fn is_unattended(self) -> bool {
        match self {
            Self::Default | Self::AskAll => false,
            Self::Yolo | Self::AutoApprove => true,
        }
    }
}

/// The parts of the settings panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingGroup {
    Permissions,
    Agent,
    Appearance,
    /// Only shown. Changed with other commands or in the config file.
    ReadOnly,
}

impl SettingGroup {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Permissions => "Permissions",
            Self::Agent => "Agent",
            Self::Appearance => "Appearance",
            Self::ReadOnly => "Config (read-only here)",
        }
    }
}

/// A value of a setting and what it means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettingChoice {
    pub value: &'static str,
    pub description: &'static str,
}

const fn choice(value: &'static str, description: &'static str) -> SettingChoice {
    SettingChoice { value, description }
}

/// The 10 semantic tabs of the `/settings` overlay matching upstream `oh-my-soup` `pages.ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SettingsTab {
    Appearance,
    Model,
    Interaction,
    Context,
    Memory,
    Files,
    Shell,
    Tools,
    Tasks,
    Providers,
}

impl SettingsTab {
    /// All 10 settings tabs in canonical order.
    pub const ALL: [Self; 10] = [
        Self::Appearance,
        Self::Model,
        Self::Interaction,
        Self::Context,
        Self::Memory,
        Self::Files,
        Self::Shell,
        Self::Tools,
        Self::Tasks,
        Self::Providers,
    ];

    /// Short tab title shown in the `/settings` tab strip.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Model => "Model",
            Self::Interaction => "Interaction",
            Self::Context => "Context",
            Self::Memory => "Memory",
            Self::Files => "Files",
            Self::Shell => "Shell",
            Self::Tools => "Tools",
            Self::Tasks => "Tasks",
            Self::Providers => "Providers",
        }
    }

    /// Lead sentence describing the settings on this tab.
    pub const fn lead(self) -> &'static str {
        match self {
            Self::Appearance => "Theme, composer, symbols, status bar and viewport rendering.",
            Self::Model => "Thinking effort, default provider and default model.",
            Self::Interaction => "Approvals, Vim modal input and keyboard behavior.",
            Self::Context => "Transcript grouping and context window controls.",
            Self::Memory => "What oms remembers across sessions and where it keeps it.",
            Self::Files => "Restricted paths and file access boundaries.",
            Self::Shell => "Shell command sandboxing and isolation.",
            Self::Tools => "Built-in tool packs and denied tools.",
            Self::Tasks => "Execution modes and task automation.",
            Self::Providers => "Observer telemetry, config path and mesh endpoints.",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        let lower = raw.trim().to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|tab| tab.label().eq_ignore_ascii_case(&lower))
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Appearance => Self::Model,
            Self::Model => Self::Interaction,
            Self::Interaction => Self::Context,
            Self::Context => Self::Memory,
            Self::Memory => Self::Files,
            Self::Files => Self::Shell,
            Self::Shell => Self::Tools,
            Self::Tools => Self::Tasks,
            Self::Tasks => Self::Providers,
            Self::Providers => Self::Appearance,
        }
    }

    pub const fn prev(self) -> Self {
        match self {
            Self::Appearance => Self::Providers,
            Self::Model => Self::Appearance,
            Self::Interaction => Self::Model,
            Self::Context => Self::Interaction,
            Self::Memory => Self::Context,
            Self::Files => Self::Memory,
            Self::Shell => Self::Files,
            Self::Tools => Self::Shell,
            Self::Tasks => Self::Tools,
            Self::Providers => Self::Tasks,
        }
    }

    pub const fn index(self) -> usize {
        match self {
            Self::Appearance => 0,
            Self::Model => 1,
            Self::Interaction => 2,
            Self::Context => 3,
            Self::Memory => 4,
            Self::Files => 5,
            Self::Shell => 6,
            Self::Tools => 7,
            Self::Tasks => 8,
            Self::Providers => 9,
        }
    }
}

/// Everything that the settings panel shows, in the order of its rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SettingKey {
    ApprovalMode,
    ShellSandbox,
    BrowserPublicSubresources,
    ThinkingEffort,
    ExecutionMode,
    ToolPack,
    Memory,
    Observer,
    Theme,
    ComposerShape,
    ExpandedOutput,
    SymbolPreset,
    StatusPreset,
    ViewportMode,
    VimMode,
    ReadGroupCollapse,
    DefaultProvider,
    DefaultModel,
    ConfigPath,
    DeniedTools,
    RestrictedPaths,
    MeshListen,
    MeshControlPlane,
    MeshNodeName,
}

impl SettingKey {
    pub const ALL: [Self; 24] = [
        Self::ApprovalMode,
        Self::ShellSandbox,
        Self::BrowserPublicSubresources,
        Self::ThinkingEffort,
        Self::ExecutionMode,
        Self::ToolPack,
        Self::Memory,
        Self::Observer,
        Self::Theme,
        Self::ComposerShape,
        Self::ExpandedOutput,
        Self::SymbolPreset,
        Self::StatusPreset,
        Self::ViewportMode,
        Self::VimMode,
        Self::ReadGroupCollapse,
        Self::DefaultProvider,
        Self::DefaultModel,
        Self::ConfigPath,
        Self::DeniedTools,
        Self::RestrictedPaths,
        Self::MeshListen,
        Self::MeshControlPlane,
        Self::MeshNodeName,
    ];

    /// The name that `/settings <name> <value>` takes.
    pub const fn name(self) -> &'static str {
        match self {
            Self::ApprovalMode => "approval",
            Self::ShellSandbox => "sandbox",
            Self::BrowserPublicSubresources => "browser-subresources",
            Self::ThinkingEffort => "effort",
            Self::ExecutionMode => "mode",
            Self::ToolPack => "tools",
            Self::Memory => "memory",
            Self::Observer => "observer",
            Self::Theme => "theme",
            Self::ComposerShape => "shape",
            Self::ExpandedOutput => "expanded",
            Self::SymbolPreset => "symbols",
            Self::StatusPreset => "status-preset",
            Self::ViewportMode => "viewport",
            Self::VimMode => "vim",
            Self::ReadGroupCollapse => "collapse-reads",
            Self::DefaultProvider => "provider",
            Self::DefaultModel => "model",
            Self::ConfigPath => "config",
            Self::DeniedTools => "denied-tools",
            Self::RestrictedPaths => "restricted-paths",
            Self::MeshListen => "mesh-listen",
            Self::MeshControlPlane => "mesh-control-plane",
            Self::MeshNodeName => "mesh-node-name",
        }
    }

    /// Find a setting by its name or by its key in the config file, in any letter case.
    pub fn parse(raw: &str) -> Option<Self> {
        let name = raw.trim().to_ascii_lowercase().replace('_', "-");
        let config_key = match name.as_str() {
            "approval-mode" => Self::ApprovalMode,
            "shell-sandbox" => Self::ShellSandbox,
            "browser-public-subresources" => Self::BrowserPublicSubresources,
            "thinking-effort" => Self::ThinkingEffort,
            "composer-shape" => Self::ComposerShape,
            "symbol-preset" => Self::SymbolPreset,
            "status-bar-preset" => Self::StatusPreset,
            "viewport-mode" => Self::ViewportMode,
            "vim-mode" => Self::VimMode,
            "read-group-collapse" => Self::ReadGroupCollapse,
            "default-provider" => Self::DefaultProvider,
            "default-model" => Self::DefaultModel,
            _ => return Self::ALL.into_iter().find(|key| key.name() == name),
        };
        Some(config_key)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::ApprovalMode => "Approval mode",
            Self::ShellSandbox => "Shell sandbox",
            Self::BrowserPublicSubresources => "Public files in browser pages",
            Self::ThinkingEffort => "Thinking effort",
            Self::ExecutionMode => "Execution mode",
            Self::ToolPack => "Tool pack",
            Self::Memory => "Memory",
            Self::Observer => "Observer",
            Self::Theme => "Theme",
            Self::ComposerShape => "Composer shape",
            Self::ExpandedOutput => "Expanded output",
            Self::SymbolPreset => "Symbol preset",
            Self::StatusPreset => "Status bar preset",
            Self::ViewportMode => "Viewport mode",
            Self::VimMode => "Vim modal editing",
            Self::ReadGroupCollapse => "Collapse consecutive reads",
            Self::DefaultProvider => "Default provider",
            Self::DefaultModel => "Default model",
            Self::ConfigPath => "Config file",
            Self::DeniedTools => "Denied tools",
            Self::RestrictedPaths => "Restricted paths",
            Self::MeshListen => "Mesh address",
            Self::MeshControlPlane => "Mesh control plane",
            Self::MeshNodeName => "Mesh node name",
        }
    }

    pub const fn group(self) -> SettingGroup {
        match self {
            Self::ApprovalMode | Self::ShellSandbox | Self::BrowserPublicSubresources => {
                SettingGroup::Permissions
            }
            Self::ThinkingEffort
            | Self::ExecutionMode
            | Self::ToolPack
            | Self::Memory
            | Self::Observer => SettingGroup::Agent,
            Self::Theme
            | Self::ComposerShape
            | Self::ExpandedOutput
            | Self::SymbolPreset
            | Self::StatusPreset
            | Self::ViewportMode
            | Self::VimMode
            | Self::ReadGroupCollapse => SettingGroup::Appearance,
            Self::DefaultProvider
            | Self::DefaultModel
            | Self::ConfigPath
            | Self::DeniedTools
            | Self::RestrictedPaths
            | Self::MeshListen
            | Self::MeshControlPlane
            | Self::MeshNodeName => SettingGroup::ReadOnly,
        }
    }

    /// Which of the 10 `/settings` tabs owns this setting.
    pub const fn tab(self) -> SettingsTab {
        match self {
            Self::Theme
            | Self::ComposerShape
            | Self::ExpandedOutput
            | Self::SymbolPreset
            | Self::StatusPreset
            | Self::ViewportMode => SettingsTab::Appearance,
            Self::ThinkingEffort | Self::DefaultProvider | Self::DefaultModel => SettingsTab::Model,
            Self::ApprovalMode | Self::VimMode => SettingsTab::Interaction,
            Self::ReadGroupCollapse => SettingsTab::Context,
            Self::Memory => SettingsTab::Memory,
            Self::RestrictedPaths => SettingsTab::Files,
            Self::ShellSandbox => SettingsTab::Shell,
            Self::ToolPack | Self::DeniedTools | Self::BrowserPublicSubresources => {
                SettingsTab::Tools
            }
            Self::ExecutionMode => SettingsTab::Tasks,
            Self::Observer
            | Self::ConfigPath
            | Self::MeshListen
            | Self::MeshControlPlane
            | Self::MeshNodeName => SettingsTab::Providers,
        }
    }

    /// What the setting is about. For a read-only one, how to change it.
    pub const fn description(self) -> &'static str {
        match self {
            Self::ApprovalMode => "When the agent asks before it uses a tool",
            Self::ShellSandbox => "What shell commands can reach",
            Self::BrowserPublicSubresources => {
                "Whether browser pages may load files from any public address"
            }
            Self::ThinkingEffort => "How much the model reasons before it answers",
            Self::ExecutionMode => "Whether the agent may change anything",
            Self::ToolPack => "Which built-in tools the agent has",
            Self::Memory => "Where the agent keeps what it should remember",
            Self::Observer => "Whether a record of the session goes to the observer",
            Self::Theme => "Colors of the interface (103 built-in palettes)",
            Self::ComposerShape => "Frame of the input box",
            Self::ExpandedOutput => {
                "Whether reasoning and long tool output are shown in full (Ctrl+O)"
            }
            Self::SymbolPreset => "Glyph set for borders, spinners, and icons",
            Self::StatusPreset => "Which telemetry segments appear in the status bar",
            Self::ViewportMode => {
                "Fullscreen alternate screen or inline scrollback (takes effect on next start or after Ctrl+G editor)"
            }
            Self::VimMode => "Enable Vim Normal/Insert/Visual/Command-line composer editing",
            Self::ReadGroupCollapse => "Collapse 2+ consecutive read_file calls into one card",
            Self::DefaultProvider => "Switch with /provider, or set `default_provider` in the file",
            Self::DefaultModel => "Switch with /model, or set `default_model` in the file",
            Self::ConfigPath => "Edit the file, then run /reload",
            Self::DeniedTools => "Always refused. Set `denied_tools` in the config file",
            Self::RestrictedPaths => {
                "Always ask, also with YOLO. Set `restricted_paths` in the config file"
            }
            Self::MeshListen => "Where other nodes can connect. Set `mesh_listen` in the file",
            Self::MeshControlPlane => "The mesh to join. Set `mesh_control_plane` in the file",
            Self::MeshNodeName => "The name of this node. Set `mesh_node_name` in the file",
        }
    }

    /// The values to choose from. Empty for what is only shown.
    pub fn choices(self) -> Vec<SettingChoice> {
        match self {
            Self::ApprovalMode => vec![
                choice(
                    "default",
                    "Ask before a tool writes, runs a program or uses the network",
                ),
                choice("prompt-all", "Ask before every tool, also to read"),
                choice("yolo", "Never ask, except for restricted paths"),
            ],
            Self::ShellSandbox => vec![
                choice("workspace", "Write only to the workspace, no network"),
                choice("off", "Shell commands have all your rights"),
            ],
            Self::BrowserPublicSubresources => vec![
                choice(
                    "false",
                    "Only from the page itself and from `browser_origins`",
                ),
                choice("true", "From any public address"),
            ],
            Self::ThinkingEffort => vec![
                choice("off", "No reasoning"),
                choice("minimal", "As little as possible"),
                choice("low", "Short reasoning, quick answers"),
                choice("medium", "Balanced"),
                choice("high", "Thorough"),
                choice("xhigh", "Very thorough"),
                choice("max", "As much as the model can"),
            ],
            Self::ExecutionMode => vec![
                choice("normal", "The agent may use all of its tools"),
                choice("plan", "Read-only, to make a plan"),
                choice("explore", "Read-only, to look around"),
            ],
            Self::ToolPack => vec![
                choice("standard", "Files, board and shell"),
                choice("safe", "Read-only files"),
                choice("full", "Every tool of this build"),
                choice("none", "No built-in tools"),
            ],
            Self::Memory => vec![
                choice("mnemopi", "Searchable long-term memory"),
                choice("local", "Simple memory of past sessions"),
                choice("off", "Remember nothing"),
            ],
            Self::Observer => vec![
                choice("observational", "Send redacted events to the observer"),
                choice("off", "Send nothing"),
            ],
            Self::Theme => BUILTIN_THEME_NAMES
                .into_iter()
                .map(|name| choice(name, builtin_theme_description(name)))
                .collect(),
            Self::ComposerShape => ComposerShapeId::ALL
                .into_iter()
                .map(|shape| choice(shape.as_str(), shape.description()))
                .collect(),
            Self::ExpandedOutput => vec![
                choice("off", "Show the start of long output"),
                choice("on", "Show everything"),
            ],
            Self::SymbolPreset => SymbolPreset::ALL
                .into_iter()
                .map(|preset| choice(preset.as_str(), preset.description()))
                .collect(),
            Self::StatusPreset => StatusBarPreset::ALL
                .into_iter()
                .map(|preset| choice(preset.as_str(), preset.description()))
                .collect(),
            Self::ViewportMode => ViewportMode::ALL
                .into_iter()
                .map(|mode| choice(mode.as_str(), mode.description()))
                .collect(),
            Self::VimMode => vec![
                choice("off", "Standard readline composer editing"),
                choice("on", "Modal Vim Normal/Insert/Visual/Command-line editing"),
            ],
            Self::ReadGroupCollapse => vec![
                choice(
                    "on",
                    "Collapse 2+ consecutive read_file calls into one card",
                ),
                choice("off", "Render every read_file call as its own card"),
            ],
            Self::DefaultProvider
            | Self::DefaultModel
            | Self::ConfigPath
            | Self::DeniedTools
            | Self::RestrictedPaths
            | Self::MeshListen
            | Self::MeshControlPlane
            | Self::MeshNodeName => Vec::new(),
        }
    }

    /// The value among [`Self::choices`] that `raw` names, in any letter case.
    pub fn parse_value(self, raw: &str) -> Option<&'static str> {
        let raw = raw.trim();
        self.choices()
            .into_iter()
            .map(|choice| choice.value)
            .find(|value| value.eq_ignore_ascii_case(raw))
    }

    /// Whether this setting is one of the 3 core interface-owned settings always shown in the
    /// default unfiltered `All` view even when no host snapshot is attached.
    pub const fn is_core_own_setting(self) -> bool {
        matches!(
            self,
            Self::Theme | Self::ComposerShape | Self::ExpandedOutput
        )
    }

    /// The value that the interface itself has for this setting, or `None` if it belongs to the
    /// host.
    pub fn own_value(self, chrome: &UiChromeConfig) -> Option<&str> {
        match self {
            Self::Theme => Some(&chrome.theme_name),
            Self::ComposerShape => Some(chrome.composer_shape.as_str()),
            Self::ExpandedOutput => Some(if chrome.expanded { "on" } else { "off" }),
            Self::SymbolPreset => Some(chrome.symbol_preset.as_str()),
            Self::StatusPreset => Some(chrome.status_bar_preset.as_str()),
            Self::ViewportMode => Some(chrome.viewport_mode.as_str()),
            Self::VimMode => Some(if chrome.vim_mode { "on" } else { "off" }),
            Self::ReadGroupCollapse => Some(if chrome.collapse_read_groups {
                "on"
            } else {
                "off"
            }),
            Self::ApprovalMode
            | Self::ShellSandbox
            | Self::BrowserPublicSubresources
            | Self::ThinkingEffort
            | Self::ExecutionMode
            | Self::ToolPack
            | Self::Memory
            | Self::Observer
            | Self::DefaultProvider
            | Self::DefaultModel
            | Self::ConfigPath
            | Self::DeniedTools
            | Self::RestrictedPaths
            | Self::MeshListen
            | Self::MeshControlPlane
            | Self::MeshNodeName => None,
        }
    }
}

/// A setting as it is in effect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingRow {
    pub key: SettingKey,
    pub value: String,
    /// The values that this host can apply. Empty if the setting is only shown.
    pub choices: Vec<&'static str>,
    /// Something to know about the value, for example that it holds only for this run.
    pub note: Option<String>,
}

impl SettingRow {
    /// A row that only informs.
    pub fn read_only(key: SettingKey, value: impl Into<String>) -> Self {
        Self {
            key,
            value: value.into(),
            choices: Vec::new(),
            note: None,
        }
    }

    /// A row that offers every value of the setting.
    pub fn editable(key: SettingKey, value: impl Into<String>) -> Self {
        Self {
            key,
            value: value.into(),
            choices: key
                .choices()
                .into_iter()
                .map(|choice| choice.value)
                .collect(),
            note: None,
        }
    }

    pub fn is_editable(&self) -> bool {
        !self.choices.is_empty()
    }
}

/// The settings of the host as they are in effect.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SettingsSnapshot {
    /// The rows of the host. The interface adds its own.
    pub rows: Vec<SettingRow>,
    pub approval: ApprovalIndicator,
    /// The number of the last change that is part of this snapshot, see
    /// [`WorkerRequest::ChangeSetting`](crate::WorkerRequest::ChangeSetting).
    pub applied_change: u64,
    /// Why the last change did not work as asked.
    pub problem: Option<String>,
}

impl SettingsSnapshot {
    /// The rows of the panel in their order for the default `All` view: those of the host, plus
    /// the 3 core appearance settings of the interface (`Theme`, `ComposerShape`, `ExpandedOutput`)
    /// with their live values from `chrome`.
    pub(crate) fn all_rows(&self, chrome: &UiChromeConfig) -> Vec<SettingRow> {
        SettingKey::ALL
            .into_iter()
            .filter_map(|key| {
                if key.is_core_own_setting() {
                    if let Some(value) = key.own_value(chrome) {
                        return Some(SettingRow::editable(key, sanitize_single_line(value)));
                    }
                }
                let host_row = self.rows.iter().find(|row| row.key == key).cloned()?;
                if let Some(value) = key.own_value(chrome) {
                    return Some(SettingRow::editable(key, sanitize_single_line(value)));
                }
                Some(host_row)
            })
            .collect()
    }

    /// All rows including every extended interface-owned setting (`SymbolPreset`, `StatusPreset`,
    /// `ViewportMode`, `VimMode`, `ReadGroupCollapse`) plus host rows — used by the 10-tab
    /// `/settings` views and `/settings <name> <value>` commands.
    pub(crate) fn all_rows_with_extended_sections(
        &self,
        chrome: &UiChromeConfig,
    ) -> Vec<SettingRow> {
        SettingKey::ALL
            .into_iter()
            .filter_map(|key| {
                if let Some(value) = key.own_value(chrome) {
                    return Some(SettingRow::editable(key, sanitize_single_line(value)));
                }
                self.rows.iter().find(|row| row.key == key).cloned()
            })
            .collect()
    }

    /// Rows belonging to one of the 10 [`SettingsTab`] pages.
    pub fn rows_for_tab(&self, chrome: &UiChromeConfig, tab: SettingsTab) -> Vec<SettingRow> {
        self.all_rows_with_extended_sections(chrome)
            .into_iter()
            .filter(|row| row.key.tab() == tab)
            .collect()
    }

    /// Texts of a host can quote a config file, so remove what a terminal would act on.
    pub(crate) fn sanitized(mut self) -> Self {
        for row in &mut self.rows {
            row.value = sanitize_single_line(&row.value);
            row.note = row.note.as_deref().map(sanitize_single_line);
        }
        self.problem = self.problem.as_deref().map(sanitize_single_line);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_setting_is_found_by_its_name_and_its_config_key() {
        for key in SettingKey::ALL {
            assert_eq!(SettingKey::parse(key.name()), Some(key));
        }
        for (config_key, key) in [
            ("approval_mode", SettingKey::ApprovalMode),
            ("shell_sandbox", SettingKey::ShellSandbox),
            (
                "browser_public_subresources",
                SettingKey::BrowserPublicSubresources,
            ),
            ("Thinking_Effort", SettingKey::ThinkingEffort),
            ("composer_shape", SettingKey::ComposerShape),
            ("restricted_paths", SettingKey::RestrictedPaths),
            ("mesh_control_plane", SettingKey::MeshControlPlane),
        ] {
            assert_eq!(SettingKey::parse(config_key), Some(key), "{config_key}");
        }
        assert_eq!(SettingKey::parse("yolo"), None);
    }

    #[test]
    fn the_interface_answers_for_its_own_settings_and_the_host_for_the_rest() {
        let chrome = UiChromeConfig {
            theme_name: "light".to_owned(),
            ..UiChromeConfig::default()
        };
        let mut snapshot = SettingsSnapshot::default();
        let keys = |rows: &[SettingRow]| rows.iter().map(|row| row.key).collect::<Vec<_>>();
        let own = [
            SettingKey::Theme,
            SettingKey::ComposerShape,
            SettingKey::ExpandedOutput,
        ];
        assert_eq!(keys(&snapshot.all_rows(&chrome)), own);

        // A host cannot claim another theme than the one on the screen.
        snapshot.rows = vec![
            SettingRow::editable(SettingKey::Theme, "dark"),
            SettingRow::editable(SettingKey::ApprovalMode, "yolo"),
        ];
        let rows = snapshot.all_rows(&chrome);
        assert_eq!(keys(&rows)[0], SettingKey::ApprovalMode);
        assert_eq!(rows[1].value, "light");
        assert_eq!(rows.len(), 1 + own.len());
    }
}
