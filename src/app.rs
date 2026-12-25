//! Reactive TUI application state (`TuiAppState`) consuming `oms_contracts::EngineEvent`s
//! and rendering structured tool details without raw ANSI from tools (RFC-0001 §4.4 Slot 6).

mod events;
mod hydration;
mod overlays;
mod settings_command;
mod slash_execution;
mod tool_output;
mod tsp_projection;
mod workbench;

use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering},
    },
};

use oms_contracts::{
    ApprovalRequest, BranchId, EffectLifecycleState, HostUiRequest, LeaseEpoch, LogicalCallId,
    ProviderFinishReason, RunId, SessionId, TurnId,
};
use ratatui::text::Line;

pub use self::{
    hydration::history_tail, slash_execution::SlashCommandEffect,
    tool_output::format_structured_details,
};
use crate::{
    actions::ToolOutputVisibility,
    autocomplete::{
        ActiveCompletionPopup, AutocompleteCatalog, MentionScopeId, resolve_completion_popup,
    },
    composer::{ComposerEditor, ComposerShapeId, VimComposerState},
    dock_hud::DockHud,
    keybindings::KeybindingMap,
    overlay::{
        BranchGraphNode, ContextBreakdownCategory, HostUiDialogState, ModelPickerEntry, Overlay,
        PendingChanges, PtyConsoleOverlay, RewindEntry, SubagentTreeNode, TreeNodeEntry,
    },
    settings::{ApprovalIndicator, SettingsSnapshot},
    slash::{FrecencyTracker, SkillCompletionEntry, SlashBadgeContext},
    status_presets::{StatusBarPreset, StatusSegmentMetadata, StatusSegmentRegistry},
    steering::SteeringQueue,
    terminal_caps::{TerminalCapabilities, ViewportMode},
    theme::{AutoThemeSelector, OmsTheme, SymbolPreset, ThinkingEffort},
    tool_presenters::ToolPresenterRegistry,
    tsp::{sanitize_single_line, sanitize_terminal_text},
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
    /// Enable terminal mouse capture in [`crate::TerminalGuard`] (wheel, selection, scrollbar).
    pub mouse_capture: bool,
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
            mouse_capture: false,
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
    /// [`Self::resolve_auto_theme`], [`Self::apply_auto_theme`], [`TuiAppState::with_chrome`], or
    /// [`crate::InteractiveTuiSession::new`].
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

/// Interior-mutable record of the most recent transcript layout computed by the renderer.
#[derive(Debug, Default)]
struct ScrollBounds {
    known: AtomicBool,
    max_scroll: AtomicUsize,
    /// How much `max_scroll` has changed since `scroll_offset` was set. The offset counts from the
    /// end, so without this new text would move away what somebody is reading.
    growth: AtomicIsize,
}

impl Clone for ScrollBounds {
    fn clone(&self) -> Self {
        Self {
            known: AtomicBool::new(self.known.load(Ordering::Relaxed)),
            max_scroll: AtomicUsize::new(self.max_scroll.load(Ordering::Relaxed)),
            growth: AtomicIsize::new(self.growth.load(Ordering::Relaxed)),
        }
    }
}

impl ScrollBounds {
    fn record(&self, max_scroll: usize) {
        self.max_scroll.store(max_scroll, Ordering::Relaxed);
        self.known.store(true, Ordering::Release);
    }

    fn get(&self) -> Option<usize> {
        if self.known.load(Ordering::Acquire) {
            Some(self.max_scroll.load(Ordering::Relaxed))
        } else {
            None
        }
    }
}

/// Interior-mutable record of how the renderer last laid out the approval request text.
///
/// Both values are zero until a prompt has been drawn, so it cannot scroll before then.
#[derive(Debug, Default)]
struct ApprovalViewport {
    max_scroll: AtomicUsize,
    page_rows: AtomicUsize,
}

impl Clone for ApprovalViewport {
    fn clone(&self) -> Self {
        Self {
            max_scroll: AtomicUsize::new(self.max_scroll.load(Ordering::Relaxed)),
            page_rows: AtomicUsize::new(self.page_rows.load(Ordering::Relaxed)),
        }
    }
}

/// One cached transcript entry's rendered lines and line-relative OSC 8 hyperlinks.
#[derive(Debug, Clone)]
pub(crate) struct CachedTranscriptEntry {
    pub fingerprint: u64,
    pub lines: Vec<Line<'static>>,
    pub hyperlinks: Vec<crate::render::EntryHyperlink>,
}

/// The rendered rows of every [`TranscriptEntry`] that does not change with the time.
#[derive(Debug, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors independent boolean render toggle flags for cache invalidation"
)]
pub(crate) struct TranscriptRenderCacheInner {
    pub width: usize,
    pub theme_fingerprint: u64,
    pub expanded: bool,
    pub show_thinking: bool,
    pub tool_visibility: ToolOutputVisibility,
    pub show_link_hints: bool,
    pub collapse_read_groups: bool,
    pub entries: HashMap<usize, CachedTranscriptEntry>,
    pub hits: u64,
    pub misses: u64,
}

