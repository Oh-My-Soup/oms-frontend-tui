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

/// Semantic role of a physical key while a visible [`HostUiRequest`] dialog is active.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HostUiKeyKind {
    /// Temporarily hides/shows the dialog (`Alt+H`).
    ToggleHide,
    /// Moves the selection highlight without submitting (`Up`/`Down`/`PageUp`/`PageDown`/`Home`/`End`).
    Navigate,
    /// Edits the text field of a `PromptInput` dialog.
    Input,
    /// Submits, acknowledges, or dismisses the dialog (`Enter`, `Esc`, or `Space` on `Notify`).
    Answer,
    /// Unrelated key (e.g. typing prose while `SelectOption` or `Notify` is open).
    Other,
}

/// Classify `key` against an open [`HostUiRequest`] for the answer guard.
pub(super) fn classify_host_ui_key(request: &HostUiRequest, key: KeyEvent) -> HostUiKeyKind {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    if alt && !ctrl && matches!(key.code, KeyCode::Char('h' | 'H')) {
        return HostUiKeyKind::ToggleHide;
    }
    match request {
        HostUiRequest::SelectOption { .. } => match key.code {
            KeyCode::Up
            | KeyCode::Down
            | KeyCode::PageUp
            | KeyCode::PageDown
            | KeyCode::Home
            | KeyCode::End => HostUiKeyKind::Navigate,
            KeyCode::Enter if key.modifiers.is_empty() => HostUiKeyKind::Answer,
            KeyCode::Esc => HostUiKeyKind::Answer,
            _ => HostUiKeyKind::Other,
        },
        HostUiRequest::PromptInput { .. } => match key.code {
            KeyCode::Enter if key.modifiers.is_empty() => HostUiKeyKind::Answer,
            KeyCode::Esc => HostUiKeyKind::Answer,
            KeyCode::Backspace | KeyCode::Char('\u{8}' | '\u{7f}') => HostUiKeyKind::Input,
            KeyCode::Char('u' | 'U') if ctrl && !alt => HostUiKeyKind::Input,
            KeyCode::Char(ch) if (!ctrl && !alt) || is_altgr_text(ch, key.modifiers) => {
                HostUiKeyKind::Input
            }
            _ => HostUiKeyKind::Other,
        },
        HostUiRequest::Notify { .. } => match key.code {
            KeyCode::Enter | KeyCode::Char(' ') if key.modifiers.is_empty() => {
                HostUiKeyKind::Answer
            }
            KeyCode::Esc => HostUiKeyKind::Answer,
            _ => HostUiKeyKind::Other,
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

    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);

    // `Alt+H` toggles hide/show of the active HostUiRequest dialog at any time.
    if alt && !ctrl && matches!(key.code, KeyCode::Char('h' | 'H')) {
        state.host_ui_dialog.toggle_hidden();
        return Some(KeyDispatchOutcome::None);
    }

    // When hidden via `Alt+H`, let keys flow to the transcript / composer normally.
    if state.host_ui_dialog.is_hidden() {
        return None;
    }

    match &request {
        HostUiRequest::SelectOption { options, .. } => match key.code {
            KeyCode::Up => {
                state
                    .host_ui_dialog
                    .step_option(SelectionStep::Previous, options.len());
                Some(KeyDispatchOutcome::None)
            }
            KeyCode::Down => {
                state
                    .host_ui_dialog
                    .step_option(SelectionStep::Next, options.len());
                Some(KeyDispatchOutcome::None)
            }
            KeyCode::PageUp => {
                state
                    .host_ui_dialog
                    .step_option(SelectionStep::PreviousPage, options.len());
                Some(KeyDispatchOutcome::None)
            }
            KeyCode::PageDown => {
                state
                    .host_ui_dialog
                    .step_option(SelectionStep::NextPage, options.len());
                Some(KeyDispatchOutcome::None)
            }
            KeyCode::Home => {
                state
                    .host_ui_dialog
                    .step_option(SelectionStep::First, options.len());
                Some(KeyDispatchOutcome::None)
            }
            KeyCode::End => {
                state
                    .host_ui_dialog
                    .step_option(SelectionStep::Last, options.len());
                Some(KeyDispatchOutcome::None)
            }
            KeyCode::Enter if key.modifiers.is_empty() => {
                let response = state.host_ui_dialog.build_accept_response(&request);
                state.resolve_pending_host_ui();
                Some(KeyDispatchOutcome::Action(TuiAction::HostUiResponded(
                    response,
                )))
            }
            KeyCode::Esc => {
                let response = HostUiDialogState::build_dismiss_response(&request);
                state.resolve_pending_host_ui();
                Some(KeyDispatchOutcome::Action(TuiAction::HostUiResponded(
                    response,
                )))
            }
            _ => Some(KeyDispatchOutcome::None),
        },
        HostUiRequest::PromptInput { .. } => match key.code {
            KeyCode::Enter if key.modifiers.is_empty() => {
                let response = state.host_ui_dialog.build_accept_response(&request);
                state.resolve_pending_host_ui();
                Some(KeyDispatchOutcome::Action(TuiAction::HostUiResponded(
                    response,
                )))
            }
            KeyCode::Esc => {
                let response = HostUiDialogState::build_dismiss_response(&request);
                state.resolve_pending_host_ui();
                Some(KeyDispatchOutcome::Action(TuiAction::HostUiResponded(
                    response,
                )))
            }
            KeyCode::Backspace | KeyCode::Char('\u{8}' | '\u{7f}') => {
                state.host_ui_dialog.backspace();
                Some(KeyDispatchOutcome::None)
            }
            KeyCode::Char('u' | 'U') if ctrl && !alt => {
                state.host_ui_dialog.clear_input();
                Some(KeyDispatchOutcome::None)
            }
            KeyCode::Char(ch) if (!ctrl && !alt) || is_altgr_text(ch, key.modifiers) => {
                state.host_ui_dialog.push_char(ch);
                Some(KeyDispatchOutcome::None)
            }
            _ => Some(KeyDispatchOutcome::None),
        },
        HostUiRequest::Notify { .. } => match key.code {
            KeyCode::Enter | KeyCode::Char(' ') if key.modifiers.is_empty() => {
                let response = state.host_ui_dialog.build_accept_response(&request);
                state.resolve_pending_host_ui();
                Some(KeyDispatchOutcome::Action(TuiAction::HostUiResponded(
                    response,
                )))
            }
            KeyCode::Esc => {
                let response = HostUiDialogState::build_dismiss_response(&request);
                state.resolve_pending_host_ui();
                Some(KeyDispatchOutcome::Action(TuiAction::HostUiResponded(
                    response,
                )))
            }
            _ => Some(KeyDispatchOutcome::None),
        },
    }
}
