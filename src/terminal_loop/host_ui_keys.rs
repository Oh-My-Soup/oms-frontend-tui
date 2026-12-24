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
        HostUiRequest::SelectOption { options, .. } => {
            if state.host_ui_dialog.is_editing_note() {
                return Some(dispatch_text_edit_key(
                    &mut state.host_ui_dialog,
                    key,
                    options.len(),
                ));
            }
            match key.code {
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
                KeyCode::Char(' ') if !ctrl && !alt => {
                    state.host_ui_dialog.toggle_current_option(options.len());
                    Some(KeyDispatchOutcome::None)
                }
                KeyCode::Char('n' | 'N') if !ctrl && !alt => {
                    state.host_ui_dialog.begin_option_note(options.len());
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
            }
        }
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

fn dispatch_text_edit_key(
    dialog: &mut HostUiDialogState,
    key: KeyEvent,
    option_count: usize,
) -> KeyDispatchOutcome {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    match key.code {
        KeyCode::Enter if key.modifiers.is_empty() => {
            dialog.commit_option_note(option_count);
        }
        KeyCode::Esc => {
            dialog.cancel_option_note();
        }
        KeyCode::Backspace | KeyCode::Char('\u{8}' | '\u{7f}') => {
            dialog.backspace();
        }
        KeyCode::Char('u' | 'U') if ctrl && !alt => {
            dialog.clear_input();
        }
        KeyCode::Char(ch) if (!ctrl && !alt) || is_altgr_text(ch, key.modifiers) => {
            dialog.push_char(ch);
        }
        _ => {}
    }
    KeyDispatchOutcome::None
}
