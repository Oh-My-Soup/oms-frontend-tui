//! Interactive panels and overlays displayed above the composer.
//!
//! **Security Note (`R16`)**: only the keyboard and the host at startup open a panel. Updates of the
//! runtime can fill one that is open, but no update opens one. An approval prompt ALWAYS comes
//! first: while it is shown, every overlay and `HostUiRequest` dialog is hidden and gets no keys.

mod branch_graph;
mod btw_panel;
mod context_overlay;
mod copy_extractor;
mod filter;
mod history_search;
mod host_ui;
mod hotkeys;
mod link_browser;
mod model_picker;
mod pty_console;
mod rewind_overlay;
mod secret_prompt;
mod session_picker;
mod settings_panel;
mod setup_wizard;
mod thinking_selector;
mod transcript_search;
mod tree_overlay;

pub use self::{
    branch_graph::{BranchGraphNode, BranchGraphOverlay, BranchGraphRow, MAX_BRANCH_GRAPH_NODES},
    btw_panel::{BtwPanelOverlay, BtwStatus, MAX_BTW_ANSWER_BYTES},
    context_overlay::{
        ContextBreakdownCategory, ContextOverlay, ContextOverlayTab, MAX_CONTEXT_CATEGORIES,
        MAX_SUBAGENT_TREE_NODES, SubagentTreeNode,
    },
    copy_extractor::{CopyExtractKind, CopyExtractorOverlay, ExtractedCopyItem, MAX_COPY_ITEMS},
    filter::FilterInput,
    history_search::HistorySearchOverlay,
    host_ui::{HostUiDialogState, request_id_of},
    hotkeys::HotkeysOverlay,
    link_browser::{ExtractedLink, LinkBrowserOverlay, MAX_LINK_BROWSER_ITEMS},
    model_picker::{MAX_MODEL_PICKER_ENTRIES, ModelPicker, ModelPickerEntry},
    pty_console::{MAX_PTY_SCROLLBACK_LINES, PtyConsoleOverlay, encode_key_to_pty_bytes},
    rewind_overlay::{MAX_REWIND_ENTRIES, RewindEntry, RewindOverlay},
    secret_prompt::{SecretPasteChoice, SecretPasteOverlay},
    session_picker::{SessionEntry, SessionPicker, SessionScope},
    settings_panel::{SettingChange, SettingsPanel},
    setup_wizard::{
        KeybindingProfile, SetupAuthMethod, SetupWizardResult, SetupWizardScene, SetupWizardState,
    },
    thinking_selector::{THINKING_EFFORT_OPTIONS, ThinkingSelector},
    transcript_search::{
        MAX_TRANSCRIPT_SEARCH_MATCHES, TranscriptMatchSpan, TranscriptSearchHit,
        TranscriptSearchOverlay,
    },
    tree_overlay::{MAX_TREE_OVERLAY_NODES, TreeFilter, TreeNodeEntry, TreeNodeRole, TreeOverlay},
};
pub(crate) use self::{
    link_browser::is_safe_link_url,
    settings_panel::{PendingChanges, ValueStep},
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
    Hotkeys(HotkeysOverlay),
    Context(ContextOverlay),
    BranchGraph(BranchGraphOverlay),
    Btw(BtwPanelOverlay),
    CopyExtractor(CopyExtractorOverlay),
    LinkBrowser(LinkBrowserOverlay),
    SetupWizard(SetupWizardState),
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