#[derive(Debug, Default)]
pub(crate) struct TranscriptRenderCache {
    pub(crate) inner: Mutex<TranscriptRenderCacheInner>,
}

impl Clone for TranscriptRenderCache {
    fn clone(&self) -> Self {
        Self::default()
    }
}

/// Reactive TUI state updated deterministically from `oms_contracts::EngineEvent`s.
#[derive(Debug, Clone, Default)]
pub struct TuiAppState {
    pub transcript: Vec<TranscriptEntry>,
    pub dock: DockStatus,
    pub approval_modal: Option<ApprovalModalState>,
    pub chrome: UiChromeConfig,
    pub composer: ComposerEditor,
    /// Host-populated autocomplete catalog (`@` mentions, `/skill:`, `#<num>` refs).
    pub autocomplete: AutocompleteCatalog,
    /// Frecency tracker boosting frequently/recently used slash commands.
    pub slash_frecency: FrecencyTracker,
    /// Dynamic model names available for `/model <query>` completions.
    pub available_model_names: Vec<String>,
    /// Full model catalog entries backing the interactive Model Picker/Hub (`Alt+P`/`Alt+M`).
    pub available_models: Vec<ModelPickerEntry>,
    /// Host-provided prompt history entries backing `Ctrl+R` fuzzy history search.
    pub host_prompt_history: Vec<String>,
    /// Host-provided conversation tree nodes backing `/tree`.
    pub tree_nodes: Vec<TreeNodeEntry>,
    /// Host-provided rewind checkpoints backing `/rewind` and `Esc Esc`.
    pub rewind_points: Vec<RewindEntry>,
    /// User-editable `keybindings.yml` binding map with conflict detection.
    pub keybindings: KeybindingMap,
    /// Modal Vim composer state machine (`Normal`/`Insert`/`Visual`/`CommandLine`).
    pub vim: VimComposerState,
    /// Mid-turn immediate steering (`Ctrl+Enter`) & follow-up (`Ctrl+Q`) queue.
    pub steering_queue: SteeringQueue,
    /// Composable multi-slot Dock HUD (`TodoHud`, `SubagentHud`, `JobLines`, `TangentsHud`, custom).
    pub dock_hud: DockHud,
    /// Customizable status bar segment registry backing [`StatusBarPreset`].
    pub status_segments: StatusSegmentRegistry,
    /// Live telemetry metadata rendered by status bar segments (cost, tier, daemon/mesh, etc.).
    pub status_metadata: StatusSegmentMetadata,
    /// Per-tool transcript presenter registry (40 built-in presenters).
    pub tool_presenters: ToolPresenterRegistry,
    /// Detected terminal emulator capabilities (color depth, notify protocol, mux, etc.).
    pub terminal_caps: TerminalCapabilities,
    /// Host-provided session branches backing the visual branch graph picker (`Alt+B`).
    pub branch_graph_nodes: Vec<BranchGraphNode>,
    /// Host-provided subagent tree nodes backing `/context`.
    pub subagent_tree_nodes: Vec<SubagentTreeNode>,
    /// Host-provided token breakdown categories backing `/context`.
    pub context_categories: Vec<ContextBreakdownCategory>,
    /// R16-isolated interactive state for `dock.pending_host_ui`.
    pub host_ui_dialog: HostUiDialogState,
    /// Workspace file paths available for dynamic path completions (e.g. `/export <path>`).
    pub workspace_paths: Vec<String>,
    /// Active `@` mention scope lock toggled with `Tab`.
    pub(crate) mention_scope_lock: Option<MentionScopeId>,
    pub thinking_traces: BTreeMap<TurnId, ThinkingTrace>,
    pub scroll_offset: usize,
    pub layout_mode: TuiLayoutMode,
    /// Whether somebody listens for a request to cancel the running turn.
    pub(crate) turn_cancel_connected: bool,
    tool_index: BTreeMap<LogicalCallId, usize>,
    scroll_bounds: ScrollBounds,
    approval_viewport: ApprovalViewport,
    /// How many approval prompts were shown. Tells apart prompts with the same ID.
    approval_prompts: u64,
    /// The panel that a key has opened. While an approval prompt is open, it is hidden and gets no
    /// keys.
    overlay: Option<Overlay>,
    /// Detached / minimized PTY console parked in the dock. Runtime `PtyOpened` updates register
    /// here without ever opening an overlay or clobbering an active user panel (`R16`).
    background_pty: Option<PtyConsoleOverlay>,
    /// How many panels were opened.
    overlays_opened: u64,
    settings: SettingsSnapshot,
    /// How many setting changes were sent to the host.
    setting_changes: u64,
    pending_settings: PendingChanges,
    /// The last problem of the host that the user has seen, and the number of its change.
    seen_problem: Option<(u64, String)>,
    /// Logical timestamp (`chrome.now_ms`) of the last idle `Esc` press for `Esc Esc` rewind.
    pub(crate) last_idle_esc_ms: Option<u64>,
    /// Whether `Ctrl+C` already sent a turn cancellation so a second press exits immediately.
    pub(crate) ctrl_c_cancel_sent: bool,
    pub(crate) render_cache: TranscriptRenderCache,
}

