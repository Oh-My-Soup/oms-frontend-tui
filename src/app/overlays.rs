//! The panels in the state: opening, filling and closing them, and changing a setting.

use oms_contracts::TurnId;

use super::{TranscriptEntry, TuiAppState};
use crate::{
    composer::{ComposerShapeId, PendingSecretPaste},
    overlay::{
        HistorySearchOverlay, ModelPicker, Overlay, PendingChanges, PtyConsoleOverlay, RewindEntry,
        RewindOverlay, SecretPasteOverlay, SelectionStep, SessionEntry, SessionPicker,
        SettingChange, SettingsPanel, ThinkingSelector, TranscriptSearchOverlay, TreeFilter,
        TreeOverlay, ValueStep,
    },
    settings::{SettingKey, SettingRow, SettingsSnapshot},
    slash::listed_setting,
    theme::OmsTheme,
};

impl TuiAppState {
    /// The open panel. An approval prompt hides it.
    pub fn overlay(&self) -> Option<&Overlay> {
        self.overlay.as_ref()
    }

    /// Whether an overlay is currently open and actively capturing keys (excludes minimized PTY).
    pub fn has_active_overlay(&self) -> bool {
        match &self.overlay {
            None => false,
            Some(Overlay::PtyConsole(pty)) => !pty.is_minimized(),
            Some(_) => true,
        }
    }

    /// Whether an active (non-minimized) PTY console overlay is currently focused.
    pub fn has_active_pty_console(&self) -> bool {
        matches!(&self.overlay, Some(Overlay::PtyConsole(pty)) if !pty.is_minimized())
    }

    /// Whether a live (non-minimized, not yet exited) PTY console overlay is currently focused.
    pub fn has_live_active_pty_console(&self) -> bool {
        matches!(
            &self.overlay,
            Some(Overlay::PtyConsole(pty)) if !pty.is_minimized() && pty.exited().is_none()
        )
    }

    /// Borrow a detached / minimized PTY session parked in the dock, if any.
    pub fn background_pty(&self) -> Option<&PtyConsoleOverlay> {
        self.background_pty.as_ref()
    }

    pub(crate) fn background_pty_mut(&mut self) -> Option<&mut PtyConsoleOverlay> {
        self.background_pty.as_mut()
    }

    pub(crate) fn overlay_mut(&mut self) -> Option<&mut Overlay> {
        self.overlay.as_mut()
    }

    /// The number of the panel that is open now.
    pub(crate) fn open_overlay_number(&self) -> Option<u64> {
        self.has_active_overlay().then_some(self.overlays_opened)
    }

    /// Open the settings with what the host has reported last.
    pub fn open_settings(&mut self) {
        self.show_overlay(Overlay::Settings(SettingsPanel::default()));
    }

    /// Open the list of stored sessions. It is empty until [`Self::fill_session_picker`].
    ///
    /// With `at_start` no session is open yet, so closing the list asks for a new one.
    pub fn open_session_picker(&mut self, at_start: bool) {
        self.show_overlay(Overlay::Sessions(SessionPicker::new(at_start)));
    }

    /// Open the searchable Model Picker / Hub (`persistent = false` for `Alt+P`, `true` for `Alt+M`).
    pub fn open_model_picker(&mut self, persistent: bool) {
        let picker = ModelPicker::new(self.available_models.clone(), persistent);
        self.show_overlay(Overlay::ModelPicker(picker));
    }

    /// Open the Thinking Effort Selector overlay.
    pub fn open_thinking_selector(&mut self) {
        let selector = ThinkingSelector::new(self.chrome.thinking_effort);
        self.show_overlay(Overlay::Thinking(selector));
    }

    /// Open the interactive `/tree` overlay with `mode`.
    pub fn open_tree_overlay(&mut self, mode: TreeFilter) {
        let tree = TreeOverlay::new(self.tree_nodes.clone(), mode);
        self.show_overlay(Overlay::Tree(tree));
    }

    /// Open the interactive `/rewind` overlay (falling back to transcript user prompts if the host
    /// has not supplied explicit checkpoints).
    pub fn open_rewind_overlay(&mut self) {
        let points = if self.rewind_points.is_empty() {
            self.fallback_rewind_points()
        } else {
            self.rewind_points.clone()
        };
        self.show_overlay(Overlay::Rewind(RewindOverlay::new(points)));
    }

