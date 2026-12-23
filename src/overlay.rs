//! The panels that a key opens above the composer: the session picker and the settings.
//!
//! **Security Note (`R16`)**: only the keyboard and the host at startup open a panel. Updates of the
//! runtime can fill one that is open, but no update opens one. An approval prompt always comes
//! first: while it is shown, the panel is hidden and gets no keys.

mod filter;
mod session_picker;
mod settings_panel;

pub(crate) use self::settings_panel::{PendingChanges, ValueStep};
pub use self::{
    filter::FilterInput,
    session_picker::{SessionEntry, SessionPicker},
    settings_panel::{SettingChange, SettingsPanel},
};

/// The panel that is open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Overlay {
    Sessions(SessionPicker),
    Settings(SettingsPanel),
}

/// A step of the selection in a list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionStep {
    Previous,
    Next,
    PreviousPage,
    NextPage,
    First,
    Last,
}

/// Rows that `Page Up` and `Page Down` skip.
const PAGE_ROWS: usize = 8;

impl SelectionStep {
    /// The new position in a list with `len` entries. Single steps go around at the ends.
    pub(crate) fn apply(self, selected: usize, len: usize) -> usize {
        let last = len.saturating_sub(1);
        let selected = selected.min(last);
        match self {
            Self::Previous => selected.checked_sub(1).unwrap_or(last),
            Self::Next if selected == last => 0,
            Self::Next => selected + 1,
            Self::PreviousPage => selected.saturating_sub(PAGE_ROWS),
            Self::NextPage => selected.saturating_add(PAGE_ROWS).min(last),
            Self::First => 0,
            Self::Last => last,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_selection_stays_in_the_list() {
        for (step, selected, len, expected) in [
            (SelectionStep::Previous, 0, 3, 2),
            (SelectionStep::Previous, 9, 3, 1),
            (SelectionStep::Next, 2, 3, 0),
            (SelectionStep::Next, 0, 3, 1),
            (SelectionStep::PreviousPage, 3, 20, 0),
            (SelectionStep::NextPage, 15, 20, 19),
            (SelectionStep::Last, 0, 3, 2),
            (SelectionStep::First, 2, 3, 0),
            (SelectionStep::Next, 0, 0, 0),
            (SelectionStep::Previous, 0, 0, 0),
        ] {
            assert_eq!(
                step.apply(selected, len),
                expected,
                "{step:?} at {selected}"
            );
        }
    }
}
