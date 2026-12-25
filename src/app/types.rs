//! Public data models and visual chrome configuration for [`super::TuiAppState`].

use std::path::PathBuf;

use oms_contracts::{
    ApprovalRequest, BranchId, EffectLifecycleState, HostUiRequest, LeaseEpoch, LogicalCallId,
    ProviderFinishReason, RunId, SessionId, TurnId,
};

use crate::{
    actions::ToolOutputVisibility,
    composer::ComposerShapeId,
    settings::ApprovalIndicator,
    status_presets::StatusBarPreset,
    terminal_caps::ViewportMode,
    theme::{AutoThemeSelector, OmsTheme, SymbolPreset, ThinkingEffort},
};

/// What an inline notice in the transcript tells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NoticeLevel {
    /// The answer to a command. Nothing is wrong.
    Info,
    /// Something that the user asked for was done.
    Success,
    /// Something needs attention, such as an unknown argument or a feature that is not available.
    Warning,
    /// Something failed.
    Error,
}

/// Structured view of a single tool invocation rendered in the transcript.
///
/// Tools NEVER emit raw ANSI; all text and `details_json` entries are sanitized
/// and formatted cleanly by the frontend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolExecutionView {
    pub logical_call_id: LogicalCallId,
    pub tool_name: String,
    pub state: EffectLifecycleState,
    pub progress_messages: Vec<String>,
    pub bytes_processed: Option<u64>,
    pub total_bytes: Option<u64>,
    pub output_text: Vec<String>,
    pub details_lines: Vec<String>,
    pub artifacts: Vec<String>,
    pub is_error: bool,
    pub terminal_summary: Option<String>,
}

impl ToolExecutionView {
    /// Whether the call has no outcome yet. It may still wait for approval.
    pub(crate) const fn is_pending(&self) -> bool {
        match self.state {
            EffectLifecycleState::Proposed
            | EffectLifecycleState::Prepared
            | EffectLifecycleState::Authorized
            | EffectLifecycleState::DispatchCommitted
            | EffectLifecycleState::Dispatched => true,
            EffectLifecycleState::Completed
            | EffectLifecycleState::Recorded
            | EffectLifecycleState::Failed
            | EffectLifecycleState::Denied
            | EffectLifecycleState::Cancelled
            | EffectLifecycleState::OutcomeUnknown => false,
        }
    }
}

/// A single entry in the TUI transcript (`Main` surface region).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TranscriptEntry {
    User {
        text: String,
    },
    Assistant {
        turn_id: TurnId,
        text: String,
        completed: bool,
        finish_reason: Option<ProviderFinishReason>,
    },
    Tool(ToolExecutionView),
    Notice {
        level: NoticeLevel,
        code: String,
        message: String,
    },
}

/// Dock status bar state (`Dock` surface region).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockStatus {
    pub session_id: Option<SessionId>,
    pub branch_id: Option<BranchId>,
    pub lease_epoch: Option<LeaseEpoch>,
    pub active_run_id: Option<RunId>,
    pub active_turn_id: Option<TurnId>,
    pub status_label: String,
    pub pending_host_ui: Option<HostUiRequest>,
    pub tsp_credits_available: usize,
}

impl Default for DockStatus {
    fn default() -> Self {
        Self {
            session_id: None,
            branch_id: None,
            lease_epoch: None,
            active_run_id: None,
            active_turn_id: None,
            status_label: "Idle".to_owned(),
            pending_host_ui: None,
            tsp_credits_available: crate::tsp::TSP_DEFAULT_CREDITS,
        }
    }
}

/// Highlighted option inside the display-only approval modal (`Layer` / `Dock` surface region).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalModalSelection {
    ApproveOnce,
    ApproveForScope,
    Deny,
}

impl ApprovalModalSelection {
    /// Move cursor up across `[ApproveOnce, ApproveForScope, Deny]`.
    pub const fn prev(self) -> Self {
        match self {
            Self::ApproveOnce => Self::Deny,
            Self::ApproveForScope => Self::ApproveOnce,
            Self::Deny => Self::ApproveForScope,
        }
    }

    /// Move cursor down across `[ApproveOnce, ApproveForScope, Deny]`.
    pub const fn next(self) -> Self {
        match self {
            Self::ApproveOnce => Self::ApproveForScope,
            Self::ApproveForScope => Self::Deny,
            Self::Deny => Self::ApproveOnce,
        }
    }
}

/// Display-only approval modal state rendered in the `Layer` / `Dock` overlay.
///
/// **Security Note (`R16`)**: Mutating this display state NEVER resolves or authorizes a
/// [`oms_contracts::ApprovalDecision`]; actual approvals travel exclusively through
/// [`crate::approval::TrustedTuiApprovalChannel`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalModalState {
    pub request: ApprovalRequest,
    pub selected: ApprovalModalSelection,
    /// Rows of the request text scrolled off above the visible part.
    pub scroll: usize,
}

/// Thinking trace associated with an assistant turn (`thinking_text` + streamed token count).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ThinkingTrace {
    pub thinking_text: String,
    pub tokens: u64,
}

/// Rendering layout profile selector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TuiLayoutMode {
    /// Automatically preserves Phase 2 contract framing for untouched `TuiAppState::new()` callers,
    /// while activating 1:1 `oh-my-soup` `AppFrame` chrome whenever `chrome`, `composer`,
    /// `thinking_traces`, or `scroll_offset` is configured.
    #[default]
    Auto,
    /// Always render the 1:1 `oh-my-soup` graphical `AppFrame` (Welcome Card, Powerline Status Bar,
    /// 8 Composer Shapes, `#221d1a` User Bubbles, Assistant Thinking/Markdown, Rounded Tool Cards,
    /// Shimmering `Working…` Dock Row, and Rounded Dock `ApprovalDialog`).
    OhMySoup,
    /// Force Phase 2 diagnostic boxed region view.
    Phase2Contract,
}