    /// Open the `Ctrl+R` fuzzy prompt history search picker.
    pub fn open_history_search(&mut self) {
        let mut combined = Vec::new();
        combined.extend(self.composer.history().iter().rev().cloned());
        combined.extend(self.host_prompt_history.iter().rev().cloned());
        let original = self.composer.text().to_owned();
        self.show_overlay(Overlay::HistorySearch(HistorySearchOverlay::new(
            combined, original,
        )));
    }

    /// Open the `Alt+/` interactive transcript search overlay, recording current scroll offset.
    pub fn open_transcript_search(&mut self) {
        let search = TranscriptSearchOverlay::from_transcript_with_scroll(
            &self.transcript,
            self.scroll_offset,
        );
        self.show_overlay(Overlay::TranscriptSearch(search));
    }

    /// Open an interactive PTY console overlay for an `oms-tool-shell` `pty: true` process.
    pub fn open_pty_console(
        &mut self,
        pty_id: impl Into<String>,
        title: impl AsRef<str>,
        cols: u16,
        rows: u16,
    ) {
        let console = PtyConsoleOverlay::new(pty_id, title, cols, rows);
        if self
            .background_pty
            .as_ref()
            .is_some_and(|bg| bg.pty_id() == console.pty_id())
        {
            self.background_pty = None;
        }
        self.show_overlay(Overlay::PtyConsole(console));
    }

    /// Register a runtime PTY session in the dock without opening or clobbering any overlay (`R16`).
    ///
    /// The operator opens it interactively via `F12` or `Alt+B`. If an open PTY console already
    /// tracks the same `pty_id`, its dimensions are updated in place.
    pub fn register_background_pty(
        &mut self,
        pty_id: impl Into<String>,
        title: impl AsRef<str>,
        cols: u16,
        rows: u16,
    ) {
        let mut console = PtyConsoleOverlay::new(pty_id, title, cols, rows);
        if let Some(Overlay::PtyConsole(active)) = &mut self.overlay {
            if active.pty_id() == console.pty_id() {
                let _ = active.resize(cols, rows);
                return;
            }
        }
        console.set_minimized(true);
        self.background_pty = Some(console);
    }

    /// Minimize the active PTY console overlay into the dock, returning keyboard focus to the TUI.
    pub fn minimize_pty_console(&mut self) -> bool {
        if matches!(self.overlay, Some(Overlay::PtyConsole(_))) {
            if let Some(Overlay::PtyConsole(mut pty)) = self.overlay.take() {
                pty.set_minimized(true);
                self.background_pty = Some(pty);
                return true;
            }
        }
        false
    }

    /// Open or restore a minimized/docked PTY console overlay from keyboard input (`F12` / `Alt+B`).
    pub fn restore_pty_console(&mut self) -> bool {
        if let Some(Overlay::PtyConsole(pty)) = &mut self.overlay {
            if pty.is_minimized() {
                pty.set_minimized(false);
                return true;
            }
            return false;
        }
        if self.overlay.is_some() {
            return false;
        }
        if let Some(mut pty) = self.background_pty.take() {
            pty.set_minimized(false);
            self.show_overlay(Overlay::PtyConsole(pty));
            return true;
        }
        false
    }

    /// Open the pasted-secret confirmation prompt (`P0-24`).
    pub fn open_secret_paste_prompt(&mut self, pending: PendingSecretPaste) {
        self.show_overlay(Overlay::SecretPaste(SecretPasteOverlay::new(pending)));
    }

    /// Push live output to the matching active or docked PTY console if `pty_id` matches.
    pub fn push_pty_output(&mut self, pty_id: &str, chunk: &str) {
        if let Some(Overlay::PtyConsole(pty)) = &mut self.overlay {
            if pty.pty_id() == pty_id {
                pty.push_output(chunk);
                return;
            }
        }
        if let Some(pty) = &mut self.background_pty {
            if pty.pty_id() == pty_id {
                pty.push_output(chunk);
            }
        }
    }

    /// Mark the matching active or docked PTY console as exited if `pty_id` matches.
    pub fn mark_pty_exited(&mut self, pty_id: &str, exit_code: i32) {
        if let Some(Overlay::PtyConsole(pty)) = &mut self.overlay {
            if pty.pty_id() == pty_id {
                pty.mark_exited(exit_code);
                return;
            }
        }
        if let Some(pty) = &mut self.background_pty {
            if pty.pty_id() == pty_id {
                pty.mark_exited(exit_code);
            }
        }
    }

