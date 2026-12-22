//! Reactive TUI application state (`TuiAppState`) consuming `oms_contracts::EngineEvent`s
//! and rendering structured tool details without raw ANSI from tools (RFC-0001 §4.4 Slot 6).

use std::{
    collections::{BTreeMap, HashMap},
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use oms_contracts::{
    ApprovalRequest, BranchId, ContentBlock, EffectLifecycleState, EngineEvent, HostUiRequest,
    LeaseEpoch, LogicalCallId, ProviderFinishReason, RunId, SessionId, ToolOutcome, ToolOutput,
    TurnId,
};
use ratatui::text::Line;
use serde_json::{Value, json};

use crate::{
    composer::{BUILTIN_SLASH_COMMANDS, ComposerEditor, ComposerShapeId},
    theme::{OmsTheme, SymbolPreset, ThinkingEffort},
    tsp::{
        SurfaceRegion, TspFrame, TspVerb, sanitize_approval_text, sanitize_json_value,
        sanitize_terminal_text,
    },
};

/// Severity of an inline notice rendered in the transcript.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeLevel {
    Warning,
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
    pub symbol_preset: SymbolPreset,
    pub show_welcome: bool,
    pub expanded: bool,
    pub show_thinking: bool,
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
            symbol_preset: SymbolPreset::Unicode,
            show_welcome: true,
            expanded: false,
            show_thinking: false,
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
    /// Resolve the active [`OmsTheme`] including any custom JSON theme and symbol preset override.
    pub fn resolved_theme(&self) -> OmsTheme {
        if let Some(custom) = &self.custom_theme {
            if self.symbol_preset == SymbolPreset::Unicode {
                custom.clone()
            } else {
                custom.clone().with_symbol_preset(self.symbol_preset)
            }
        } else {
            OmsTheme::by_name_or_dark(&self.theme_name).with_symbol_preset(self.symbol_preset)
        }
    }
}

/// Effect produced when executing a built-in `/` slash command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlashCommandEffect {
    Handled,
    Quit,
    NotASlashCommand,
}

/// Interior-mutable record of the most recent transcript `max_scroll` computed by the renderer.
#[derive(Debug, Default)]
pub(crate) struct ScrollBounds {
    known: AtomicBool,
    max_scroll: AtomicUsize,
}

impl Clone for ScrollBounds {
    fn clone(&self) -> Self {
        Self {
            known: AtomicBool::new(self.known.load(Ordering::Relaxed)),
            max_scroll: AtomicUsize::new(self.max_scroll.load(Ordering::Relaxed)),
        }
    }
}

impl ScrollBounds {
    pub(crate) fn record(&self, max_scroll: usize) {
        self.max_scroll.store(max_scroll, Ordering::Relaxed);
        self.known.store(true, Ordering::Release);
    }

