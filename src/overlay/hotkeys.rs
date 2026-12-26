//! Binding-aware `/hotkeys` interactive overlay displaying active bindings and conflicts.

use super::{SelectionStep, filter::FilterInput};
use crate::keybindings::{HotkeyDisplayRow, KeyActionId, KeybindingConflict, KeybindingMap};

/// Interactive searchable `/hotkeys` overlay backed by the active [`KeybindingMap`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HotkeysOverlay {
    rows: Vec<HotkeyDisplayRow>,
    conflicts: Vec<KeybindingConflict>,
    filter: FilterInput,
    selected: usize,
}

impl HotkeysOverlay {
    /// Snapshot active keybindings and any detected conflicts from `map`, without the `hidden`
    /// actions, which cannot be used now.
    pub fn from_map(map: &KeybindingMap, hidden: &[KeyActionId]) -> Self {
        let mut rows = map.hotkeys_rows();
        rows.retain(|row| !hidden.contains(&row.action));
        Self {
            rows,
            conflicts: map.detect_conflicts(),
            filter: FilterInput::default(),
            selected: 0,
        }
    }

    pub fn filter(&self) -> &FilterInput {
        &self.filter
    }

    pub(crate) fn edit_filter(&mut self, edit: impl FnOnce(&mut FilterInput)) {
        edit(&mut self.filter);
        self.selected = 0;
    }

    pub fn conflicts(&self) -> &[KeybindingConflict] {
        &self.conflicts
    }

    pub fn total(&self) -> usize {
        self.rows.len()
    }

    pub fn visible(&self) -> Vec<&HotkeyDisplayRow> {
        self.rows
            .iter()
            .filter(|row| {
                self.filter.matches([
                    row.action.as_str(),
                    row.scope.label(),
                    row.keys_label.as_str(),
                    row.description,
                ])
            })
            .collect()
    }

    pub fn selected_index(&self) -> usize {
        let len = self.visible().len();
        self.selected.min(len.saturating_sub(1))
    }

    pub fn selected(&self) -> Option<&HotkeyDisplayRow> {
        self.visible().into_iter().nth(self.selected_index())
    }

    pub(crate) fn move_selection(&mut self, step: SelectionStep) {
        self.selected = step.apply(self.selected, self.visible().len());
    }
}