    fn fallback_rewind_points(&self) -> Vec<RewindEntry> {
        let mut points = Vec::new();
        for (idx, entry) in self.transcript.iter().enumerate().rev() {
            if let TranscriptEntry::User { text } = entry {
                let id = u64::try_from(idx + 1).unwrap_or(u64::MAX);
                points.push(RewindEntry {
                    entry_id: id,
                    turn_id: TurnId::new(id),
                    prompt_text: text.clone(),
                    attachments: Vec::new(),
                    summary: text.clone(),
                    timestamp_ms: self.chrome.now_ms,
                });
            }
        }
        points
    }

    pub(super) fn show_overlay(&mut self, overlay: Overlay) {
        self.mark_settings_problem_seen();
        self.enable_oh_my_soup();
        self.overlay = Some(overlay);
        self.overlays_opened = self.overlays_opened.saturating_add(1);
    }

    pub fn close_overlay(&mut self) {
        self.mark_settings_problem_seen();
        self.overlay = None;
    }

    /// Record any displayed settings problem as seen once an open settings panel is dismissed.
    fn mark_settings_problem_seen(&mut self) {
        if matches!(self.overlay, Some(Overlay::Settings(_))) {
            if let Some(problem) = self.settings.problem.take() {
                self.seen_problem = Some((self.settings.applied_change, problem));
            }
        }
    }

    /// Go back to the panel, or to none, that was open before a key.
    pub(crate) fn restore_overlay(&mut self, previous: Option<Overlay>) {
        self.overlay = previous;
    }

    /// Show `sessions` in the session picker. Does nothing if it is not open any more.
    pub fn fill_session_picker(&mut self, sessions: Vec<SessionEntry>, has_more: bool) {
        if let Some(Overlay::Sessions(picker)) = &mut self.overlay {
            picker.set_sessions(sessions, has_more);
        }
    }

    /// The settings of the host as it reported them last.
    pub fn settings(&self) -> &SettingsSnapshot {
        &self.settings
    }

    /// The rows of the settings panel, before its filter (expands to include all Wave 2A own
    /// settings when viewing one of the 10 tabs).
    pub fn settings_rows(&self) -> Vec<SettingRow> {
        if let Some(Overlay::Settings(panel)) = &self.overlay {
            if let Some(tab) = panel.active_tab() {
                return self.settings.rows_for_tab(&self.chrome, tab);
            }
        }
        self.settings.all_rows(&self.chrome)
    }

    /// All settings rows including every Wave 2A interface-owned setting (for `/settings <name>`).
    pub(crate) fn settings_command_rows(&self) -> Vec<SettingRow> {
        self.settings.all_rows_with_wave2(&self.chrome)
    }

    /// Take over the settings that are in effect now.
    pub fn apply_settings(&mut self, snapshot: SettingsSnapshot) {
        self.settings = snapshot.sanitized();
        self.chrome.approval = self.settings.approval;
        self.pending_settings.confirm(self.settings.applied_change);
        // The host repeats a problem with every snapshot until the next change.
        let applied_change = self.settings.applied_change;
        let is_seen = self.seen_problem.as_ref().is_some_and(|(number, seen)| {
            *number == applied_change && self.settings.problem.as_ref() == Some(seen)
        });
        if is_seen {
            self.settings.problem = None;
        }
        if matches!(self.overlay, Some(Overlay::Settings(_))) {
            let rows = self.settings_rows();
            if let Some(Overlay::Settings(panel)) = &mut self.overlay {
                panel.clamp_selection(&rows);
            }
        }
    }

    /// The changes that the host has not dealt with yet.
    pub(crate) fn pending_settings(&self) -> &PendingChanges {
        &self.pending_settings
    }

    /// Number a change for the host. A setting of the host is pending until a snapshot confirms it.
    pub(crate) fn new_setting_change(&mut self, key: SettingKey, value: &str) -> SettingChange {
        self.setting_changes = self.setting_changes.saturating_add(1);
        let change = SettingChange {
            number: self.setting_changes,
            value: value.to_owned(),
        };
        if key.own_value(&self.chrome).is_none() {
            self.pending_settings.add(key, change.clone());
        }
        change
    }

