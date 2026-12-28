//! Reactive TUI application state (`TuiAppState`) consuming `oms_contracts::EngineEvent`s
//! and rendering structured tool details without raw ANSI from tools (RFC-0001 §4.4 Slot 6).

mod events;
mod hydration;
mod overlays;
mod settings_command;
mod slash_execution;
mod tool_output;
mod tsp_projection;
mod types;
mod workbench;

use std::{
    collections::{BTreeMap, HashMap},
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering},
    },
};

use oms_contracts::{ApprovalRequest, LogicalCallId, RunId, TurnId};
use ratatui::text::Line;

pub use self::{
    hydration::history_tail,
    slash_execution::SlashCommandEffect,
    tool_output::format_structured_details,
    types::{
        ApprovalModalSelection, ApprovalModalState, DockStatus, NoticeLevel, ThinkingTrace,
        ToolExecutionView, TranscriptEntry, TuiLayoutMode, UiChromeConfig,
    },
};
use crate::{
    actions::ToolOutputVisibility,
    autocomplete::{ActiveCompletionPopup, AutocompleteCatalog, resolve_completion_popup},
    composer::{ComposerEditor, VimComposerState},
    dock_hud::DockHud,
    keybindings::KeybindingMap,
    overlay::{
        BranchGraphNode, ContextBreakdownCategory, HostUiDialogState, ModelPickerEntry, Overlay,
        PendingChanges, RewindEntry, SubagentTreeNode, TreeNodeEntry,
    },
    settings::SettingsSnapshot,
    slash::{FrecencyTracker, SlashBadgeContext},
    status_presets::{StatusSegmentMetadata, StatusSegmentRegistry},
    steering::SteeringQueue,
    terminal_caps::TerminalCapabilities,
    tool_presenters::ToolPresenterRegistry,
    tsp::{sanitize_single_line, sanitize_terminal_text},
};

/// Interior-mutable record of the most recent transcript layout computed by the renderer.
#[derive(Debug)]
struct ScrollBounds {
    known: AtomicBool,
    max_scroll: AtomicUsize,
    /// How much `max_scroll` has changed since `scroll_offset` was set. The offset counts from the
    /// end, so without this new text would move away what somebody is reading.
    growth: AtomicIsize,
    /// Pending transcript entry index requested by search jump (`usize::MAX` = none).
    pending_entry_jump: AtomicUsize,
    /// Exact scroll offset computed on layout for a pending entry jump (`usize::MAX` = none).
    override_offset: AtomicUsize,
}

impl Default for ScrollBounds {
    fn default() -> Self {
        Self {
            known: AtomicBool::new(false),
            max_scroll: AtomicUsize::new(0),
            growth: AtomicIsize::new(0),
            pending_entry_jump: AtomicUsize::new(usize::MAX),
            override_offset: AtomicUsize::new(usize::MAX),
        }
    }
}

