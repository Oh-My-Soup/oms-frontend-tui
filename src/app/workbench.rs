//! Extended interactive state helpers on [`TuiAppState`]: keybindings, Vim mode, steering queue,
//! composable dock HUD, status presets, and rich overlays.

use std::path::Path;

use super::TuiAppState;
use crate::{
    keybindings::{KeybindingLoadError, KeybindingMap},
    overlay::{
        BranchGraphNode, BranchGraphOverlay, BtwPanelOverlay, ContextBreakdownCategory,
        ContextOverlay, CopyExtractKind, CopyExtractorOverlay, HotkeysOverlay, LinkBrowserOverlay,
        Overlay, SetupWizardResult, SetupWizardState, SubagentTreeNode,
    },
    settings::SettingsTab,
    status_presets::StatusSegmentMetadata,
    steering::{QueuedTurnMessage, SteeringKind},
    theme::{AutoThemeSelector, OmsTheme, ThemeError, load_custom_theme_from_dir},
    tsp::sanitize_single_line,
};

impl TuiAppState {
    /// Load user keybindings from a YAML/JSON string into this state's [`KeybindingMap`].
    pub fn load_keybindings_yaml(&mut self, raw: &str) -> Result<(), KeybindingLoadError> {
        self.keybindings = KeybindingMap::from_yaml_str(raw)?;
        Ok(())
    }

    /// Load user keybindings from a config directory (`keybindings.yml` / `.yaml` / `.json`).
    pub fn load_keybindings_dir(&mut self, dir: &Path) -> Result<(), KeybindingLoadError> {
        self.keybindings = KeybindingMap::load_from_dir(dir)?;
        Ok(())
    }

    /// Enable or disable Vim modal composer editing, keeping `chrome.vim_mode` in sync.
    pub fn set_vim_mode(&mut self, enabled: bool) {
        self.chrome.vim_mode = enabled;
        self.vim.set_enabled(enabled);
    }

    /// Toggle Vim modal composer editing and return the new enabled state.
    pub fn toggle_vim_mode(&mut self) -> bool {
        let next = self.vim.toggle_enabled();
        self.chrome.vim_mode = next;
        next
    }

    /// Enqueue a mid-turn steering (`Ctrl+Enter`) or follow-up (`Ctrl+Q`) message.
    pub fn enqueue_steering(&mut self, kind: SteeringKind, text: impl AsRef<str>) -> Option<u64> {
        self.steering_queue.enqueue(kind, text, self.chrome.now_ms)
    }

    /// Pop the most recently queued steering/follow-up message back into the composer (`Alt+Up`).
    pub fn dequeue_steering_to_composer(&mut self) -> Option<QueuedTurnMessage> {
        let item = self.steering_queue.dequeue_latest_for_edit()?;
        self.composer.set_text(item.text.clone());
        Some(item)
    }

    /// Open the binding-aware searchable `/hotkeys` overlay reflecting active [`KeybindingMap`].
    pub fn open_hotkeys_overlay(&mut self) {
        let overlay = HotkeysOverlay::from_map(&self.keybindings);
        self.show_overlay(Overlay::Hotkeys(overlay));
    }

    /// Open the 10-tab `/settings` overlay directly on `tab`.
    pub fn open_settings_tab(&mut self, tab: SettingsTab) {
        self.show_overlay(Overlay::Settings(crate::overlay::SettingsPanel::on_tab(
            tab,
        )));
    }

    /// Populate detailed `/context` token breakdown categories and subagent tree nodes.
    pub fn set_context_breakdown(
        &mut self,
        categories: Vec<ContextBreakdownCategory>,
        subagents: Vec<SubagentTreeNode>,
    ) {
        self.context_categories = categories;
        self.subagent_tree_nodes = subagents;
    }

    /// Open the interactive `/context` token breakdown + subagent tree overlay.
    pub fn open_context_overlay(&mut self) {
        let overlay = if self.context_categories.is_empty() {
            ContextOverlay::estimate_from_transcript(
                &self.transcript,
                self.chrome.context_used_tokens,
                self.chrome.context_window_tokens,
                self.subagent_tree_nodes.clone(),
            )
        } else {
            ContextOverlay::new(
                self.chrome.context_used_tokens,
                self.chrome.context_window_tokens,
                self.context_categories.clone(),
                self.subagent_tree_nodes.clone(),
            )
        };
        self.show_overlay(Overlay::Context(overlay));
    }

    /// Populate branch topology nodes for the visual branch graph picker (`Alt+B`).
    pub fn set_branch_graph_nodes(&mut self, nodes: Vec<BranchGraphNode>) {
        self.branch_graph_nodes = nodes;
    }

