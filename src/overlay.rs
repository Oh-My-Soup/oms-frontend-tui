//! Interactive panels and overlays displayed above the composer (`P0-21`, `P0-24`, `P0-25`).
//!
//! **Security Note (`R16`)**: only the keyboard and the host at startup open a panel. Updates of the
//! runtime can fill one that is open, but no update opens one. An approval prompt ALWAYS comes
//! first: while it is shown, every overlay and `HostUiRequest` dialog is hidden and gets no keys.

mod filter;
mod history_search;
mod host_ui;
mod model_picker;
mod pty_console;
mod rewind_overlay;
mod secret_prompt;
mod session_picker;
mod settings_panel;
mod thinking_selector;
mod transcript_search;
mod tree_overlay;

pub(crate) use self::settings_panel::{PendingChanges, ValueStep};
pub use self::{
    filter::FilterInput,
    history_search::HistorySearchOverlay,
    host_ui::{HostUiDialogState, request_id_of},
    model_picker::{MAX_MODEL_PICKER_ENTRIES, ModelPicker, ModelPickerEntry},
    pty_console::{MAX_PTY_SCROLLBACK_LINES, PtyConsoleOverlay, encode_key_to_pty_bytes},
    rewind_overlay::{MAX_REWIND_ENTRIES, RewindEntry, RewindOverlay},
    secret_prompt::{SecretPasteChoice, SecretPasteOverlay},
    session_picker::{SessionEntry, SessionPicker, SessionScope},
    settings_panel::{SettingChange, SettingsPanel},
    thinking_selector::{THINKING_EFFORT_OPTIONS, ThinkingSelector},
    transcript_search::{TranscriptSearchHit, TranscriptSearchOverlay},
    tree_overlay::{MAX_TREE_OVERLAY_NODES, TreeFilter, TreeNodeEntry, TreeNodeRole, TreeOverlay},
};

/// The panel that is open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Overlay {
    Sessions(SessionPicker),
    Settings(SettingsPanel),
    ModelPicker(ModelPicker),
    Thinking(ThinkingSelector),
    Tree(TreeOverlay),
    Rewind(RewindOverlay),
    HistorySearch(HistorySearchOverlay),
    TranscriptSearch(TranscriptSearchOverlay),
    PtyConsole(PtyConsoleOverlay),
    SecretPaste(SecretPasteOverlay),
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