impl TuiAppState {
    /// Construct a fresh idle TUI application state.
    pub fn new() -> Self {
        Self::default()
    }

    /// Construct a fresh TUI application state explicitly running the 1:1 `oh-my-soup` graphical `AppFrame`.
    pub fn oh_my_soup() -> Self {
        Self {
            layout_mode: TuiLayoutMode::OhMySoup,
            ..Self::default()
        }
    }

    /// Construct a TUI application state with custom `oh-my-soup` [`UiChromeConfig`].
    pub fn with_chrome(mut chrome: UiChromeConfig) -> Self {
        if chrome.auto_theme.is_some() && chrome.custom_theme.is_none() {
            chrome.resolve_auto_theme(crate::theme::terminal_is_light_from_env());
        }
        let mut vim = VimComposerState::new(false);
        if chrome.vim_mode {
            vim.set_enabled(true);
        }
        Self {
            chrome,
            vim,
            layout_mode: TuiLayoutMode::OhMySoup,
            ..Self::default()
        }
    }

    /// Explicitly switch this state to the 1:1 `oh-my-soup` graphical `AppFrame` layout.
    pub fn enable_oh_my_soup(&mut self) {
        self.layout_mode = TuiLayoutMode::OhMySoup;
    }

    /// Returns `true` when rendering should use the 1:1 `oh-my-soup` graphical `AppFrame`.
    pub fn is_oh_my_soup_mode(&self) -> bool {
        match self.layout_mode {
            TuiLayoutMode::OhMySoup => true,
            TuiLayoutMode::Phase2Contract => false,
            TuiLayoutMode::Auto => {
                self.chrome != UiChromeConfig::default()
                    || self.composer.has_activity()
                    || !self.thinking_traces.is_empty()
                    || self.scroll_offset > 0
            }
        }
    }