    pub(crate) fn get(&self) -> Option<usize> {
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

/// Lightweight per-entry render cache for completed [`TranscriptEntry`] items (`M5`).
#[derive(Debug, Default)]
pub(crate) struct TranscriptRenderCacheInner {
    pub width: usize,
    pub theme_fingerprint: u64,
    pub expanded: bool,
    pub show_thinking: bool,
    pub entries: HashMap<usize, (u64, Vec<Line<'static>>)>,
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
    pub thinking_traces: BTreeMap<TurnId, ThinkingTrace>,
    pub scroll_offset: usize,
    pub layout_mode: TuiLayoutMode,
    tool_index: BTreeMap<LogicalCallId, usize>,
    scroll_bounds: ScrollBounds,
    approval_viewport: ApprovalViewport,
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
    pub fn with_chrome(chrome: UiChromeConfig) -> Self {
        Self {
            chrome,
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
        self.clamp_scroll_to_last_layout();
    }

    /// Record the maximum scrollable line offset computed during the most recent frame layout.
    pub(crate) fn record_layout_max_scroll(&self, max_scroll: usize) {
        self.scroll_bounds.record(max_scroll);
    }

    /// Return the most recent layout `max_scroll`, if at least one frame has been rendered.
    pub fn last_max_scroll(&self) -> Option<usize> {
        self.scroll_bounds.get()
    }

    /// Explicitly clamp `scroll_offset` to `max_scroll` and remember `max_scroll` as the active bound.
    pub fn clamp_scroll_offset(&mut self, max_scroll: usize) {
        self.scroll_bounds.record(max_scroll);
        self.scroll_offset = self.scroll_offset.min(max_scroll);
    }

    /// Clamp `scroll_offset` against the last recorded layout `max_scroll`, if known.
    pub fn clamp_scroll_to_last_layout(&mut self) {
        if let Some(max_scroll) = self.scroll_bounds.get() {
            self.scroll_offset = self.scroll_offset.min(max_scroll);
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
        "Awaiting Trusted Approval".clone_into(&mut self.dock.status_label);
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

    /// Execute a built-in `/` slash command (`/theme`, `/shape`, `/clear`, `/expand`, `/model`, `/help`, `/quit`, etc.).
    pub fn execute_slash_command(&mut self, raw: &str) -> SlashCommandEffect {
        let trimmed = raw.trim();
        if !trimmed.starts_with('/') {
            return SlashCommandEffect::NotASlashCommand;
        }
        self.enable_oh_my_soup();

        let mut parts = trimmed.splitn(2, char::is_whitespace);
        let cmd = parts.next().unwrap_or("").to_ascii_lowercase();
        let arg = parts.next().map_or("", str::trim);

        match cmd.as_str() {
            "/quit" | "/exit" => SlashCommandEffect::Quit,
            "/clear" => {
                self.transcript.clear();
                self.thinking_traces.clear();
                self.tool_index.clear();
                self.scroll_offset = 0;
                self.scroll_bounds.record(0);
                if let Ok(mut cache) = self.render_cache.inner.lock() {
                    cache.entries.clear();
                }
                self.chrome.show_welcome = true;
                SlashCommandEffect::Handled
            }
            "/expand" => {
                self.toggle_expanded();
                SlashCommandEffect::Handled
            }
            "/theme" => {
                if arg.is_empty() {
                    let order = ["dark", "light", "alabaster", "amethyst"];
                    let cur = order
                        .iter()
                        .position(|name| name.eq_ignore_ascii_case(&self.chrome.theme_name))
                        .unwrap_or(0);
                    #[expect(
                        clippy::indexing_slicing,
                        reason = "the index is reduced modulo the non-empty array length"
                    )]
                    let next_theme = order[(cur + 1) % order.len()];
                    next_theme.clone_into(&mut self.chrome.theme_name);
                    self.chrome.custom_theme = None;
                } else if let Some(theme) = OmsTheme::builtin(arg) {
                    self.chrome.theme_name = theme.name;
                    self.chrome.custom_theme = None;
                } else {
                    self.transcript.push(TranscriptEntry::Notice {
                        level: NoticeLevel::Warning,
                        code: "THEME".to_owned(),
                        message: format!(
                            "Unknown theme `{}`. Built-ins: dark, light, alabaster, amethyst",
                            sanitize_terminal_text(arg)
                        ),
                    });
                }
                SlashCommandEffect::Handled
            }
            "/shape" => {
                if arg.is_empty() {
                    let idx = ComposerShapeId::ALL
                        .iter()
                        .position(|&shape| shape == self.chrome.composer_shape)
                        .unwrap_or(0);
                    #[expect(
                        clippy::indexing_slicing,
                        reason = "the index is reduced modulo the non-empty array length"
                    )]
                    let next_shape = ComposerShapeId::ALL[(idx + 1) % ComposerShapeId::ALL.len()];
                    self.chrome.composer_shape = next_shape;
                } else if let Some(shape) = ComposerShapeId::parse(arg) {
                    self.chrome.composer_shape = shape;
                } else {
                    self.transcript.push(TranscriptEntry::Notice {
                        level: NoticeLevel::Warning,
                        code: "SHAPE".to_owned(),
                        message: format!(
                            "Unknown composer shape `{}`. Built-ins: box, band, claude, pi, borderless, rule, field, rail",
                            sanitize_terminal_text(arg)
                        ),
                    });
                }
                SlashCommandEffect::Handled
            }
            "/model" => {
                if arg.is_empty() {
                    self.chrome.thinking_effort = self.chrome.thinking_effort.cycle_next();
                } else if let Some(effort) = ThinkingEffort::parse(arg) {
                    self.chrome.thinking_effort = effort;
                } else {
                    self.chrome.model_label = sanitize_terminal_text(arg);
                }
                SlashCommandEffect::Handled
            }
            "/help" => {
                let cmds: Vec<&str> = BUILTIN_SLASH_COMMANDS
                    .iter()
                    .map(|builtin| builtin.command)
                    .collect();
                self.transcript.push(TranscriptEntry::Notice {
                    level: NoticeLevel::Warning,
                    code: "HELP".to_owned(),
                    message: format!(
                        "Commands: {} | Keys: Ctrl+O expand · Shift+Tab effort · Ctrl+C quit",
                        cmds.join(", ")
                    ),
                });
                SlashCommandEffect::Handled
            }
            "/status" | "/session" | "/tools" | "/plan" | "/goal" | "/compact" | "/provider"
            | "/providers" | "/memory" | "/beads" | "/board" | "/mode" | "/doctor" => {
                let info = format!(
                    "{cmd} · session={:?} · branch={:?} · lease={:?} · status={}",
                    self.dock.session_id,
                    self.dock.branch_id,
                    self.dock.lease_epoch,
                    self.dock.status_label
                );
                self.transcript.push(TranscriptEntry::Notice {
                    level: NoticeLevel::Warning,
                    code: cmd.trim_start_matches('/').to_ascii_uppercase(),
                    message: info,
                });
                SlashCommandEffect::Handled
            }
            // Reached only without a live runtime worker, which handles `/btw` itself.
            "/btw" => {
                self.push_notice(
                    NoticeLevel::Warning,
                    "BTW",
                    "Side questions need a connected runtime. The question was not sent.",
                );
                SlashCommandEffect::Handled
            }
            _ => SlashCommandEffect::NotASlashCommand,
        }
    }

    /// Returns `true` when `raw` is a slash command that a live runtime worker can
    /// handle (such as `/model`, `/provider`, `/tools`, `/memory`, `/beads`, `/doctor`).
    pub fn is_runtime_handled_slash_command(raw: &str) -> bool {
        let trimmed = raw.trim();
        let Some(cmd) = trimmed.split_whitespace().next() else {
            return false;
        };
        matches!(
            cmd.to_ascii_lowercase().as_str(),
            "/model"
                | "/provider"
                | "/providers"
                | "/tools"
                | "/memory"
                | "/beads"
                | "/board"
                | "/mode"
                | "/plan"
                | "/goal"
                | "/compact"
                | "/btw"
                | "/doctor"
                | "/status"
                | "/session"
        )
    }

    /// Apply a single [`EngineEvent`] from the OMS runtime to the reactive TUI state.
    pub fn apply_event(&mut self, event: &EngineEvent) {
        match event {
            EngineEvent::SessionReady {
                session_id,
                branch_id,
                lease_epoch,
            } => {
                self.dock.session_id = Some(*session_id);
                self.dock.branch_id = Some(*branch_id);
                self.dock.lease_epoch = Some(*lease_epoch);
                "Ready".clone_into(&mut self.dock.status_label);
            }
            EngineEvent::TurnStarted {
                session_id,
                run_id,
                turn_id,
            } => {
                self.dock.session_id = Some(*session_id);
                self.dock.active_run_id = Some(*run_id);
                self.dock.active_turn_id = Some(*turn_id);
                self.dock.status_label = format!("Streaming ({turn_id})");
                if self.is_oh_my_soup_mode() && self.chrome.turn_started_at_ms.is_none() {
                    self.chrome.turn_started_at_ms = Some(self.chrome.now_ms);
                }
            }
            EngineEvent::AssistantTextDelta {
                session_id,
                turn_id,
                delta,
            } => {
                self.dock.session_id = Some(*session_id);
                self.dock.active_turn_id = Some(*turn_id);
                let clean = sanitize_terminal_text(delta);
                if let Some(TranscriptEntry::Assistant {
                    turn_id: existing_turn,
                    text,
                    completed,
                    ..
                }) = self.transcript.last_mut()
                {
                    if *existing_turn == *turn_id && !*completed {
                        text.push_str(&clean);
                        return;
                    }
                }
                self.transcript.push(TranscriptEntry::Assistant {
                    turn_id: *turn_id,
                    text: clean,
                    completed: false,
                    finish_reason: None,
                });
            }
            EngineEvent::AssistantReasoningDelta {
                session_id,
                run_id,
                turn_id,
                delta,
            } => {
                self.dock.session_id = Some(*session_id);
                self.dock.active_run_id = Some(*run_id);
                self.dock.active_turn_id = Some(*turn_id);
                let est_tokens = ((delta.chars().count() as u64).saturating_add(3) / 4)
                    .max(u64::from(!delta.is_empty()));
                self.push_assistant_thinking(*turn_id, delta, est_tokens);
            }
            EngineEvent::ToolCallStatus {
                session_id,
                turn_id,
                logical_call_id,
                tool_name,
                state,
            } => {
                self.dock.session_id = Some(*session_id);
                self.dock.active_turn_id = Some(*turn_id);
                let clean_name = sanitize_terminal_text(tool_name);
                self.dock.status_label = format!("Tool {clean_name}: {state:?}");
                if let Some(&idx) = self.tool_index.get(logical_call_id) {
                    if let Some(TranscriptEntry::Tool(view)) = self.transcript.get_mut(idx) {
                        view.tool_name = clean_name;
                        view.state = *state;
                        return;
                    }
                }
                let idx = self.transcript.len();
                self.transcript
                    .push(TranscriptEntry::Tool(ToolExecutionView {
                        logical_call_id: *logical_call_id,
                        tool_name: clean_name,
                        state: *state,
                        progress_messages: Vec::new(),
                        bytes_processed: None,
                        total_bytes: None,
                        output_text: Vec::new(),
                        details_lines: Vec::new(),
                        artifacts: Vec::new(),
                        is_error: false,
                        terminal_summary: None,
                    }));
                self.tool_index.insert(*logical_call_id, idx);
            }
            EngineEvent::ToolProgress(update) => {
                let clean_msg = sanitize_terminal_text(&update.message);
                if let Some(&idx) = self.tool_index.get(&update.logical_call_id) {
                    if let Some(TranscriptEntry::Tool(view)) = self.transcript.get_mut(idx) {
                        view.progress_messages.push(clean_msg);
                        view.bytes_processed = update.bytes_processed;
                        view.total_bytes = update.total_bytes;
                        return;
                    }
                }
                let idx = self.transcript.len();
                self.transcript
                    .push(TranscriptEntry::Tool(ToolExecutionView {
                        logical_call_id: update.logical_call_id,
                        tool_name: "tool".to_owned(),
                        state: EffectLifecycleState::Dispatched,
                        progress_messages: vec![clean_msg],
                        bytes_processed: update.bytes_processed,
                        total_bytes: update.total_bytes,
                        output_text: Vec::new(),
                        details_lines: Vec::new(),
                        artifacts: Vec::new(),
                        is_error: false,
                        terminal_summary: None,
                    }));
                self.tool_index.insert(update.logical_call_id, idx);
            }
            EngineEvent::ToolCallFinished {
                session_id,
                turn_id,
                result,
            } => {
                self.dock.session_id = Some(*session_id);
                self.dock.active_turn_id = Some(*turn_id);
                let clean_name = sanitize_terminal_text(&result.tool_name);
                let idx = if let Some(i) = self.tool_index.get(&result.logical_call_id).copied() {
                    i
                } else {
                    let i = self.transcript.len();
                    self.transcript
                        .push(TranscriptEntry::Tool(ToolExecutionView {
                            logical_call_id: result.logical_call_id,
                            tool_name: clean_name.clone(),
                            state: EffectLifecycleState::Completed,
                            progress_messages: Vec::new(),
                            bytes_processed: None,
                            total_bytes: None,
                            output_text: Vec::new(),
                            details_lines: Vec::new(),
                            artifacts: Vec::new(),
                            is_error: false,
                            terminal_summary: None,
                        }));
                    self.tool_index.insert(result.logical_call_id, i);
                    i
                };
                if let Some(TranscriptEntry::Tool(view)) = self.transcript.get_mut(idx) {
                    view.tool_name = clean_name;
                    apply_tool_outcome(view, &result.outcome);
                }
            }
            EngineEvent::TurnCompleted {
                session_id,
                run_id,
                turn_id,
                finish_reason,
            } => {
                self.dock.session_id = Some(*session_id);
                self.dock.active_run_id = Some(*run_id);
                self.dock.active_turn_id = None;
                self.chrome.turn_started_at_ms = None;
                self.dock.status_label = format!("Completed ({finish_reason:?})");
                for entry in self.transcript.iter_mut().rev() {
                    if let TranscriptEntry::Assistant {
                        turn_id: entry_turn,
                        completed,
                        finish_reason: fr,
                        ..
                    } = entry
                    {
                        if *entry_turn == *turn_id {
                            *completed = true;
                            *fr = Some(*finish_reason);
                            break;
                        }
                    }
                }
            }
            EngineEvent::TurnFailed {
                session_id,
                run_id: _,
                turn_id,
                code,
                message,
            } => {
                self.dock.session_id = Some(*session_id);
                self.dock.active_run_id = None;
                self.dock.active_turn_id = None;
                self.chrome.turn_started_at_ms = None;
                let clean_code = sanitize_terminal_text(code);
                let clean_msg = sanitize_terminal_text(message);
                self.dock.status_label = format!("Failed: {clean_code}");
                for entry in self.transcript.iter_mut().rev() {
                    if let TranscriptEntry::Assistant {
                        turn_id: entry_turn,
                        completed,
                        ..
                    } = entry
                    {
                        if *entry_turn == *turn_id {
                            *completed = true;
                            break;
                        }
                    }
                }
                self.transcript.push(TranscriptEntry::Notice {
                    level: NoticeLevel::Error,
                    code: clean_code,
                    message: clean_msg,
                });
            }
            EngineEvent::HostUiRequested(req) => {
                self.dock.pending_host_ui = Some(req.clone());
                "Host UI Request".clone_into(&mut self.dock.status_label);
            }
            EngineEvent::Warning { code, message } => {
                self.transcript.push(TranscriptEntry::Notice {
                    level: NoticeLevel::Warning,
                    code: sanitize_terminal_text(code),
                    message: sanitize_terminal_text(message),
                });
            }
            EngineEvent::Error { code, message } => {
                let clean_code = sanitize_terminal_text(code);
                let clean_msg = sanitize_terminal_text(message);
                self.dock.status_label = format!("Error: {clean_code}");
                self.transcript.push(TranscriptEntry::Notice {
                    level: NoticeLevel::Error,
                    code: clean_code,
                    message: clean_msg,
                });
            }
        }
    }

    /// Project the current TUI state into Tern Surface Protocol frames covering all
    /// 3 semantic regions (`Main`, `Dock`, and optional `Layer`).
    pub fn project_tsp_frames(&self, surface_id: &str) -> Vec<TspFrame> {
        let mut frames = Vec::with_capacity(3);

        let main_items: Vec<Value> = self
            .transcript
            .iter()
            .map(|entry| match entry {
                TranscriptEntry::User { text } => json!({ "kind": "user", "text": text }),
                TranscriptEntry::Assistant {
                    turn_id,
                    text,
                    completed,
                    finish_reason,
                } => json!({
                    "kind": "assistant",
                    "turn_id": turn_id.as_u64(),
                    "text": text,
                    "completed": completed,
                    "finish_reason": finish_reason,
                }),
                TranscriptEntry::Tool(tool) => json!({
                    "kind": "tool",
                    "logical_call_id": tool.logical_call_id.as_u64(),
                    "tool_name": tool.tool_name,
                    "state": format!("{:?}", tool.state),
                    "progress": tool.progress_messages,
                    "output": tool.output_text,
                    "details": tool.details_lines,
                    "is_error": tool.is_error,
                    "summary": tool.terminal_summary,
                }),
                TranscriptEntry::Notice {
                    level,
                    code,
                    message,
                } => json!({
                    "kind": "notice",
                    "level": format!("{level:?}"),
                    "code": code,
                    "message": message,
                }),
            })
            .collect();

        frames.push(TspFrame::for_region(
            TspVerb::Frame,
            SurfaceRegion::Main,
            json!({
                "surface_id": surface_id,
                "entries": main_items,
            }),
        ));

        frames.push(TspFrame::for_region(
            TspVerb::Frame,
            SurfaceRegion::Dock,
            json!({
                "surface_id": surface_id,
                "session_id": self.dock.session_id.map(SessionId::as_u64),
                "branch_id": self.dock.branch_id.map(BranchId::as_u64),
                "lease_epoch": self.dock.lease_epoch.map(LeaseEpoch::as_u64),
                "status": self.dock.status_label,
                "credits": self.dock.tsp_credits_available,
            }),
        ));

        if let Some(modal) = &self.approval_modal {
            frames.push(TspFrame::for_region(
                TspVerb::Frame,
                SurfaceRegion::Layer,
                json!({
                    "surface_id": surface_id,
                    "modal": "trusted_approval",
                    "approval_id": modal.request.approval_id,
                    "severity": modal.request.severity,
                    "summary": sanitize_approval_text(&modal.request.summary),
                    "tool_id": modal.request.binding.tool_id,
                    "lease_epoch": modal.request.binding.lease_epoch.as_u64(),
                }),
            ));
        }

        frames
    }
}

fn apply_tool_outcome(view: &mut ToolExecutionView, outcome: &ToolOutcome) {
    match outcome {
        ToolOutcome::Completed { output } => {
            view.state = EffectLifecycleState::Completed;
            view.is_error = output.is_error;
            view.output_text = extract_sanitized_content_blocks(output);
            view.details_lines = format_structured_details(&output.details_json);
            view.artifacts = output
                .artifacts
                .iter()
                .map(|artifact| {
                    format!(
                        "{} ({}, {} bytes)",
                        sanitize_terminal_text(&artifact.name),
                        sanitize_terminal_text(&artifact.media_type),
                        artifact.byte_size
                    )
                })
                .collect();
            view.terminal_summary = Some(if output.is_error {
                "completed (error)".to_owned()
            } else {
                "completed".to_owned()
            });
        }
        ToolOutcome::Failed {
            error_code,
            message,
            retryable,
        } => {
            view.state = EffectLifecycleState::Failed;
            view.is_error = true;
            view.terminal_summary = Some(format!(
                "failed [{}] (retryable={}): {}",
                sanitize_terminal_text(error_code),
                retryable,
                sanitize_terminal_text(message)
            ));
        }
        ToolOutcome::Denied {
            reason,
            hard_denial,
        } => {
            view.state = EffectLifecycleState::Denied;
            view.is_error = true;
            view.terminal_summary = Some(format!(
                "denied (hard={}): {}",
                hard_denial,
                sanitize_terminal_text(reason)
            ));
        }
        ToolOutcome::Cancelled {
            reason,
            non_execution_proven,
        } => {
            view.state = EffectLifecycleState::Cancelled;
            view.is_error = false;
            view.terminal_summary = Some(format!(
                "cancelled (non_execution_proven={}): {}",
                non_execution_proven,
                sanitize_terminal_text(reason)
            ));
        }
        ToolOutcome::OutcomeUnknown {
            reason,
            last_observed_state,
        } => {
            view.state = EffectLifecycleState::OutcomeUnknown;
            view.is_error = true;
            view.terminal_summary = Some(format!(
                "outcome_unknown (last={:?}): {}",
                last_observed_state,
                sanitize_terminal_text(reason)
            ));
        }
    }
}

fn extract_sanitized_content_blocks(output: &ToolOutput) -> Vec<String> {
    let mut lines = Vec::new();
    for block in &output.content_blocks {
        match block {
            ContentBlock::Text { text } => {
                lines.push(sanitize_terminal_text(text));
            }
            ContentBlock::Reasoning { text, .. } => {
                lines.push(format!("[reasoning] {}", sanitize_terminal_text(text)));
            }
            ContentBlock::ArtifactRef {
                blob_ref,
                media_type,
                label,
            } => {
                let lbl = label.as_deref().map_or_else(
                    || sanitize_terminal_text(blob_ref.as_str()),
                    sanitize_terminal_text,
                );
                lines.push(format!(
                    "[artifact: {} ({})]",
                    lbl,
                    sanitize_terminal_text(media_type)
                ));
            }
            ContentBlock::Redacted { reason, .. } => {
                lines.push(format!("[redacted: {}]", sanitize_terminal_text(reason)));
            }
            ContentBlock::ImageRef {
                blob_ref,
                media_type,
            } => {
                lines.push(format!(
                    "[image: {} ({})]",
                    sanitize_terminal_text(blob_ref.as_str()),
                    sanitize_terminal_text(media_type)
                ));
            }
            ContentBlock::ToolCall(spec) => {
                lines.push(format!(
                    "[tool_call: {}]",
                    sanitize_terminal_text(&spec.tool_name)
                ));
            }
            ContentBlock::ToolResult(res) => {
                lines.push(format!(
                    "[tool_result: {}]",
                    sanitize_terminal_text(&res.tool_name)
                ));
            }
        }
    }
    lines
}

/// Deterministically format structured `details_json` into clean, sanitized display lines.
///
/// Guarantees tools can never smuggle ANSI escape sequences through `details_json`.
pub fn format_structured_details(details: &Value) -> Vec<String> {
    let clean = sanitize_json_value(details);
    let mut lines = Vec::new();
    format_value_lines(&clean, "", &mut lines);
    lines
}

fn format_value_lines(value: &Value, prefix: &str, out: &mut Vec<String>) {
    match value {
        Value::Null => {}
        Value::Bool(flag) => out.push(format!("{prefix}{flag}")),
        Value::Number(number) => out.push(format!("{prefix}{number}")),
        Value::String(text) => out.push(format!("{prefix}{text}")),
        Value::Array(items) => {
            for (idx, item) in items.iter().enumerate() {
                match item {
                    Value::Object(_) | Value::Array(_) => {
                        out.push(format!("{prefix}[{idx}]:"));
                        format_value_lines(item, &format!("{prefix}  "), out);
                    }
                    _ => out.push(format!("{prefix}- {}", scalar_display(item))),
                }
            }
        }
        Value::Object(map) => {
            // Collect into BTreeMap for deterministic key ordering in snapshots.
            let ordered: BTreeMap<&String, &Value> = map.iter().collect();
            for (key, child) in ordered {
                match child {
                    Value::Object(_) | Value::Array(_) => {
                        out.push(format!("{prefix}{key}:"));
                        format_value_lines(child, &format!("{prefix}  "), out);
                    }
                    _ => out.push(format!("{prefix}{key}: {}", scalar_display(child))),
                }
            }
        }
    }
}

fn scalar_display(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}
