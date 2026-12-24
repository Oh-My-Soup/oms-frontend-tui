//! Reactive TUI application state (`TuiAppState`) consuming `oms_contracts::EngineEvent`s
//! and rendering structured tool details without raw ANSI from tools (RFC-0001 §4.4 Slot 6).

mod hydration;
mod overlays;
mod settings_command;
mod slash_execution;
mod tool_output;
mod tsp_projection;

use std::{
    collections::{BTreeMap, HashMap},
    num::NonZeroU64,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering},
    },
};

use oms_contracts::{
    ApprovalRequest, BranchId, EffectLifecycleState, EngineEvent, HostUiRequest, LeaseEpoch,
    LogicalCallId, ProviderFinishReason, RunId, SessionId, TurnId,
};
use ratatui::text::Line;

use self::tool_output::{
    MAX_TOOL_NAME_BYTES, OutcomeLimits, apply_tool_outcome, push_tool_progress, shown_text,
};
pub use self::{
    hydration::history_tail, slash_execution::SlashCommandEffect,
    tool_output::format_structured_details,
};
use crate::{
    composer::{ComposerEditor, ComposerShapeId},
    overlay::{Overlay, PendingChanges},
    settings::{ApprovalIndicator, SettingsSnapshot},
    theme::{OmsTheme, SymbolPreset, ThinkingEffort},
    tsp::sanitize_terminal_text,
};

/// Code of the `TurnFailed` event for a turn that the user cancelled.
const CANCELLED_TURN_CODE: &str = "CANCELLED";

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
    pub symbol_preset: SymbolPreset,
    /// How permission requests are answered. The status bar shows it unless it is the default.
    pub approval: ApprovalIndicator,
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
            approval: ApprovalIndicator::Default,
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

/// Cache validation key for a rendered [`TranscriptEntry`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EntryCacheKey {
    /// Entry was written through [`TuiAppState`] methods and carries an O(1) monotonic generation
    /// plus a lightweight structural tag that catches direct external mutations to `pub transcript`.
    Tracked {
        generation: NonZeroU64,
        auxiliary: Option<NonZeroU64>,
        shape: u64,
    },
    /// Entry was added directly to `pub transcript` or `pub thinking_traces`; fall back to content
    /// fingerprinting.
    Fingerprint(u64),
}