    /// The run that `Esc` cancels now, if any.
    ///
    /// An approval prompt, an open panel and the command list have their own use of `Esc`, and a
    /// draft in the composer protects the turn from an accidental key press.
    pub fn run_cancelled_by_esc(&self) -> Option<RunId> {
        let is_free = self.turn_cancel_connected
            && self.dock.active_turn_id.is_some()
            && self.approval_modal.is_none()
            && self.overlay.is_none()
            && self.composer.is_empty();
        self.dock.active_run_id.filter(|_| is_free)
    }

    pub(crate) fn truncate_transcript(&mut self, len: usize) {
        self.transcript.truncate(len);
        self.tool_index.retain(|_, index| *index < len);
    }

    /// Record a user message in the transcript (sanitized of raw control escapes).
    pub fn push_user_message(&mut self, text: impl AsRef<str>) {
        self.transcript.push(TranscriptEntry::User {
            text: sanitize_terminal_text(text.as_ref()),
        });
    }

    /// Record a sanitized inline notice in the transcript.
    pub fn push_notice(
        &mut self,
        level: NoticeLevel,
        code: impl AsRef<str>,
        message: impl AsRef<str>,
    ) {
        self.transcript.push(TranscriptEntry::Notice {
            level,
            code: sanitize_terminal_text(code.as_ref()),
            message: sanitize_terminal_text(message.as_ref()),
        });
    }

    /// Append or record a sanitized thinking delta for an assistant `turn_id`.
    pub fn push_assistant_thinking(
        &mut self,
        turn_id: TurnId,
        thinking_delta: impl AsRef<str>,
        tokens_delta: u64,
    ) {
        let clean = sanitize_terminal_text(thinking_delta.as_ref());
        let entry = self.thinking_traces.entry(turn_id).or_default();
        entry.thinking_text.push_str(&clean);
        entry.tokens = entry.tokens.saturating_add(tokens_delta);

        let has_turn = self.transcript.iter().any(
            |item| matches!(item, TranscriptEntry::Assistant { turn_id: item_turn, .. } if *item_turn == turn_id),
        );
        if !has_turn {
            self.transcript.push(TranscriptEntry::Assistant {
                turn_id,
                text: String::new(),
                completed: false,
                finish_reason: None,
            });
        }
    }

    /// Retrieve the accumulated sanitized `thinking_text` for `turn_id`, if any.
    pub fn assistant_thinking_text(&self, turn_id: TurnId) -> Option<&str> {
        self.thinking_traces
            .get(&turn_id)
            .map(|trace| trace.thinking_text.as_str())
    }

    /// Toggle expanded view (`Ctrl+O` / `/expand`) for thinking traces and collapsed tool outputs.
    pub fn toggle_expanded(&mut self) {
        self.enable_oh_my_soup();
        self.chrome.expanded = !self.chrome.expanded;
        self.chrome.show_thinking = self.chrome.expanded;
        self.chrome.tool_visibility = if self.chrome.expanded {
            ToolOutputVisibility::Expanded
        } else {
            ToolOutputVisibility::Collapsed
        };
        self.clamp_scroll_to_last_layout();
    }

    /// Independently toggle thinking trace visibility (`Ctrl+T`) without altering tool cards.
    pub fn toggle_thinking(&mut self) -> bool {
        self.enable_oh_my_soup();
        self.chrome.show_thinking = !self.chrome.show_thinking;
        self.clamp_scroll_to_last_layout();
        self.chrome.show_thinking
    }

    /// Cycle tool card visibility (`Collapsed -> Expanded -> Hidden -> Collapsed`, `Ctrl+Shift+O`).
    pub fn cycle_tool_visibility(&mut self) -> ToolOutputVisibility {
        self.enable_oh_my_soup();
        self.chrome.tool_visibility = self.chrome.tool_visibility.cycle_next();
        self.chrome.expanded = self.chrome.tool_visibility == ToolOutputVisibility::Expanded;
        self.clamp_scroll_to_last_layout();
        self.chrome.tool_visibility
    }

