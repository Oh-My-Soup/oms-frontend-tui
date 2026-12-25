//! The panels in the state: opening, filling and closing them, and changing a setting.

use super::TuiAppState;
use crate::{
    composer::ComposerShapeId,
    overlay::{
        Overlay, PendingChanges, SelectionStep, SessionEntry, SessionPicker, SettingChange,
        SettingsPanel, ValueStep,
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

    pub(crate) fn overlay_mut(&mut self) -> Option<&mut Overlay> {
        self.overlay.as_mut()
    }

    /// The number of the panel that is open now.
    pub(crate) fn open_overlay_number(&self) -> Option<u64> {
        self.overlay.is_some().then_some(self.overlays_opened)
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

    fn show_overlay(&mut self, overlay: Overlay) {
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

    /// The rows of the settings panel, before its filter.
    pub fn settings_rows(&self) -> Vec<SettingRow> {
        self.settings.all_rows(&self.chrome)
    }

    /// Take over the settings that are in effect now.
    pub fn apply_settings(&mut self, snapshot: SettingsSnapshot) {
        let selected = self.selected_setting();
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
                panel.restore_selection(selected, &rows);
            }
        }
    }

    /// The setting that a key would change now, if the settings are open.
    fn selected_setting(&self) -> Option<SettingKey> {
        let Some(Overlay::Settings(panel)) = &self.overlay else {
            return None;
        };
        panel.selected(&self.settings_rows()).map(|row| row.key)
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

    /// Move the highlight in the `/` popup. A list of values starts at the one that is set now.
    pub(crate) fn step_slash_popup(&mut self, step: SelectionStep) {
        let rows = self.settings_rows();
        let current = listed_setting(self.composer.text())
            .and_then(|key| rows.iter().find(|row| row.key == key))
            .map(|row| self.pending_settings.shown_value(row));
        self.composer.popup_step(step, current);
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
                let Some(theme) = OmsTheme::builtin(value) else {
                    return false;
                };
                self.chrome.theme_name = theme.name;
                self.chrome.custom_theme = None;
                true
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