    /// Forget a change that did not reach the host.
    pub(crate) fn forget_setting_change(&mut self, number: u64) {
        self.pending_settings.forget(number);
    }

    /// Move the highlight in the `/` popup across `entries`. A list of values starts at the one
    /// that is set now.
    pub(crate) fn step_slash_popup_entries(
        &mut self,
        entries: &[crate::slash::PopupEntry],
        step: SelectionStep,
    ) {
        let rows = self.settings_rows();
        let current = listed_setting(self.composer.text())
            .and_then(|key| rows.iter().find(|row| row.key == key))
            .map(|row| self.pending_settings.shown_value(row));
        self.composer.popup_step_items(entries, step, current);
    }

    /// Move the selected setting to another value. Returns the change if the host has to know it.
    pub(crate) fn step_selected_setting(
        &mut self,
        step: ValueStep,
    ) -> Option<(SettingKey, SettingChange)> {
        let rows = self.settings_rows();
        let Some(Overlay::Settings(panel)) = &self.overlay else {
            return None;
        };
        let row = panel.selected(&rows)?;
        let key = row.key;
        let value = self.pending_settings.next_value(row, step)?;
        self.apply_own_setting(key, value);
        // Nobody but the interface shows output, so there is nothing to save.
        (key != SettingKey::ExpandedOutput).then(|| (key, self.new_setting_change(key, value)))
    }

    /// Apply a setting of the interface itself. Returns `false` if it belongs to the host, or if
    /// there is no such value.
    pub(crate) fn apply_own_setting(&mut self, key: SettingKey, value: &str) -> bool {
        match key {
            SettingKey::Theme => {
                if let Some(theme) = OmsTheme::builtin(value) {
                    self.chrome.theme_name = theme.name;
                    self.chrome.custom_theme = None;
                    return true;
                }
                if let Some(dir) = self.chrome.custom_themes_dir.clone() {
                    if let Ok(theme) = crate::theme::load_custom_theme_from_dir(&dir, value) {
                        self.chrome.theme_name.clone_from(&theme.name);
                        self.chrome.custom_theme = Some(theme);
                        return true;
                    }
                }
                false
            }
            SettingKey::ComposerShape => {
                let Some(shape) = ComposerShapeId::parse(value) else {
                    return false;
                };
                self.chrome.composer_shape = shape;
                true
            }
            SettingKey::ExpandedOutput => {
                let Some(value) = key.parse_value(value) else {
                    return false;
                };
                if self.chrome.expanded != (value == "on") {
                    self.toggle_expanded();
                }
                true
            }
            SettingKey::SymbolPreset => {
                let Some(preset) = crate::theme::SymbolPreset::parse(value) else {
                    return false;
                };
                self.chrome.symbol_preset = preset;
                true
            }
            SettingKey::StatusPreset => {
                let Some(preset) = crate::status_presets::StatusBarPreset::parse(value) else {
                    return false;
                };
                self.chrome.status_bar_preset = preset;
                true
            }
            SettingKey::ViewportMode => {
                let Some(mode) = crate::terminal_caps::ViewportMode::parse(value) else {
                    return false;
                };
                self.chrome.viewport_mode = mode;
                true
            }
            SettingKey::VimMode => {
                let Some(parsed) = key.parse_value(value) else {
                    return false;
                };
                self.set_vim_mode(parsed == "on");
                true
            }
            SettingKey::ReadGroupCollapse => {
                let Some(parsed) = key.parse_value(value) else {
                    return false;
                };
                self.chrome.collapse_read_groups = parsed == "on";
                true
            }
            SettingKey::ApprovalMode
            | SettingKey::ShellSandbox
            | SettingKey::BrowserPublicSubresources
            | SettingKey::ThinkingEffort
            | SettingKey::ExecutionMode
            | SettingKey::ToolPack
            | SettingKey::Memory
            | SettingKey::Observer
            | SettingKey::DefaultProvider
            | SettingKey::DefaultModel
            | SettingKey::ConfigPath
            | SettingKey::DeniedTools
            | SettingKey::RestrictedPaths
            | SettingKey::MeshListen
            | SettingKey::MeshControlPlane
            | SettingKey::MeshNodeName => false,
        }
    }
}
