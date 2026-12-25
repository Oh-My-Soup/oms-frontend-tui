//! R16-isolated keyboard handler for non-security `oms_contracts::HostUiRequest` (`ask`) dialogs.
//!
//! **CRITICAL SECURITY INVARIANT (`R16`)**:
//! This module NEVER accesses `ApprovalModalState`, `ApprovalChoice`, or `TrustedApprovalDriver`.
//! Every response produced here is strictly an ordinary [`oms_contracts::HostUiResponse`] emitted
//! via [`crate::actions::TuiAction::HostUiResponded`].

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use oms_contracts::HostUiRequest;

use super::keys::{KeyDispatchOutcome, is_altgr_text};
use crate::{
    actions::TuiAction,
    app::TuiAppState,
    overlay::{HostUiDialogState, SelectionStep},
};

/// Guard category of a classified [`HostUiKey`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HostUiKeyKind {
    /// Temporarily hides/shows the dialog (`Alt+H`).
    ToggleHide,
    /// Navigates options or scrolls dialog text without submitting.
    Navigate,
    /// Edits the text field of a `PromptInput` dialog.
    Input,
    /// Submits, acknowledges, or dismisses the dialog (`Enter`, `Esc`, or `Space` on `Notify`).
    Answer,
}

/// Exact semantic action of a physical key while a [`HostUiRequest`] dialog is active.
///
/// Single source of truth shared by both the answer guard (`session_guard.rs`) and key
/// dispatch (`dispatch_host_ui_key`) so no answer key can ever bypass the guard (`CS-85`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HostUiKey {
    ToggleHide,
    StepOption(SelectionStep),
    ScrollUpLines(usize),
    ScrollDownLines(usize),
    ScrollPageUp,
    ScrollPageDown,
    ScrollTop,
    ScrollBottom,
    Type(char),
    Backspace,
    ClearInput,
    Accept,
    Dismiss,
}

impl HostUiKey {
    /// Guard classification derived directly from the semantic key meaning.
    pub(super) const fn kind(self) -> HostUiKeyKind {
        match self {
            Self::ToggleHide => HostUiKeyKind::ToggleHide,
            Self::StepOption(_)
            | Self::ScrollUpLines(_)
            | Self::ScrollDownLines(_)
            | Self::ScrollPageUp
            | Self::ScrollPageDown
            | Self::ScrollTop
            | Self::ScrollBottom => HostUiKeyKind::Navigate,
            Self::Type(_) | Self::Backspace | Self::ClearInput => HostUiKeyKind::Input,
            Self::Accept | Self::Dismiss => HostUiKeyKind::Answer,
        }
    }
}

/// Classify `key` against an open [`HostUiRequest`]. Returns `None` if the dialog has no action
/// for `key`.
pub(super) fn host_ui_key(request: &HostUiRequest, key: KeyEvent) -> Option<HostUiKey> {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    if alt && !ctrl && matches!(key.code, KeyCode::Char('h' | 'H')) {
        return Some(HostUiKey::ToggleHide);
    }
    match request {
        HostUiRequest::SelectOption { .. } => match key.code {
            KeyCode::Up => Some(HostUiKey::StepOption(SelectionStep::Previous)),
            KeyCode::Down => Some(HostUiKey::StepOption(SelectionStep::Next)),
            KeyCode::Home => Some(HostUiKey::StepOption(SelectionStep::First)),
            KeyCode::End => Some(HostUiKey::StepOption(SelectionStep::Last)),
            KeyCode::PageUp => Some(HostUiKey::ScrollPageUp),
            KeyCode::PageDown => Some(HostUiKey::ScrollPageDown),
            KeyCode::Enter if key.modifiers.is_empty() => Some(HostUiKey::Accept),
            KeyCode::Esc => Some(HostUiKey::Dismiss),
            _ => None,
        },
        HostUiRequest::PromptInput { .. } => match key.code {
            KeyCode::Enter if key.modifiers.is_empty() => Some(HostUiKey::Accept),
            KeyCode::Esc => Some(HostUiKey::Dismiss),
            KeyCode::PageUp => Some(HostUiKey::ScrollPageUp),
            KeyCode::PageDown => Some(HostUiKey::ScrollPageDown),
            KeyCode::Up => Some(HostUiKey::ScrollUpLines(1)),
            KeyCode::Down => Some(HostUiKey::ScrollDownLines(1)),
            KeyCode::Home => Some(HostUiKey::ScrollTop),
            KeyCode::End => Some(HostUiKey::ScrollBottom),
            KeyCode::Backspace | KeyCode::Char('\u{8}' | '\u{7f}') => Some(HostUiKey::Backspace),
            KeyCode::Char('u' | 'U') if ctrl && !alt => Some(HostUiKey::ClearInput),
            KeyCode::Char(ch) if (!ctrl && !alt) || is_altgr_text(ch, key.modifiers) => {
                Some(HostUiKey::Type(ch))
            }
            _ => None,
        },
        HostUiRequest::Notify { .. } => match key.code {
            KeyCode::Enter | KeyCode::Char(' ') if key.modifiers.is_empty() => {
                Some(HostUiKey::Accept)
            }
            KeyCode::Esc => Some(HostUiKey::Dismiss),
            KeyCode::PageUp => Some(HostUiKey::ScrollPageUp),
            KeyCode::PageDown => Some(HostUiKey::ScrollPageDown),
            KeyCode::Up => Some(HostUiKey::ScrollUpLines(1)),
            KeyCode::Down => Some(HostUiKey::ScrollDownLines(1)),
            KeyCode::Home => Some(HostUiKey::ScrollTop),
            KeyCode::End => Some(HostUiKey::ScrollBottom),
            _ => None,
        },
    }
}