/// The rendered rows of every [`TranscriptEntry`] that does not change with the time.
#[derive(Debug, Default)]
pub(crate) struct TranscriptRenderCacheInner {
    pub width: usize,
    pub theme_fingerprint: u64,
    pub expanded: bool,
    pub show_thinking: bool,
    pub entries: HashMap<usize, (EntryCacheKey, Vec<Line<'static>>)>,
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
    /// Whether somebody listens for a request to cancel the running turn.
    pub(crate) turn_cancel_connected: bool,
    tool_index: BTreeMap<LogicalCallId, usize>,
    /// Monotonic mutation generation per transcript index for O(1) render-cache checks.
    transcript_generations: Vec<Option<NonZeroU64>>,
    next_transcript_generation: u64,
    /// Monotonic mutation generation per `TurnId` for `thinking_traces`.
    thinking_generations: BTreeMap<TurnId, NonZeroU64>,
    scroll_bounds: ScrollBounds,
    approval_viewport: ApprovalViewport,
    /// How many approval prompts were shown. Tells apart prompts with the same ID.
    approval_prompts: u64,
    /// The panel that a key has opened. While an approval prompt is open, it is hidden and gets no
    /// keys.
    overlay: Option<Overlay>,
    /// How many panels were opened.
    overlays_opened: u64,
    settings: SettingsSnapshot,
    /// How many setting changes were sent to the host.
    setting_changes: u64,
    pending_settings: PendingChanges,
    /// The last problem of the host that the user has seen, and the number of its change.
    seen_problem: Option<(u64, String)>,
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

    /// Synchronize generation slots after any external mutation to `pub transcript`.
    fn sync_transcript_generations(&mut self) {
        let len = self.transcript.len();
        if self.transcript_generations.len() > len {
            self.transcript_generations.truncate(len);
        } else if self.transcript_generations.len() < len {
            self.transcript_generations.resize(len, None);
        }
    }

    fn next_generation(&mut self) -> NonZeroU64 {
        let next = self.next_transcript_generation.checked_add(1).unwrap_or(1);
        self.next_transcript_generation = next;
        NonZeroU64::new(next).unwrap_or(NonZeroU64::MIN)
    }

    pub(super) fn push_transcript_entry(&mut self, entry: TranscriptEntry) -> usize {
        self.sync_transcript_generations();
        let index = self.transcript.len();
        let generation = self.next_generation();
        self.transcript.push(entry);
        self.transcript_generations.push(Some(generation));
        index
    }

    pub(super) fn bump_transcript_generation(&mut self, index: usize) {
        self.sync_transcript_generations();
        if index < self.transcript_generations.len() {
            let generation = self.next_generation();
            if let Some(slot) = self.transcript_generations.get_mut(index) {
                *slot = Some(generation);
            }
        }
    }

    pub(super) fn bump_thinking_generation(&mut self, turn_id: TurnId) {
        let generation = self.next_generation();
        self.thinking_generations.insert(turn_id, generation);
    }

    pub(crate) fn truncate_transcript(&mut self, len: usize) {
        self.transcript.truncate(len);
        self.transcript_generations.truncate(len);
        self.tool_index.retain(|_, index| *index < len);
    }

    pub(crate) fn transcript_entry_generation(&self, index: usize) -> Option<NonZeroU64> {
        self.transcript_generations.get(index).copied().flatten()
    }

    pub(crate) fn thinking_trace_generation(&self, turn_id: TurnId) -> Option<NonZeroU64> {
        self.thinking_generations.get(&turn_id).copied()
    }

    /// Record a user message in the transcript (sanitized of raw control escapes).
    pub fn push_user_message(&mut self, text: impl AsRef<str>) {
        self.push_transcript_entry(TranscriptEntry::User {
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
        self.push_transcript_entry(TranscriptEntry::Notice {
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
        self.bump_thinking_generation(turn_id);

        let has_turn = self.transcript.iter().any(
            |item| matches!(item, TranscriptEntry::Assistant { turn_id: item_turn, .. } if *item_turn == turn_id),
        );
        if !has_turn {
            self.push_transcript_entry(TranscriptEntry::Assistant {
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

    /// The run has ended with `last_turn`. A run has one turn for each answer of the model, and only
    /// the last one is named in the event.
    fn finish_assistant_entries(
        &mut self,
        last_turn: TurnId,
        mut reason: Option<ProviderFinishReason>,
    ) {
        for entry in self.transcript.iter_mut().rev() {
            if let TranscriptEntry::Assistant {
                turn_id,
                completed,
                finish_reason,
                ..
            } = entry
            {
                *completed = true;
                if *turn_id == last_turn && reason.is_some() {
                    *finish_reason = reason.take();
                }
            }
        }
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
                // Notices can come at any time and do not cut an answer in two.
                let last_index = self
                    .transcript
                    .iter()
                    .enumerate()
                    .rev()
                    .find(|(_, entry)| !matches!(entry, TranscriptEntry::Notice { .. }))
                    .map(|(index, _)| index);
                if let Some(index) = last_index {
                    if let Some(TranscriptEntry::Assistant {
                        turn_id: existing_turn,
                        text,
                        completed,
                        ..
                    }) = self.transcript.get_mut(index)
                    {
                        if *existing_turn == *turn_id && !*completed {
                            text.push_str(&clean);
                            self.bump_transcript_generation(index);
                            return;
                        }
                    }
                }
                self.push_transcript_entry(TranscriptEntry::Assistant {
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
                let clean_name = shown_text(tool_name, MAX_TOOL_NAME_BYTES);
                self.dock.status_label = format!("Tool {clean_name}: {state:?}");
                if let Some(&idx) = self.tool_index.get(logical_call_id) {
                    if let Some(TranscriptEntry::Tool(view)) = self.transcript.get_mut(idx) {
                        view.tool_name = clean_name;
                        view.state = *state;
                        self.bump_transcript_generation(idx);
                        return;
                    }
                }
                let idx = self.push_transcript_entry(TranscriptEntry::Tool(ToolExecutionView {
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
                if let Some(&idx) = self.tool_index.get(&update.logical_call_id) {
                    if let Some(TranscriptEntry::Tool(view)) = self.transcript.get_mut(idx) {
                        push_tool_progress(
                            view,
                            &update.message,
                            update.bytes_processed,
                            update.total_bytes,
                        );
                        self.bump_transcript_generation(idx);
                        return;
                    }
                }
                let mut view = ToolExecutionView {
                    logical_call_id: update.logical_call_id,
                    tool_name: "tool".to_owned(),
                    state: EffectLifecycleState::Dispatched,
                    progress_messages: Vec::new(),
                    bytes_processed: None,
                    total_bytes: None,
                    output_text: Vec::new(),
                    details_lines: Vec::new(),
                    artifacts: Vec::new(),
                    is_error: false,
                    terminal_summary: None,
                };
                push_tool_progress(
                    &mut view,
                    &update.message,
                    update.bytes_processed,
                    update.total_bytes,
                );
                let idx = self.push_transcript_entry(TranscriptEntry::Tool(view));
                self.tool_index.insert(update.logical_call_id, idx);
            }
            EngineEvent::ToolCallFinished {
                session_id,
                turn_id,
                result,
            } => {
                self.dock.session_id = Some(*session_id);
                self.dock.active_turn_id = Some(*turn_id);
                let clean_name = shown_text(&result.tool_name, MAX_TOOL_NAME_BYTES);
                let idx = if let Some(index) = self.tool_index.get(&result.logical_call_id).copied()
                {
                    index
                } else {
                    let index =
                        self.push_transcript_entry(TranscriptEntry::Tool(ToolExecutionView {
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
                    self.tool_index.insert(result.logical_call_id, index);
                    index
                };
                if let Some(TranscriptEntry::Tool(view)) = self.transcript.get_mut(idx) {
                    view.tool_name = clean_name;
                    apply_tool_outcome(view, &result.outcome, OutcomeLimits::LIVE);
                    self.bump_transcript_generation(idx);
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
                self.finish_assistant_entries(*turn_id, Some(*finish_reason));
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
                let level = if code == CANCELLED_TURN_CODE {
                    "Cancelled".clone_into(&mut self.dock.status_label);
                    NoticeLevel::Warning
                } else {
                    self.dock.status_label = format!("Failed: {clean_code}");
                    NoticeLevel::Error
                };
                self.finish_assistant_entries(*turn_id, None);
                self.push_transcript_entry(TranscriptEntry::Notice {
                    level,
                    code: clean_code,
                    message: clean_msg,
                });
            }
            EngineEvent::HostUiRequested(req) => {
                self.dock.pending_host_ui = Some(req.clone());
                "Host UI Request".clone_into(&mut self.dock.status_label);
            }
            EngineEvent::Warning { code, message } => {
                self.push_transcript_entry(TranscriptEntry::Notice {
                    level: NoticeLevel::Warning,
                    code: sanitize_terminal_text(code),
                    message: sanitize_terminal_text(message),
                });
            }
            EngineEvent::Error { code, message } => {
                let clean_code = sanitize_terminal_text(code);
                let clean_msg = sanitize_terminal_text(message);
                self.dock.status_label = format!("Error: {clean_code}");
                self.push_transcript_entry(TranscriptEntry::Notice {
                    level: NoticeLevel::Error,
                    code: clean_code,
                    message: clean_msg,
                });
            }
        }
    }
}
