//! Keyboard dispatch for the unified composer completion popup (`/`, `#`, `:emoji:`).

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::keys::{KeyDispatchOutcome, apply_submitted_text};
use crate::{
    app::TuiAppState,
    autocomplete::{
        ActiveCompletionPopup, AutocompleteSuggestion, CompletionPopupKind, PromptActionKind,
        SuggestionKind,
    },
    overlay::SelectionStep,
    slash::PopupEntry,
};

/// Handle a physical key while a unified completion popup is active above/below the composer.
pub(super) fn dispatch_completion_popup_key(
    state: &mut TuiAppState,
    popup: &ActiveCompletionPopup,
    key: KeyEvent,
    delegate_runtime_slash: bool,
) -> Option<KeyDispatchOutcome> {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    let entries: Vec<PopupEntry> = popup
        .items
        .iter()
        .map(AutocompleteSuggestion::to_popup_entry)
        .collect();

    match key.code {
        KeyCode::Up => {
            if popup.kind == CompletionPopupKind::Slash {
                state.step_slash_popup_entries(&entries, SelectionStep::Previous);
            } else {
                state
                    .composer
                    .popup_step_items(&entries, SelectionStep::Previous, None);
            }
            Some(KeyDispatchOutcome::None)
        }
        KeyCode::Down => {
            if popup.kind == CompletionPopupKind::Slash {
                state.step_slash_popup_entries(&entries, SelectionStep::Next);
            } else {
                state
                    .composer
                    .popup_step_items(&entries, SelectionStep::Next, None);
            }
            Some(KeyDispatchOutcome::None)
        }
        KeyCode::Tab => {
            if popup.kind == CompletionPopupKind::Slash {
                if let Some(entry) = state
                    .composer
                    .highlighted(&entries)
                    .and_then(|idx| entries.get(idx))
                {
                    state.composer.complete_draft(entry);
                }
                return Some(KeyDispatchOutcome::None);
            }
            accept_non_slash_suggestion(state, popup, &entries)
        }
        KeyCode::Esc => {
            state.composer.dismiss_popup();
            Some(KeyDispatchOutcome::None)
        }
        KeyCode::Enter if !shift && !alt => {
            if popup.kind == CompletionPopupKind::Slash {
                if let Some(resolved) = state.composer.popup_enter_accept_items(&entries) {
                    state.slash_frecency.record_usage(&resolved);
                    return Some(apply_submitted_text(
                        state,
                        resolved,
                        delegate_runtime_slash,
                    ));
                }
                return Some(KeyDispatchOutcome::None);
            }
            accept_non_slash_suggestion(state, popup, &entries)
        }
        KeyCode::Char('m' | 'M') if ctrl && !alt => {
            if popup.kind == CompletionPopupKind::Slash {
                if let Some(resolved) = state.composer.popup_enter_accept_items(&entries) {
                    state.slash_frecency.record_usage(&resolved);
                    return Some(apply_submitted_text(
                        state,
                        resolved,
                        delegate_runtime_slash,
                    ));
                }
                return Some(KeyDispatchOutcome::None);
            }
            accept_non_slash_suggestion(state, popup, &entries)
        }
        _ => None,
    }
}

fn accept_non_slash_suggestion(
    state: &mut TuiAppState,
    popup: &ActiveCompletionPopup,
    entries: &[PopupEntry],
) -> Option<KeyDispatchOutcome> {
    let idx = state.composer.highlighted(entries).unwrap_or(0);
    let suggestion = popup.items.get(idx)?;
    match &suggestion.kind {
        SuggestionKind::PromptAction(action) => match action {
            PromptActionKind::Copy => {
                state
                    .composer
                    .replace_range(suggestion.replace_start, suggestion.replace_end, "");
                let copied = state.composer.expanded_text();
                Some(KeyDispatchOutcome::Copy(copied))
            }
            PromptActionKind::Undo => {
                let _ = state
                    .composer
                    .undo_prompt_action(suggestion.replace_start, suggestion.replace_end);
                Some(KeyDispatchOutcome::None)
            }
            PromptActionKind::Start => {
                state
                    .composer
                    .replace_range(suggestion.replace_start, suggestion.replace_end, "");
                state.composer.move_doc_start();
                Some(KeyDispatchOutcome::None)
            }
            PromptActionKind::End => {
                state
                    .composer
                    .replace_range(suggestion.replace_start, suggestion.replace_end, "");
                state.composer.move_doc_end();
                Some(KeyDispatchOutcome::None)
            }
            PromptActionKind::Reference { .. } => {
                state.composer.replace_range(
                    suggestion.replace_start,
                    suggestion.replace_end,
                    &suggestion.completion,
                );
                Some(KeyDispatchOutcome::None)
            }
        },
        SuggestionKind::Emoji { .. } | SuggestionKind::Slash => {
            state.composer.replace_range(
                suggestion.replace_start,
                suggestion.replace_end,
                &suggestion.completion,
            );
            Some(KeyDispatchOutcome::None)
        }
    }
}