    /// Open the visual branch graph picker (`Alt+B`), synthesizing a root node if none were provided.
    pub fn open_branch_graph(&mut self) {
        let nodes = if self.branch_graph_nodes.is_empty() {
            vec![BranchGraphNode {
                branch_id: self
                    .dock
                    .branch_id
                    .unwrap_or_else(oms_contracts::BranchId::initial),
                parent_branch_id: None,
                label: "main".to_owned(),
                tip_summary: "Current active branch".to_owned(),
                entry_count: self.transcript.len(),
                is_current: true,
                timestamp_ms: self.chrome.now_ms,
            }]
        } else {
            self.branch_graph_nodes.clone()
        };
        self.show_overlay(Overlay::BranchGraph(BranchGraphOverlay::new(nodes)));
    }

    /// Open the `/btw` side-panel overlay for an off-context side question.
    pub fn open_btw_panel(&mut self, question: impl AsRef<str>) {
        self.show_overlay(Overlay::Btw(BtwPanelOverlay::new(question)));
    }

    /// Append a streamed text delta to the currently open `/btw` side-panel, if any.
    pub fn append_btw_delta(&mut self, delta: &str) {
        if let Some(Overlay::Btw(panel)) = self.overlay_mut() {
            panel.append_delta(delta);
        }
    }

    /// Mark the open `/btw` side-panel complete, if any.
    pub fn finish_btw_panel(&mut self) {
        if let Some(Overlay::Btw(panel)) = self.overlay_mut() {
            panel.mark_complete();
        }
    }

    /// Open the `/copy [code|cmd|link]` extractor overlay.
    pub fn open_copy_extractor(&mut self, kind: CopyExtractKind) {
        let overlay = CopyExtractorOverlay::from_transcript(&self.transcript, kind);
        self.show_overlay(Overlay::CopyExtractor(overlay));
    }

    /// Open the `/open` (`Alt+O`) interactive link browser overlay.
    pub fn open_link_browser(&mut self) {
        let overlay = LinkBrowserOverlay::from_transcript(&self.transcript);
        self.show_overlay(Overlay::LinkBrowser(overlay));
    }

    /// Open the 6-scene interactive first-run setup wizard.
    pub fn open_setup_wizard(&mut self) {
        self.show_overlay(Overlay::SetupWizard(SetupWizardState::new()));
    }

    /// Apply a completed [`SetupWizardResult`] directly onto local UI chrome and Vim mode.
    pub fn apply_setup_wizard_result(&mut self, result: &SetupWizardResult) {
        self.chrome.model_label.clone_from(&result.model_id);
        self.chrome.thinking_effort = result.thinking_effort;
        self.chrome.symbol_preset = result.symbol_preset;
        let _ = self.apply_own_setting(crate::settings::SettingKey::Theme, &result.theme_name);
        self.set_vim_mode(result.keybinding_profile.vim_enabled());
    }

    /// Load and apply a built-in (103 themes) or custom (`~/.oms/themes/<name>.json`) theme.
    ///
    /// Explicit theme selection clears any active [`AutoThemeSelector`] and preserves custom JSON
    /// palettes even when their internal `"name"` matches a built-in name or alias.
    pub fn apply_theme_by_name(
        &mut self,
        name: &str,
        custom_dir: Option<&Path>,
    ) -> Result<(), ThemeError> {
        if let Some(builtin) = OmsTheme::builtin(name) {
            self.chrome.theme_name = builtin.name;
            self.chrome.custom_theme = None;
            self.chrome.auto_theme = None;
            return Ok(());
        }
        let Some(dir) = custom_dir else {
            return Err(ThemeError::NotFound(sanitize_single_line(name)));
        };
        let custom = load_custom_theme_from_dir(dir, name)?;
        name.trim().clone_into(&mut self.chrome.theme_name);
        self.chrome.custom_theme = Some(custom);
        self.chrome.auto_theme = None;
        Ok(())
    }

    /// Configure and immediately materialize an [`AutoThemeSelector`] off the render loop.
    pub fn apply_auto_theme(&mut self, selector: AutoThemeSelector, terminal_is_light: bool) {
        self.chrome.apply_auto_theme(selector, terminal_is_light);
    }

    /// Re-resolve the active [`AutoThemeSelector`], if configured, against cached terminal
    /// background polarity.
    pub fn refresh_auto_theme(&mut self) {
        self.chrome
            .resolve_auto_theme(crate::theme::terminal_is_light_from_env());
    }

    /// Build live [`StatusSegmentMetadata`] combining explicit metadata, Vim mode, HUD counts,
    /// and token throughput.
    pub fn live_status_metadata(&self) -> StatusSegmentMetadata {
        let mut meta = self.status_metadata.clone();
        if meta.vim_badge.is_none() {
            meta.vim_badge = self.vim.status_badge();
        }
        if meta.active_subagents == 0 {
            meta.active_subagents = self.dock_hud.subagents.running_count();
        }
        if meta.active_jobs == 0 {
            meta.active_jobs = self.dock_hud.jobs.running_count();
        }
        if meta.tok_per_sec.is_none() {
            meta.tok_per_sec = self.chrome.tok_per_sec;
        }
        meta
    }
}
