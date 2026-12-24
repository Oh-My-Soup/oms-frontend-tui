//! Keyboard dispatch for the unified composer completion popup (`/`, `/skill:`, `@`, `#`, `:emoji:`).

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::keys::{KeyDispatchOutcome, apply_submitted_text};
use crate::{
    app::TuiAppState,
    autocomplete::{
        ActiveCompletionPopup, AutocompleteSuggestion, CompletionPopupKind, PromptActionKind,
        SuggestionKind,
    },
    composer::AtomKind,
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
            if let CompletionPopupKind::Mention { active_scope } = popup.kind {
                // On bare `@`, Tab cycles populated mention scopes (skipping empty scopes); with a
                // typed query, Tab accepts the highlighted selection.
                let bare_at = popup
                    .items
                    .first()
                    .is_some_and(|item| item.replace_end.saturating_sub(item.replace_start) <= 1);
                if bare_at {
                    state.mention_scope_lock = state
                        .autocomplete
                        .mentions
                        .next_non_empty_scope(active_scope);
                    return Some(KeyDispatchOutcome::None);
                }
            }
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
            state.mention_scope_lock = None;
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
    state.mention_scope_lock = None;
    match &suggestion.kind {
        SuggestionKind::Mention { scope, target } => {
            let label = scope.format_token(target);
            state
                .composer
                .replace_range(suggestion.replace_start, suggestion.replace_end, "");
            state.composer.insert_atom(
                label,
                AtomKind::Mention {
                    scope: scope.label().to_owned(),
                    target: target.clone(),
                },
            );
            state.composer.insert_char(' ');
            Some(KeyDispatchOutcome::None)
        }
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
        SuggestionKind::Skill { .. } | SuggestionKind::Emoji { .. } | SuggestionKind::Slash => {
            state.composer.replace_range(
                suggestion.replace_start,
                suggestion.replace_end,
                &suggestion.completion,
            );
            Some(KeyDispatchOutcome::None)
        }
    }
}