impl Clone for ScrollBounds {
    fn clone(&self) -> Self {
        Self {
            known: AtomicBool::new(self.known.load(Ordering::Relaxed)),
            max_scroll: AtomicUsize::new(self.max_scroll.load(Ordering::Relaxed)),
            growth: AtomicIsize::new(self.growth.load(Ordering::Relaxed)),
            pending_entry_jump: AtomicUsize::new(self.pending_entry_jump.load(Ordering::Relaxed)),
            override_offset: AtomicUsize::new(self.override_offset.load(Ordering::Relaxed)),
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

    fn clear_jump(&self) {
        self.pending_entry_jump.store(usize::MAX, Ordering::Relaxed);
        self.override_offset.store(usize::MAX, Ordering::Relaxed);
    }
}

/// Interior-mutable record of how the renderer last laid out scrollable dock dialog text.
///
/// Both values are zero until a dialog has been drawn, so it cannot scroll before then.
#[derive(Debug, Default)]
struct ScrollViewport {
    max_scroll: AtomicUsize,
    page_rows: AtomicUsize,
}

impl Clone for ScrollViewport {
    fn clone(&self) -> Self {
        Self {
            max_scroll: AtomicUsize::new(self.max_scroll.load(Ordering::Relaxed)),
            page_rows: AtomicUsize::new(self.page_rows.load(Ordering::Relaxed)),
        }
    }
}

impl ScrollViewport {
    fn reset(&self) {
        self.max_scroll.store(0, Ordering::Relaxed);
        self.page_rows.store(0, Ordering::Relaxed);
    }

    fn record(&self, max_scroll: usize, page_rows: usize) {
        self.max_scroll.store(max_scroll, Ordering::Relaxed);
        self.page_rows.store(page_rows, Ordering::Relaxed);
    }

    fn get(&self) -> (usize, usize) {
        (
            self.max_scroll.load(Ordering::Relaxed),
            self.page_rows.load(Ordering::Relaxed),
        )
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
    /// Host-populated autocomplete catalog (`#<num>` refs).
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
    /// Customizable status bar segment registry backing [`crate::StatusBarPreset`].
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
    pub thinking_traces: BTreeMap<TurnId, ThinkingTrace>,
    pub scroll_offset: usize,
    pub layout_mode: TuiLayoutMode,
    /// Whether somebody listens for a request to cancel the running turn.
    pub(crate) turn_cancel_connected: bool,
    tool_index: BTreeMap<LogicalCallId, usize>,
    scroll_bounds: ScrollBounds,
    approval_viewport: ScrollViewport,
    host_ui_viewport: ScrollViewport,
    /// How many approval prompts were shown. Tells apart prompts with the same ID.
    approval_prompts: u64,
    /// How many `HostUiRequest` dialogs were shown. Tells apart consecutive dialogs.
    host_ui_dialogs: u64,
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
        self.scroll_bounds.clear_jump();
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
        }
    }

    /// Resolve the live unified completion popup (`/`, `#`, `:emoji:`), if open.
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
        )
    }

    /// Populate dynamic workspace paths for `/export` completions.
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
        self.host_ui_viewport.reset();
        if self.dock.active_turn_id.is_some() {
            "Running".clone_into(&mut self.dock.status_label);
        } else {
            "Ready".clone_into(&mut self.dock.status_label);
        }
    }

    pub(crate) fn reset_host_ui_viewport(&self) {
        self.host_ui_viewport.reset();
    }

    /// Record how far the active `HostUiRequest` dialog text can scroll and its visible page rows.
    pub(crate) fn record_host_ui_layout(&self, max_scroll: usize, page_rows: usize) {
        self.host_ui_viewport.record(max_scroll, page_rows);
    }

    /// Whether the active `HostUiRequest` dialog text currently overflows its viewport.
    pub(crate) fn host_ui_can_scroll(&self) -> bool {
        self.host_ui_viewport.get().0 > 0
    }

    /// Scroll the active `HostUiRequest` dialog text upward by `rows`.
    pub(crate) fn host_ui_scroll_up(&mut self, rows: usize) {
        let (max_scroll, _) = self.host_ui_viewport.get();
        self.host_ui_dialog.scroll_up(rows, max_scroll);
    }

    /// Scroll the active `HostUiRequest` dialog text downward by `rows`.
    pub(crate) fn host_ui_scroll_down(&mut self, rows: usize) {
        let (max_scroll, _) = self.host_ui_viewport.get();
        self.host_ui_dialog.scroll_down(rows, max_scroll);
    }

    /// Scroll the active `HostUiRequest` dialog text upward by one page.
    pub(crate) fn host_ui_page_up(&mut self) {
        let (max_scroll, page_rows) = self.host_ui_viewport.get();
        self.host_ui_dialog.scroll_up(page_rows, max_scroll);
    }

    /// Scroll the active `HostUiRequest` dialog text downward by one page.
    pub(crate) fn host_ui_page_down(&mut self) {
        let (max_scroll, page_rows) = self.host_ui_viewport.get();
        self.host_ui_dialog.scroll_down(page_rows, max_scroll);
    }

    /// Scroll the active `HostUiRequest` dialog text to the top line.
    pub(crate) fn host_ui_scroll_top(&mut self) {
        self.host_ui_dialog.scroll_to_top();
    }

    /// Scroll the active `HostUiRequest` dialog text to the bottom line.
    pub(crate) fn host_ui_scroll_bottom(&mut self) {
        let (max_scroll, _) = self.host_ui_viewport.get();
        self.host_ui_dialog.scroll_to_bottom(max_scroll);
    }

    /// Jump transcript scroll to the top-most row (`Ctrl+Home` when composer is empty).
    pub fn scroll_to_top(&mut self) {
        self.scroll_bounds.clear_jump();
        if let Some(max_scroll) = self.scroll_bounds.get() {
            self.scroll_offset = max_scroll;
        }
    }

    /// Jump transcript scroll to the latest bottom row (`Ctrl+End` when composer is empty).
    pub fn scroll_to_bottom(&mut self) {
        self.scroll_bounds.clear_jump();
        self.scroll_offset = 0;
    }

    /// Restore a previously saved scroll offset, clearing any pending or overridden search jump.
    pub(crate) fn restore_scroll_offset(&mut self, offset: usize) {
        self.scroll_bounds.clear_jump();
        self.scroll_offset = offset;
    }

    /// Scroll the transcript so the entry at `entry_index` starts at the top of the viewport
    /// on the next layout pass.
    pub fn scroll_to_transcript_entry(&mut self, entry_index: usize) {
        self.clamp_scroll_to_last_layout();
        if entry_index >= self.transcript.len() {
            return;
        }
        self.scroll_bounds
            .override_offset
            .store(usize::MAX, Ordering::Relaxed);
        self.scroll_bounds
            .pending_entry_jump
            .store(entry_index, Ordering::Relaxed);
    }

    /// Record that no part of the transcript is visible.
    pub(crate) fn record_hidden_transcript(&self) {
        self.scroll_bounds.record(0);
    }

    /// Record a layout that can scroll by `max_scroll` rows alongside each entry's starting row.
    /// Returns the scroll offset for it. If a search jump is pending, positions that entry at the
    /// top of the viewport; otherwise, if only rows were added or the height changed, keeps the
    /// first visible row steady.
    pub(crate) fn record_transcript_layout(
        &self,
        max_scroll: usize,
        has_same_rows: bool,
        entry_start_rows: &[usize],
    ) -> usize {
        let pending_jump = self
            .scroll_bounds
            .pending_entry_jump
            .swap(usize::MAX, Ordering::Relaxed);
        if pending_jump != usize::MAX {
            if let Some(&start_row) = entry_start_rows.get(pending_jump) {
                let target_offset = max_scroll.saturating_sub(start_row);
                self.scroll_bounds.record(max_scroll);
                self.scroll_bounds.growth.store(0, Ordering::Relaxed);
                self.scroll_bounds
                    .override_offset
                    .store(target_offset, Ordering::Relaxed);
                return target_offset;
            }
        }
        let override_off = self.scroll_bounds.override_offset.load(Ordering::Relaxed);
        let base_offset = if override_off == usize::MAX {
            self.scroll_offset
        } else {
            override_off
        };
        let growth = match self.scroll_bounds.get() {
            // With 0 the end was visible, and it stays visible.
            Some(previous @ 1..) if has_same_rows && base_offset > 0 => {
                let earlier = self.scroll_bounds.growth.load(Ordering::Relaxed);
                let added = max_scroll.checked_signed_diff(previous).unwrap_or(0);
                earlier.saturating_add(added)
            }
            _ => 0,
        };
        self.scroll_bounds.record(max_scroll);
        self.scroll_bounds.growth.store(growth, Ordering::Relaxed);
        base_offset.saturating_add_signed(growth).min(max_scroll)
    }

    /// Return the most recent layout `max_scroll`, if at least one frame has been rendered.
    pub fn last_max_scroll(&self) -> Option<usize> {
        self.scroll_bounds.get()
    }

    /// Move `scroll_offset` to what the last layout has shown, if known.
    pub fn clamp_scroll_to_last_layout(&mut self) {
        let override_off = self
            .scroll_bounds
            .override_offset
            .swap(usize::MAX, Ordering::Relaxed);
        let growth = std::mem::take(self.scroll_bounds.growth.get_mut());
        if override_off != usize::MAX {
            self.scroll_offset = override_off;
        } else if self.scroll_offset > 0 {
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
        self.scroll_bounds.clear_jump();
        self.scroll_offset = self.scroll_offset.saturating_add(rows);
        self.clamp_scroll_to_last_layout();
    }

    /// Scroll forward (downward toward latest bottom rows) in the transcript by `rows`.
    pub fn scroll_down(&mut self, rows: usize) {
        self.clamp_scroll_to_last_layout();
        self.scroll_bounds.clear_jump();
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
        self.approval_viewport = ScrollViewport::default();
        self.approval_prompts = self.approval_prompts.saturating_add(1);
        "Awaiting Trusted Approval".clone_into(&mut self.dock.status_label);
    }

    /// The number of the approval prompt that is open now.
    pub(crate) fn open_approval_prompt(&self) -> Option<u64> {
        self.approval_modal
            .is_some()
            .then_some(self.approval_prompts)
    }

    /// The number of the visible `HostUiRequest` dialog that is open now.
    pub(crate) fn open_host_ui_dialog(&self) -> Option<u64> {
        (self.dock.pending_host_ui.is_some() && !self.host_ui_dialog.is_hidden())
            .then_some(self.host_ui_dialogs)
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
        self.approval_viewport.record(max_scroll, page_rows);
    }

    /// Scroll the approval request text up by one page (display-only; `R16`).
    pub fn approval_page_up(&mut self) {
        let (max_scroll, page_rows) = self.approval_viewport.get();
        if let Some(modal) = &mut self.approval_modal {
            modal.scroll = modal.scroll.min(max_scroll).saturating_sub(page_rows);
        }
    }

    /// Scroll the approval request text down by one page (display-only; `R16`).
    pub fn approval_page_down(&mut self) {
        let (max_scroll, page_rows) = self.approval_viewport.get();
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
