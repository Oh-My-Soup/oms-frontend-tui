//! The settings panel: its filter and its selection, and the changes that the host has not
//! confirmed.

use super::{SelectionStep, filter::FilterInput};
use crate::settings::{SettingKey, SettingRow, SettingsTab};

/// A value that the user chose, before it is in effect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingChange {
    /// The number that the host returns once it has dealt with the change.
    pub number: u64,
    pub value: String,
}

/// In which direction a key goes through the values of a setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ValueStep {
    Previous,
    Next,
    /// The next value, or the first one after the last.
    Cycle,
}

/// The open 10-tab settings panel (`None` = unified All view; `Some(tab)` = single tab).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SettingsPanel {
    filter: FilterInput,
    /// Optional active tab among the 10 [`SettingsTab`]s (`None` shows all rows).
    active_tab: Option<SettingsTab>,
    /// Position among the rows that match the filter and active tab.
    selected: usize,
}

impl SettingsPanel {
    /// Open the settings panel directly on one of the 10 tabs.
    pub fn on_tab(tab: SettingsTab) -> Self {
        Self {
            filter: FilterInput::default(),
            active_tab: Some(tab),
            selected: 0,
        }
    }

    /// Currently active tab filter (`None` means All tabs combined).
    pub const fn active_tab(&self) -> Option<SettingsTab> {
        self.active_tab
    }

    /// Switch directly to a specific tab (or `None` for All).
    pub fn set_tab(&mut self, tab: Option<SettingsTab>) {
        self.active_tab = tab;
        self.selected = 0;
    }

    /// Cycle forward across `All -> Appearance -> Model -> ... -> Providers -> All`.
    pub fn next_tab(&mut self) {
        self.active_tab = match self.active_tab {
            None => Some(SettingsTab::ALL[0]),
            Some(SettingsTab::Providers) => None,
            Some(tab) => Some(tab.next()),
        };
        self.selected = 0;
    }

    /// Cycle backward across `All <- Appearance <- ... <- Providers`.
    pub fn prev_tab(&mut self) {
        self.active_tab = match self.active_tab {
            None => Some(SettingsTab::Providers),
            Some(SettingsTab::Appearance) => None,
            Some(tab) => Some(tab.prev()),
        };
        self.selected = 0;
    }

    pub fn filter(&self) -> &FilterInput {
        &self.filter
    }

    pub(crate) fn edit_filter(&mut self, edit: impl FnOnce(&mut FilterInput)) {
        edit(&mut self.filter);
        self.selected = 0;
    }

    /// The rows among `rows` that match the active tab and filter. A row is also found by the
    /// values that it can have, so it stays when its value changes.
    pub fn visible<'row>(&self, rows: &'row [SettingRow]) -> Vec<&'row SettingRow> {
        rows.iter()
            .filter(|row| {
                let tab_ok = self.active_tab.is_none_or(|tab| row.key.tab() == tab);
                if !tab_ok {
                    return false;
                }
                let fixed_value = (!row.is_editable()).then_some(row.value.as_str());
                self.filter.matches(
                    [
                        row.key.label(),
                        row.key.name(),
                        row.key.group().label(),
                        row.key.tab().label(),
                    ]
                    .into_iter()
                    .chain(fixed_value)
                    .chain(row.choices.iter().copied()),
                )
            })
            .collect()
    }

    /// Position of the selected row in [`Self::visible`].
    pub fn selected_index(&self) -> usize {
        self.selected
    }

    /// Position of the selected row clamped to a visible list of length `visible_len`.
    pub(crate) fn clamped_selected_index(&self, visible_len: usize) -> usize {
        self.selected.min(visible_len.saturating_sub(1))
    }

    pub fn selected<'row>(&self, rows: &'row [SettingRow]) -> Option<&'row SettingRow> {
        let visible = self.visible(rows);
        visible
            .get(self.clamped_selected_index(visible.len()))
            .copied()
    }

    /// Select `key` again after `rows` have changed, so that the next key does not change another
    /// setting. If it is not visible any more, the position only stays within the visible rows.
    pub(crate) fn restore_selection(&mut self, key: Option<SettingKey>, rows: &[SettingRow]) {
        let visible = self.visible(rows);
        self.selected = visible
            .iter()
            .position(|row| Some(row.key) == key)
            .unwrap_or_else(|| self.clamped_selected_index(visible.len()));
    }

    pub(crate) fn move_selection(&mut self, step: SelectionStep, rows: &[SettingRow]) {
        self.selected = step.apply(self.selected, self.visible(rows).len());
    }
}

/// The changes that the host has not dealt with yet, the oldest first. They outlive the panel, and
/// the slash commands add to them too.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PendingChanges(Vec<(SettingKey, SettingChange)>);

impl PendingChanges {
    pub(crate) fn add(&mut self, key: SettingKey, change: SettingChange) {
        self.0.push((key, change));
    }

    /// Forget a change that did not reach the host. The one before it still counts.
    pub(crate) fn forget(&mut self, number: u64) {
        self.0.retain(|(_, change)| change.number != number);
    }

    /// The host has dealt with all changes up to this number.
    pub(crate) fn confirm(&mut self, applied_change: u64) {
        self.0.retain(|(_, change)| change.number > applied_change);
    }

    /// The value that a setting gets, if it is not in effect yet.
    pub(crate) fn value(&self, key: SettingKey) -> Option<&str> {
        self.0
            .iter()
            .rev()
            .find(|(changed, _)| *changed == key)
            .map(|(_, change)| change.value.as_str())
    }