/// Visual chrome configuration matching `oh-my-soup` v18.20.11 1:1.
#[derive(Debug, Clone, PartialEq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent display flags exposed as public fields"
)]
pub struct UiChromeConfig {
    pub version: String,
    pub model_label: String,
    pub thinking_effort: ThinkingEffort,
    pub cwd_display: String,
    pub home_dir: Option<String>,
    pub git_branch: Option<String>,
    pub git_dirty: bool,
    pub context_used_tokens: u64,
    pub context_window_tokens: u64,
    pub composer_shape: ComposerShapeId,
    pub theme_name: String,
    pub custom_theme: Option<OmsTheme>,
    pub custom_themes_dir: Option<PathBuf>,
    pub auto_theme: Option<AutoThemeSelector>,
    pub symbol_preset: SymbolPreset,
    pub status_bar_preset: StatusBarPreset,
    pub viewport_mode: ViewportMode,
    /// Whether Vim modal composer editing is active (toggleable in `/settings`).
    pub vim_mode: bool,
    /// Collapse 2+ consecutive completed `read_file` tool calls into one compact summary card.
    pub collapse_read_groups: bool,
    /// How permission requests are answered. The status bar shows it unless it is the default.
    pub approval: ApprovalIndicator,
    pub show_welcome: bool,
    pub expanded: bool,
    pub show_thinking: bool,
    /// Tool card body visibility mode cycled via `Ctrl+Shift+O`.
    pub tool_visibility: ToolOutputVisibility,
    /// Show inline numbered link hints (`[1]`, `[2]`, …) toggled via `Alt+O`.
    pub show_link_hints: bool,
    pub tok_per_sec: Option<f64>,
    pub turn_started_at_ms: Option<u64>,
    pub intro_started_at_ms: Option<u64>,
    pub now_ms: u64,
    pub tip_index: usize,
    pub custom_tip: Option<String>,
}

impl Default for UiChromeConfig {
    fn default() -> Self {
        Self {
            version: "0.2.0".to_owned(),
            model_label: "Qwen3-32B FP8 (local-vllm)".to_owned(),
            thinking_effort: ThinkingEffort::High,
            cwd_display: "~".to_owned(),
            home_dir: None,
            git_branch: None,
            git_dirty: false,
            context_used_tokens: 0,
            context_window_tokens: 131_072,
            composer_shape: ComposerShapeId::Box,
            theme_name: "dark".to_owned(),
            custom_theme: None,
            custom_themes_dir: None,
            auto_theme: None,
            symbol_preset: SymbolPreset::Unicode,
            status_bar_preset: StatusBarPreset::Default,
            viewport_mode: ViewportMode::Fullscreen,
            vim_mode: false,
            collapse_read_groups: true,
            approval: ApprovalIndicator::Default,
            show_welcome: true,
            expanded: false,
            show_thinking: false,
            tool_visibility: ToolOutputVisibility::Collapsed,
            show_link_hints: false,
            tok_per_sec: None,
            turn_started_at_ms: None,
            intro_started_at_ms: None,
            now_ms: 3_000,
            tip_index: 5,
            custom_tip: None,
        }
    }
}

impl UiChromeConfig {
    /// Materialize `self.auto_theme` once against `terminal_is_light` and `self.custom_themes_dir`
    /// into `self.theme_name` and `self.custom_theme` so 60 FPS frame draws never perform env or
    /// filesystem I/O.
    pub fn resolve_auto_theme(&mut self, terminal_is_light: bool) {
        let Some(auto) = self.auto_theme.as_ref() else {
            return;
        };
        let chosen = auto.selected_theme_name(terminal_is_light);
        let env_matches = auto.appearance != crate::theme::ThemeAppearance::Auto
            || terminal_is_light == crate::theme::terminal_is_light_from_env();
        if let Some(builtin) = OmsTheme::builtin(chosen) {
            self.theme_name.clone_from(&builtin.name);
            self.custom_theme = (!env_matches).then_some(builtin);
            return;
        }
        let resolved = auto.resolve(terminal_is_light, self.custom_themes_dir.as_deref());
        self.theme_name.clone_from(&resolved.name);
        self.custom_theme = Some(resolved);
    }

    /// Configure automatic light/dark selection and immediately materialize the resolved palette.
    pub fn apply_auto_theme(&mut self, selector: AutoThemeSelector, terminal_is_light: bool) {
        self.auto_theme = Some(selector);
        self.resolve_auto_theme(terminal_is_light);
    }

    /// Resolve the active [`OmsTheme`] purely in memory (custom JSON theme, in-memory auto
    /// built-in fallback, or explicit theme name) plus symbol preset override.
    ///
    /// Custom themes referenced by `auto_theme` are loaded once off the frame loop via
    /// [`Self::resolve_auto_theme`], [`Self::apply_auto_theme`], [`super::TuiAppState::with_chrome`],
    /// or [`crate::InteractiveTuiSession::new`].
    pub fn resolved_theme(&self) -> OmsTheme {
        let base = if let Some(custom) = &self.custom_theme {
            custom.clone()
        } else if let Some(auto) = &self.auto_theme {
            auto.resolve_builtin(crate::theme::terminal_is_light_from_env())
        } else {
            OmsTheme::by_name_or_dark(&self.theme_name)
        };
        if self.symbol_preset == SymbolPreset::Unicode && self.custom_theme.is_some() {
            base
        } else {
            base.with_symbol_preset(self.symbol_preset)
        }
    }
}