/// Handle a key event for an active `dock.pending_host_ui` dialog.
///
/// Returns `Some(outcome)` when the dialog consumed the key, or `None` when no `HostUiRequest`
/// is active (or it is hidden via `Alt+H` and the key is not `Alt+H`).
pub(super) fn dispatch_host_ui_key(
    state: &mut TuiAppState,
    key: KeyEvent,
) -> Option<KeyDispatchOutcome> {
    let request = state.dock.pending_host_ui.clone()?;
    state.host_ui_dialog.sync_with_request(&request);

    let meaning = host_ui_key(&request, key);

    // `Alt+H` toggles hide/show of the active HostUiRequest dialog at any time.
    if meaning == Some(HostUiKey::ToggleHide) {
        state.host_ui_dialog.toggle_hidden();
        return Some(KeyDispatchOutcome::None);
    }

    // When hidden via `Alt+H`, let keys flow to the transcript / composer normally.
    if state.host_ui_dialog.is_hidden() {
        return None;
    }

    let Some(action) = meaning else {
        return Some(KeyDispatchOutcome::None);
    };

    match action {
        HostUiKey::ToggleHide => Some(KeyDispatchOutcome::None),
        HostUiKey::StepOption(step) => {
            if let HostUiRequest::SelectOption { options, .. } = &request {
                state.host_ui_dialog.step_option(step, options.len());
            }
            Some(KeyDispatchOutcome::None)
        }
        HostUiKey::ScrollUpLines(rows) => {
            state.host_ui_scroll_up(rows);
            Some(KeyDispatchOutcome::None)
        }
        HostUiKey::ScrollDownLines(rows) => {
            state.host_ui_scroll_down(rows);
            Some(KeyDispatchOutcome::None)
        }
        HostUiKey::ScrollPageUp => {
            if state.host_ui_can_scroll() {
                state.host_ui_page_up();
            } else if let HostUiRequest::SelectOption { options, .. } = &request {
                state
                    .host_ui_dialog
                    .step_option(SelectionStep::PreviousPage, options.len());
            }
            Some(KeyDispatchOutcome::None)
        }
        HostUiKey::ScrollPageDown => {
            if state.host_ui_can_scroll() {
                state.host_ui_page_down();
            } else if let HostUiRequest::SelectOption { options, .. } = &request {
                state
                    .host_ui_dialog
                    .step_option(SelectionStep::NextPage, options.len());
            }
            Some(KeyDispatchOutcome::None)
        }
        HostUiKey::ScrollTop => {
            state.host_ui_scroll_top();
            Some(KeyDispatchOutcome::None)
        }
        HostUiKey::ScrollBottom => {
            state.host_ui_scroll_bottom();
            Some(KeyDispatchOutcome::None)
        }
        HostUiKey::Type(ch) => {
            state.host_ui_dialog.push_char(ch);
            Some(KeyDispatchOutcome::None)
        }
        HostUiKey::Backspace => {
            state.host_ui_dialog.backspace();
            Some(KeyDispatchOutcome::None)
        }
        HostUiKey::ClearInput => {
            state.host_ui_dialog.clear_input();
            Some(KeyDispatchOutcome::None)
        }
        HostUiKey::Accept => {
            let response = state.host_ui_dialog.build_accept_response(&request);
            state.resolve_pending_host_ui();
            Some(KeyDispatchOutcome::Action(TuiAction::HostUiResponded(
                response,
            )))
        }
        HostUiKey::Dismiss => {
            let response = HostUiDialogState::build_dismiss_response(&request);
            state.resolve_pending_host_ui();
            Some(KeyDispatchOutcome::Action(TuiAction::HostUiResponded(
                response,
            )))
        }
    }
}