    /// Toggle inline numbered link hints (`Alt+O`).
    pub fn toggle_link_hints(&mut self) -> bool {
        self.enable_oh_my_soup();
        self.chrome.show_link_hints = !self.chrome.show_link_hints;
        self.chrome.show_link_hints
    }

    /// Build the dynamic [`SlashBadgeContext`] from current chrome and autocomplete metadata.
    pub fn slash_badge_context(&self) -> SlashBadgeContext {
        let context_percent =
            if self.chrome.context_window_tokens > 0 && self.chrome.context_used_tokens > 0 {
                let pct = self
                    .chrome
                    .context_used_tokens
                    .saturating_mul(100)
                    .checked_div(self.chrome.context_window_tokens)
                    .unwrap_or(0)
                    .min(100);
                u8::try_from(pct).ok()
            } else {
                None
            };
        SlashBadgeContext {
            context_percent,
            model_label: sanitize_single_line(&self.chrome.model_label),
            thinking_effort: self.chrome.thinking_effort,
            theme_name: sanitize_single_line(&self.chrome.theme_name),
            composer_shape: self.chrome.composer_shape,
            expanded: self.chrome.expanded,
            available_models: self.available_model_names.clone(),
            workspace_paths: self.workspace_paths.clone(),
            available_skills: self.autocomplete.skills.clone(),
        }
    }

    /// Resolve the live unified completion popup (`/`, `/skill:`, `@`, `#`, `:emoji:`), if open.
    ///
    /// Suppressed while Vim mode is active outside `VimMode::Insert` so modal navigation,
    /// edits (`x`, `dd`, `u`), and `:` command-line commands are never hijacked by completion.
    pub fn active_completion_popup(&self) -> Option<ActiveCompletionPopup> {
        if self.composer.is_popup_dismissed() {
            return None;
        }
        if self.vim.is_enabled() && self.vim.mode() != crate::composer::VimMode::Insert {
            return None;
        }
        let badge_ctx = self.slash_badge_context();
        resolve_completion_popup(
            self.composer.text(),
            self.composer.cursor_byte(),
            &self.autocomplete,
            &badge_ctx,
            &self.slash_frecency,
            self.mention_scope_lock,
        )
    }

    /// Populate dynamic skills available for mid-prompt `/skill:<name>` completion.
    pub fn set_available_skills(&mut self, skills: Vec<SkillCompletionEntry>) {
        self.autocomplete.skills = skills
            .into_iter()
            .map(|skill| SkillCompletionEntry {
                name: sanitize_single_line(&skill.name),
                description: sanitize_single_line(&skill.description),
            })
            .collect();
    }

    /// Populate dynamic workspace paths for `/export` and `@files` completions.
    pub fn set_workspace_paths(&mut self, paths: Vec<String>) {
        self.workspace_paths = paths
            .into_iter()
            .map(|path| sanitize_single_line(&path))
            .collect();
    }

    /// Populate dynamic model names for `/model <query>` completions.
    pub fn set_available_model_names(&mut self, models: Vec<String>) {
        self.available_model_names = models
            .into_iter()
            .map(|model| sanitize_single_line(&model))
            .collect();
    }

    /// Populate rich model catalog entries backing both `/model <query>` and the Model Hub.
    pub fn set_available_models(&mut self, entries: Vec<ModelPickerEntry>) {
        self.available_model_names = entries
            .iter()
            .map(|entry| sanitize_single_line(&entry.model_id))
            .collect();
        self.available_models.clone_from(&entries);
        if let Some(Overlay::ModelPicker(picker)) = &mut self.overlay {
            picker.set_entries(entries);
        }
    }

    /// Populate host-provided prompt history entries for `Ctrl+R` search and composer recall.
    pub fn set_prompt_history(&mut self, entries: Vec<String>) {
        self.host_prompt_history.clone_from(&entries);
        if self.composer.history().is_empty() {
            self.composer.seed_history(entries);
        }
    }

