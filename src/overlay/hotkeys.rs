//! Binding-aware `/hotkeys` interactive overlay displaying active bindings, conflicts, and
//! built-in editing, session-list, and approval shortcuts.

use super::{SelectionStep, filter::FilterInput};
use crate::keybindings::{KeyActionId, KeybindingConflict, KeybindingMap};

/// One display row inside [`HotkeysOverlay`] (either a configurable `keybindings.yml` action
/// or a fixed built-in shortcut for composer editing, session management, or approvals).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HotkeyOverlayRow {
    pub action: Option<KeyActionId>,
    pub scope_label: &'static str,
    pub keys_label: String,
    pub description: &'static str,
    pub is_overridden: bool,
    pub has_conflict: bool,
}

const FIXED_HOTKEYS: &[(&str, &str, &str)] = &[
    // Composer & Editing
    (
        "Composer & Editing",
        "Ctrl+A / Ctrl+E",
        "Move cursor to start / end of line",
    ),
    (
        "Composer & Editing",
        "Alt+B / Alt+F",
        "Move backward / forward one word",
    ),
    ("Composer & Editing", "Ctrl+W", "Delete word backward"),
    (
        "Composer & Editing",
        "Ctrl+U / Ctrl+K",
        "Kill to start / end of line",
    ),
    (
        "Composer & Editing",
        "Ctrl+Y / Alt+Y",
        "Yank killed text / cycle kill ring",
    ),
    (
        "Composer & Editing",
        "Ctrl+- / Ctrl+^",
        "Undo / redo composer edit",
    ),
    (
        "Composer & Editing",
        "Ctrl+] / Ctrl+Alt+]",
        "Jump forward / backward to next character",
    ),
    (
        "Composer & Editing",
        "Alt+E",
        "Expand collapsed paste chip at cursor",
    ),
    // Session List (/resume)
    (
        "Session Picker",
        "F2 / Ctrl+S",
        "Pin or unpin selected session",
    ),
    (
        "Session Picker",
        "Del / Ctrl+D",
        "Delete selected session (with confirm)",
    ),
    (
        "Session Picker",
        "Tab",
        "Switch session list scope (workspace / all)",
    ),
    // Approval Dialog
    (
        "Approval Dialog",
        "y / s / n",
        "Approve once / approve for session / deny",
    ),
    (
        "Approval Dialog",
        "↑/↓ · Enter / Esc",
        "Choose approval action / confirm or deny",
    ),
];

/// Interactive searchable `/hotkeys` overlay backed by the active [`KeybindingMap`] plus fixed
/// built-in editing, session-picker, and approval keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HotkeysOverlay {
    rows: Vec<HotkeyOverlayRow>,
    conflicts: Vec<KeybindingConflict>,
    filter: FilterInput,
    selected: usize,
}

impl HotkeysOverlay {
    /// Snapshot active keybindings and any detected conflicts from `map`, without the `hidden`
    /// actions, which cannot be used now, followed by fixed editing/session/approval shortcuts.
    pub fn from_map(map: &KeybindingMap, hidden: &[KeyActionId]) -> Self {
        let mut rows: Vec<HotkeyOverlayRow> = map
            .hotkeys_rows()
            .into_iter()
            .filter(|row| !hidden.contains(&row.action))
            .map(|row| HotkeyOverlayRow {
                action: Some(row.action),
                scope_label: row.scope.label(),
                keys_label: row.keys_label,
                description: row.description,
                is_overridden: row.is_overridden,
                has_conflict: row.has_conflict,
            })
            .collect();
        for &(scope_label, keys_label, description) in FIXED_HOTKEYS {
            rows.push(HotkeyOverlayRow {
                action: None,
                scope_label,
                keys_label: keys_label.to_owned(),
                description,
                is_overridden: false,
                has_conflict: false,
            });
        }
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

    pub fn visible(&self) -> Vec<&HotkeyOverlayRow> {
        self.rows
            .iter()
            .filter(|row| {
                self.filter.matches([
                    row.action.map_or("", KeyActionId::as_str),
                    row.scope_label,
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

    pub fn selected(&self) -> Option<&HotkeyOverlayRow> {
        self.visible().into_iter().nth(self.selected_index())
    }

    pub(crate) fn move_selection(&mut self, step: SelectionStep) {
        self.selected = step.apply(self.selected, self.visible().len());
    }
}