    /// The value that the user sees: the chosen one, also before it is in effect.
    pub(crate) fn shown_value<'this>(&'this self, row: &'this SettingRow) -> &'this str {
        self.value(row.key).unwrap_or(&row.value)
    }

    /// Whether a key can change the setting. The config can hold a value that is not on the list,
    /// such as a list of tools. A key could not bring it back, so it does not replace it either.
    pub(crate) fn can_step(&self, row: &SettingRow) -> bool {
        self.position(row).is_some()
    }

    fn position(&self, row: &SettingRow) -> Option<usize> {
        let shown = self.shown_value(row);
        row.choices.iter().position(|value| *value == shown)
    }

    /// The value that `step` leads to from the shown one. `None` if it stays the same.
    pub(crate) fn next_value(&self, row: &SettingRow, step: ValueStep) -> Option<&'static str> {
        let at = self.position(row)?;
        let next = match step {
            ValueStep::Previous => at.checked_sub(1)?,
            ValueStep::Next => at + 1,
            ValueStep::Cycle => (at + 1) % row.choices.len(),
        };
        row.choices.get(next).copied().filter(|_| next != at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrows_stop_at_the_ends_and_enter_goes_around() {
        let pending = PendingChanges::default();
        let row = |value: &str| SettingRow::editable(SettingKey::ApprovalMode, value);
        for (value, step, expected) in [
            ("default", ValueStep::Previous, None),
            ("default", ValueStep::Next, Some("prompt-all")),
            ("yolo", ValueStep::Next, None),
            ("yolo", ValueStep::Previous, Some("prompt-all")),
            ("yolo", ValueStep::Cycle, Some("default")),
        ] {
            assert_eq!(
                pending.next_value(&row(value), step),
                expected,
                "{value} {step:?}"
            );
        }
        let fixed = SettingRow::read_only(SettingKey::ConfigPath, "/etc/config.toml");
        assert_eq!(pending.next_value(&fixed, ValueStep::Cycle), None);
    }

    /// The first pack on the list has the shell.
    #[test]
    fn a_list_of_tools_is_not_replaced_by_a_step() {
        let pending = PendingChanges::default();
        let row = SettingRow::editable(SettingKey::ToolPack, "files");
        for step in [ValueStep::Previous, ValueStep::Next, ValueStep::Cycle] {
            assert_eq!(pending.next_value(&row, step), None, "{step:?}");
        }
        assert!(!pending.can_step(&row));
    }

    #[test]
    fn a_change_is_shown_until_the_host_has_dealt_with_it() {
        let mut pending = PendingChanges::default();
        let row = SettingRow::editable(SettingKey::Memory, "off");
        for (number, value) in [(4, "local"), (5, "mnemopi")] {
            let change = SettingChange {
                number,
                value: value.to_owned(),
            };
            pending.add(row.key, change);
        }
        // The answer to the change before does not bring the old value back.
        pending.confirm(4);
        assert_eq!(pending.shown_value(&row), "mnemopi");
        pending.confirm(5);
        assert_eq!(pending.shown_value(&row), "off");
    }

    #[test]
    fn a_change_that_was_not_sent_leaves_the_one_before_it() {
        let mut pending = PendingChanges::default();
        for (number, value) in [(1, "yolo"), (2, "default")] {
            let change = SettingChange {
                number,
                value: value.to_owned(),
            };
            pending.add(SettingKey::ApprovalMode, change);
        }
        pending.forget(2);
        assert_eq!(pending.value(SettingKey::ApprovalMode), Some("yolo"));
        pending.forget(1);
        assert_eq!(pending.value(SettingKey::ApprovalMode), None);
    }

    #[test]
    fn rows_are_found_by_their_name_group_and_value() {
        let rows = [
            SettingRow::editable(SettingKey::ApprovalMode, "default"),
            SettingRow::editable(SettingKey::Memory, "local"),
            SettingRow::read_only(SettingKey::DeniedTools, "3 tools"),
        ];
        let mut panel = SettingsPanel::default();
        for (text, expected) in [
            ("yolo", vec![SettingKey::ApprovalMode]),
            ("permissions", vec![SettingKey::ApprovalMode]),
            ("mem off", vec![SettingKey::Memory]),
            ("denied", vec![SettingKey::DeniedTools]),
            ("3 tools", vec![SettingKey::DeniedTools]),
            ("nothing", vec![]),
        ] {
            panel.edit_filter(|filter| {
                filter.clear();
                filter.push_str(text);
            });
            let found: Vec<SettingKey> = panel.visible(&rows).iter().map(|row| row.key).collect();
            assert_eq!(found, expected, "{text}");
        }
    }

    #[test]
    fn selected_clamps_when_visible_rows_shrink() {
        let full = [
            SettingRow::editable(SettingKey::ToolPack, "standard"),
            SettingRow::read_only(SettingKey::DeniedTools, "none"),
            SettingRow::read_only(SettingKey::RestrictedPaths, "none"),
        ];
        let mut panel = SettingsPanel::default();
        panel.edit_filter(|filter| filter.push_str("none"));
        panel.move_selection(SelectionStep::Last, &full);
        assert_eq!(panel.selected_index(), 2);

        let shrunk = [
            SettingRow::editable(SettingKey::ToolPack, "standard"),
            SettingRow::read_only(SettingKey::DeniedTools, "1: shell"),
            SettingRow::read_only(SettingKey::RestrictedPaths, "1: /etc"),
        ];
        assert_eq!(
            panel.selected(&shrunk).map(|row| row.key),
            Some(SettingKey::ToolPack)
        );
        assert_eq!(panel.selected(&[]), None);
    }
}