    /// Populate conversation tree nodes for `/tree`.
    pub fn set_tree_nodes(&mut self, nodes: Vec<TreeNodeEntry>) {
        self.tree_nodes.clone_from(&nodes);
        if let Some(Overlay::Tree(tree)) = &mut self.overlay {
            tree.set_nodes(nodes);
        }
    }

    /// Populate rewindable user checkpoints for `/rewind` and `Esc Esc`.
    pub fn set_rewind_points(&mut self, points: Vec<RewindEntry>) {
        self.rewind_points.clone_from(&points);
        if let Some(Overlay::Rewind(rewind)) = &mut self.overlay {
            rewind.set_entries(points);
        }
    }

    /// Clear `dock.pending_host_ui` and reset its R16-isolated dialog state.
    pub fn resolve_pending_host_ui(&mut self) {
        self.dock.pending_host_ui = None;
        self.host_ui_dialog.clear();
        if self.dock.active_turn_id.is_some() {
            "Running".clone_into(&mut self.dock.status_label);
        } else {
            "Ready".clone_into(&mut self.dock.status_label);
        }
    }

    /// Jump transcript scroll to the top-most row (`Ctrl+Home` when composer is empty).
    pub fn scroll_to_top(&mut self) {
        if let Some(max_scroll) = self.scroll_bounds.get() {
            self.scroll_offset = max_scroll;
        }
    }

    /// Jump transcript scroll to the latest bottom row (`Ctrl+End` when composer is empty).
    pub fn scroll_to_bottom(&mut self) {
        self.scroll_offset = 0;
    }

    /// Record that no part of the transcript is visible.
    pub(crate) fn record_hidden_transcript(&self) {
        self.scroll_bounds.record(0);
    }

    /// Record a layout that can scroll by `max_scroll` rows. Returns the scroll offset for it. If only
    /// rows were added or the height has changed, the first visible row stays the same.
    pub(crate) fn record_transcript_layout(&self, max_scroll: usize, has_same_rows: bool) -> usize {
        let growth = match self.scroll_bounds.get() {
            // With 0 the end was visible, and it stays visible.
            Some(previous @ 1..) if has_same_rows && self.scroll_offset > 0 => {
                let earlier = self.scroll_bounds.growth.load(Ordering::Relaxed);
                let added = max_scroll.checked_signed_diff(previous).unwrap_or(0);
                earlier.saturating_add(added)
            }
            _ => 0,
        };
        self.scroll_bounds.record(max_scroll);
        self.scroll_bounds.growth.store(growth, Ordering::Relaxed);
        self.scroll_offset
            .saturating_add_signed(growth)
            .min(max_scroll)
    }

    /// Return the most recent layout `max_scroll`, if at least one frame has been rendered.
    pub fn last_max_scroll(&self) -> Option<usize> {
        self.scroll_bounds.get()
    }

    /// Move `scroll_offset` to what the last layout has shown, if known.
    pub fn clamp_scroll_to_last_layout(&mut self) {
        let growth = std::mem::take(self.scroll_bounds.growth.get_mut());
        if self.scroll_offset > 0 {
            self.scroll_offset = self.scroll_offset.saturating_add_signed(growth);
        }
        if let Some(max_scroll) = self.scroll_bounds.get() {
            self.scroll_offset = self.scroll_offset.min(max_scroll);
        }
    }

    /// Clear the transcript render cache so the next frame repaints from scratch (`Alt+L`).
    pub fn invalidate_render_cache(&self) {
        if let Ok(mut guard) = self.render_cache.inner.lock() {
            guard.entries.clear();
        }
    }

    /// Return `(hits, misses)` counters for the completed-entry transcript render cache.
    pub fn render_cache_stats(&self) -> (u64, u64) {
        match self.render_cache.inner.lock() {
            Ok(guard) => (guard.hits, guard.misses),
            Err(_) => (0, 0),
        }
    }

    /// Scroll backward (upward) in the transcript by `rows`, clamped to the last known `max_scroll`.
    pub fn scroll_up(&mut self, rows: usize) {
        self.clamp_scroll_to_last_layout();
        self.scroll_offset = self.scroll_offset.saturating_add(rows);
        self.clamp_scroll_to_last_layout();
    }

    /// Scroll forward (downward toward latest bottom rows) in the transcript by `rows`.
    pub fn scroll_down(&mut self, rows: usize) {
        self.clamp_scroll_to_last_layout();
        self.scroll_offset = self.scroll_offset.saturating_sub(rows);
    }

    /// Display a pending approval modal in the `Layer` / `Dock` overlay (display-only; `R16`).
    pub fn show_approval_modal(&mut self, request: ApprovalRequest) {
        let default_sel = if self.is_oh_my_soup_mode() {
            ApprovalModalSelection::ApproveOnce
        } else {
            ApprovalModalSelection::Deny
        };
        self.approval_modal = Some(ApprovalModalState {
            request,
            selected: default_sel,
            scroll: 0,
        });
        self.approval_viewport = ApprovalViewport::default();
        self.approval_prompts = self.approval_prompts.saturating_add(1);
        "Awaiting Trusted Approval".clone_into(&mut self.dock.status_label);
    }

    /// The number of the approval prompt that is open now.
    pub(crate) fn open_approval_prompt(&self) -> Option<u64> {
        self.approval_modal
            .is_some()
            .then_some(self.approval_prompts)
    }

    /// Move the cursor up in the displayed approval dialog (display-only; `R16`).
    pub fn approval_select_prev(&mut self) {
        if let Some(modal) = &mut self.approval_modal {
            modal.selected = modal.selected.prev();
        }
    }

    /// Move the cursor down in the displayed approval dialog (display-only; `R16`).
    pub fn approval_select_next(&mut self) {
        if let Some(modal) = &mut self.approval_modal {
            modal.selected = modal.selected.next();
        }
    }

    /// Record how far the approval request text can scroll and how many of its rows are visible.
    pub(crate) fn record_approval_layout(&self, max_scroll: usize, page_rows: usize) {
        self.approval_viewport
            .max_scroll
            .store(max_scroll, Ordering::Relaxed);
        self.approval_viewport
            .page_rows
            .store(page_rows, Ordering::Relaxed);
    }

    /// Scroll the approval request text up by one page (display-only; `R16`).
    pub fn approval_page_up(&mut self) {
        let max_scroll = self.approval_viewport.max_scroll.load(Ordering::Relaxed);
        let page_rows = self.approval_viewport.page_rows.load(Ordering::Relaxed);
        if let Some(modal) = &mut self.approval_modal {
            modal.scroll = modal.scroll.min(max_scroll).saturating_sub(page_rows);
        }
    }

    /// Scroll the approval request text down by one page (display-only; `R16`).
    pub fn approval_page_down(&mut self) {
        let max_scroll = self.approval_viewport.max_scroll.load(Ordering::Relaxed);
        let page_rows = self.approval_viewport.page_rows.load(Ordering::Relaxed);
        if let Some(modal) = &mut self.approval_modal {
            modal.scroll = modal.scroll.saturating_add(page_rows).min(max_scroll);
        }
    }

    /// Dismiss the displayed approval modal after a decision is recorded by the trusted channel.
    pub fn clear_approval_modal(&mut self) {
        self.approval_modal = None;
        if self.dock.active_turn_id.is_some() {
            "Running".clone_into(&mut self.dock.status_label);
        } else {
            "Ready".clone_into(&mut self.dock.status_label);
        }
    }

    /// Dismiss the displayed approval modal ONLY if its `approval_id` matches `approval_id`.
    ///
    /// Returns `true` if a matching active approval modal was cleared.
    pub fn dismiss_approval_modal(&mut self, approval_id: &str) -> bool {
        let matches = self
            .approval_modal
            .as_ref()
            .is_some_and(|modal| modal.request.approval_id == approval_id);
        if matches {
            self.clear_approval_modal();
            true
        } else {
            false
        }
    }
}
