//! Translation of physical keys into state changes and requests (`P0-21`, `P0-23`).

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use oms_contracts::{ExecutionContextScope, RunId};

use super::{host_ui_keys::dispatch_host_ui_key, overlay_keys::dispatch_overlay_key};
use crate::{
    actions::{ComposerSubmission, TuiAction, parse_composer_submission},
    app::{ApprovalModalSelection, NoticeLevel, SlashCommandEffect, TuiAppState},
    approval::ApprovalChoice,
    autocomplete::{
        ActiveCompletionPopup, AutocompleteSuggestion, CompletionPopupKind, MentionScopeId,
        PromptActionKind, SuggestionKind, try_inline_emoji_replace,
    },
    composer::{AtomKind, CharJumpDirection},
    overlay::{SelectionStep, SettingChange},
    settings::SettingKey,
    slash::{PopupEntry, find_slash_command},
};

/// Maximum interval (ms) between two idle `Esc` presses to trigger `/rewind`.
const DOUBLE_ESC_REWIND_WINDOW_MS: u64 = 500;

/// Action produced by translating a physical terminal [`KeyEvent`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyDispatchOutcome {
    /// State updated locally; redraw frame.
    None,
    /// User submitted a prompt string (`PromptSubmit(String)`).
    PromptSubmit(String),
    /// User invoked a slash command delegated to the live runtime worker.
    RuntimeCommand(String),
    /// Typed TUI action (inline `!`/`$` execution, shorthand `.`/`->`, overlay actions, etc.).
    Action(TuiAction),
    /// Operator answered the active approval dialog from the physical keyboard (`R16`).
    TrustedApproval {
        approval_id: String,
        choice: ApprovalChoice,
    },
    /// Operator pressed `Esc` to cancel this run.
    CancelTurn(RunId),
    /// Operator chose another value for a setting. One of the interface itself is applied already,
    /// and the host only saves it.
    ChangeSetting {
        key: SettingKey,
        change: SettingChange,
    },
    /// Operator wants this text in the clipboard.
    Copy(String),
    /// Operator requested session exit (`Ctrl+C` on empty draft, `Ctrl+D` on empty draft,
    /// `Ctrl+Q`, or `/quit`).
    Quit,
}

/// Whether `key` is a global interrupt/quit chord (`Ctrl+C` or `Ctrl+Q`).
pub(super) fn ends_session(key: KeyEvent) -> bool {
    key.modifiers.contains(KeyModifiers::CONTROL)
        && matches!(key.code, KeyCode::Char('c' | 'C' | 'q' | 'Q'))
}

/// What a key means in an approval prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PromptKey {
    SelectPrevious,
    SelectNext,
    PageUp,
    PageDown,
    ApproveOnce,
    ApproveForScope,
    Deny,
    /// Answer with the selected choice.
    Accept,
}

impl PromptKey {
    pub(super) const fn is_answer(self) -> bool {
        matches!(
            self,
            Self::ApproveOnce | Self::ApproveForScope | Self::Deny | Self::Accept
        )
    }
}

/// What `key` means in an approval prompt. `None` if the prompt has no use for it.
///
/// Somebody with a draft may be about to type on, so of the letters only `n` works then.
pub(super) fn prompt_key(key: KeyEvent, has_draft: bool) -> Option<PromptKey> {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    Some(match key.code {
        KeyCode::Up if !ctrl => PromptKey::SelectPrevious,
        KeyCode::Down if !ctrl => PromptKey::SelectNext,
        KeyCode::Char('k') if !ctrl && !alt && !has_draft => PromptKey::SelectPrevious,
        KeyCode::Char('j') if !ctrl && !alt && !has_draft => PromptKey::SelectNext,
        KeyCode::PageUp => PromptKey::PageUp,
        KeyCode::PageDown => PromptKey::PageDown,
        // With `Alt` or `Ctrl` it is no answer: terminals report control characters like that.
        KeyCode::Char('y' | 'Y') if !ctrl && !alt && !has_draft => PromptKey::ApproveOnce,
        KeyCode::Char('s' | 'S') if !ctrl && !alt && !has_draft => PromptKey::ApproveForScope,
        KeyCode::Char('n' | 'N') if !ctrl && !alt => PromptKey::Deny,
        KeyCode::Esc => PromptKey::Deny,
        // Modified `Enter` inserts a new line or comes from `Esc` before `Enter`.
        KeyCode::Enter if key.modifiers.is_empty() => PromptKey::Accept,
        KeyCode::Char('m' | 'M') if ctrl && !alt => PromptKey::Accept,
        _ => return None,
    })
}

/// Whether a key with this code moves in an approval prompt and is never part of typed text.
pub(super) const fn is_navigation(code: KeyCode) -> bool {
    matches!(
        code,
        KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown
    )
}

/// Whether the terminal reports `AltGr` as `Ctrl` and `Alt` together.
const ALTGR_IS_CTRL_ALT: bool = cfg!(windows);

/// Translate a physical [`KeyEvent`] into [`TuiAppState`] mutations and [`KeyDispatchOutcome`]s.
pub fn dispatch_terminal_key(state: &mut TuiAppState, key: KeyEvent) -> KeyDispatchOutcome {
    dispatch_terminal_key_inner(state, key, false)
}

pub(super) fn dispatch_terminal_key_inner(
    state: &mut TuiAppState,
    key: KeyEvent,
    delegate_runtime_slash: bool,
) -> KeyDispatchOutcome {
    if key.kind == KeyEventKind::Release {
        return KeyDispatchOutcome::None;
    }

    state.enable_oh_my_soup();

    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);

    if key.code != KeyCode::Esc {
        state.last_idle_esc_ms = None;
    }

    // 1. Global exit / draft-clear (`Ctrl+Q`, `Ctrl+C`), suspend (`Ctrl+Z`), and expand toggles
    if ctrl && matches!(key.code, KeyCode::Char('q' | 'Q')) {
        return KeyDispatchOutcome::Quit;
    }
    if ctrl && matches!(key.code, KeyCode::Char('c' | 'C')) {
        return handle_ctrl_c(state);
    }
    if ctrl && shift && !alt && matches!(key.code, KeyCode::Char('o' | 'O')) {
        let visibility = state.cycle_tool_visibility();
        return KeyDispatchOutcome::Action(TuiAction::CycleToolVisibility { visibility });
    }
    if ctrl && !alt && matches!(key.code, KeyCode::Char('o' | 'O')) {
        state.toggle_expanded();
        return KeyDispatchOutcome::None;
    }

    // 2. Active Dock Approval Dialog intercepts physical keyboard input (`R16`)
    if let Some(modal) = state.approval_modal.clone() {
        return dispatch_approval_key(state, modal, key);
    }

    // 3. The open panel takes every key that is left, so it never competes with an approval.
    if let Some(outcome) = dispatch_overlay_key(state, key) {
        return outcome;
    }

    // 3b. Active non-security HostUiRequest (`ask` dialog) cleanly isolated from R16 approval!
    if let Some(outcome) = dispatch_host_ui_key(state, key) {
        return outcome;
    }

    // 3c. Restore a minimized PTY console overlay (`F12` or `Alt+B`).
    if key.code == KeyCode::F(12) || (alt && !ctrl && matches!(key.code, KeyCode::Char('b' | 'B')))
    {
        if let Some(crate::overlay::Overlay::PtyConsole(pty)) = state.overlay_mut() {
            if pty.is_minimized() {
                pty.set_minimized(false);
                return KeyDispatchOutcome::None;
            }
        }
    }

    // 4. Armed `Ctrl+]` character jump consumes the next printable char (or `Esc` cancels it).
    if state.composer.pending_char_jump().is_some() {
        match key.code {
            KeyCode::Esc => {
                state.composer.cancel_char_jump();
                return KeyDispatchOutcome::None;
            }
            KeyCode::Char(ch) if !ctrl && !alt && !ch.is_control() => {
                state.composer.apply_char_jump(ch);
                return KeyDispatchOutcome::None;
            }
            _ => {
                state.composer.cancel_char_jump();
            }
        }
    }

    // 5. Global view, effort, hub, redraw, retry & scrolling shortcuts (`P0-21`)
    if let Some(outcome) = dispatch_global_shortcut(state, key, delegate_runtime_slash) {
        return outcome;
    }

    // 6. Active unified completion popup (`/`, `/skill:`, `@` mentions, `#` actions/refs, `:emoji:`)
    if let Some(popup) = state.active_completion_popup() {
        if let Some(outcome) =
            dispatch_completion_popup_key(state, &popup, key, delegate_runtime_slash)
        {
            return outcome;
        }
    }

    // 7. Multi-line Composer editing, readline, kill ring, undo/redo & submission
    dispatch_composer_key(state, key, delegate_runtime_slash)
}

fn handle_ctrl_c(state: &mut TuiAppState) -> KeyDispatchOutcome {
    // While an approval modal is open, `Ctrl+C` exits immediately without altering the draft.
    if state.approval_modal.is_some() {
        return KeyDispatchOutcome::Quit;
    }
    // First `Ctrl+C` with a non-empty draft clears the draft instead of exiting (`P0-21`).
    if !state.composer.is_empty() {
        state.composer.clear();
        state.ctrl_c_cancel_sent = false;
        return KeyDispatchOutcome::None;
    }
    // Second `Ctrl+C` (or first on an empty draft): cancel active turn if running & not yet
    // cancelling, otherwise exit the session cleanly.
    if !state.ctrl_c_cancel_sent {
        if let Some(run_id) = state.run_cancelled_by_esc() {
            state.ctrl_c_cancel_sent = true;
            "Cancelling".clone_into(&mut state.dock.status_label);
            return KeyDispatchOutcome::CancelTurn(run_id);
        }
    }
    KeyDispatchOutcome::Quit
}

fn dispatch_approval_key(
    state: &mut TuiAppState,
    modal: crate::app::ApprovalModalState,
    key: KeyEvent,
) -> KeyDispatchOutcome {
    let Some(meaning) = prompt_key(key, !state.composer.is_empty()) else {
        return KeyDispatchOutcome::None;
    };
    let scope = ExecutionContextScope::Session {
        session_id: modal.request.binding.session_id,
        branch_id: modal.request.binding.branch_id,
    };
    let choice = match meaning {
        PromptKey::SelectPrevious => {
            state.approval_select_prev();
            return KeyDispatchOutcome::None;
        }
        PromptKey::SelectNext => {
            state.approval_select_next();
            return KeyDispatchOutcome::None;
        }
        PromptKey::PageUp => {
            state.approval_page_up();
            return KeyDispatchOutcome::None;
        }
        PromptKey::PageDown => {
            state.approval_page_down();
            return KeyDispatchOutcome::None;
        }
        PromptKey::ApproveOnce => ApprovalChoice::ApproveOnce,
        PromptKey::ApproveForScope => ApprovalChoice::ApproveForScope { scope },
        PromptKey::Deny => ApprovalChoice::Deny {
            reason: "operator denied in interactive TUI".to_owned(),
            hard_denial: false,
        },
        PromptKey::Accept => match modal.selected {
            ApprovalModalSelection::ApproveOnce => ApprovalChoice::ApproveOnce,
            ApprovalModalSelection::ApproveForScope => ApprovalChoice::ApproveForScope { scope },
            ApprovalModalSelection::Deny => ApprovalChoice::Deny {
                reason: "operator selected Deny in interactive TUI".to_owned(),
                hard_denial: false,
            },
        },
    };
    state.clear_approval_modal();
    KeyDispatchOutcome::TrustedApproval {
        approval_id: modal.request.approval_id,
        choice,
    }
}

fn dispatch_global_shortcut(
    state: &mut TuiAppState,
    key: KeyEvent,
    delegate_runtime_slash: bool,
) -> Option<KeyDispatchOutcome> {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);

    if key.code == KeyCode::BackTab {
        let next = state.chrome.thinking_effort.cycle_next();
        if delegate_runtime_slash {
            return Some(KeyDispatchOutcome::RuntimeCommand(format!(
                "/model {}",
                next.as_str()
            )));
        }
        state.chrome.thinking_effort = next;
        return Some(KeyDispatchOutcome::None);
    }
    if key.code == KeyCode::PageUp {
        state.scroll_up(if alt { 16 } else { 8 });
        return Some(KeyDispatchOutcome::None);
    }
    if key.code == KeyCode::PageDown {
        state.scroll_down(if alt { 16 } else { 8 });
        return Some(KeyDispatchOutcome::None);
    }
    if key.code == KeyCode::F(5) || (alt && !ctrl && matches!(key.code, KeyCode::Char('r' | 'R'))) {
        return Some(KeyDispatchOutcome::Action(TuiAction::RetryLastTurn));
    }
    if ctrl && !alt && matches!(key.code, KeyCode::Char('z' | 'Z')) {
        return Some(KeyDispatchOutcome::Action(TuiAction::Suspend));
    }
    if ctrl && !alt && !shift && matches!(key.code, KeyCode::Char('t' | 'T')) {
        let visible = state.toggle_thinking();
        return Some(KeyDispatchOutcome::Action(TuiAction::ToggleThinking {
            visible,
        }));
    }
    if ctrl && !alt && matches!(key.code, KeyCode::Char('g' | 'G')) {
        return Some(KeyDispatchOutcome::Action(TuiAction::OpenExternalEditor {
            draft: state.composer.expanded_text(),
        }));
    }
    if ctrl && shift && !alt && matches!(key.code, KeyCode::Char('v' | 'V')) {
        state.composer.arm_raw_paste();
        return Some(KeyDispatchOutcome::None);
    }
    if alt && !ctrl && matches!(key.code, KeyCode::Char('l' | 'L')) {
        state.invalidate_render_cache();
        return Some(KeyDispatchOutcome::Action(TuiAction::RedrawScreen));
    }
    if alt && !ctrl && matches!(key.code, KeyCode::Char('o' | 'O')) {
        let enabled = state.toggle_link_hints();
        return Some(KeyDispatchOutcome::Action(TuiAction::ToggleLinkHints {
            enabled,
        }));
    }
    if alt && !ctrl && matches!(key.code, KeyCode::Char('/')) {
        state.open_transcript_search();
        return Some(KeyDispatchOutcome::Action(TuiAction::OpenTranscriptSearch));
    }
    if ctrl && !alt && !shift && matches!(key.code, KeyCode::Char('r' | 'R')) {
        state.open_history_search();
        return Some(KeyDispatchOutcome::None);
    }
    if (alt && !ctrl && matches!(key.code, KeyCode::Char('a' | 'A')))
        || (ctrl && !alt && matches!(key.code, KeyCode::Char('s' | 'S')))
    {
        state.open_model_picker(false);
        return Some(KeyDispatchOutcome::Action(TuiAction::OpenAgentHub));
    }
    if alt && !ctrl && matches!(key.code, KeyCode::Char('p' | 'P')) {
        state.open_model_picker(false);
        return Some(KeyDispatchOutcome::Action(TuiAction::OpenModelPicker {
            persistent: false,
        }));
    }
    if alt && !ctrl && matches!(key.code, KeyCode::Char('m' | 'M')) {
        state.open_model_picker(true);
        return Some(KeyDispatchOutcome::Action(TuiAction::OpenModelPicker {
            persistent: true,
        }));
    }
    None
}

fn dispatch_completion_popup_key(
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
                // On bare `@`, Tab cycles mention scopes; with typed query, Tab accepts selection.
                let bare_at = popup
                    .items
                    .first()
                    .is_some_and(|item| item.replace_end.saturating_sub(item.replace_start) <= 1);
                if bare_at {
                    let next_scope =
                        active_scope.map_or(MentionScopeId::Files, MentionScopeId::next);
                    state.mention_scope_lock = Some(next_scope);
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
                state
                    .composer
                    .replace_range(suggestion.replace_start, suggestion.replace_end, "");
                // Undo twice: once to revert stripping `#undo`, once to undo the edit before typing it.
                let _ = state.composer.undo();
                let _ = state.composer.undo();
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

fn dispatch_composer_key(
    state: &mut TuiAppState,
    key: KeyEvent,
    delegate_runtime_slash: bool,
) -> KeyDispatchOutcome {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);

    match key.code {
        KeyCode::Enter if shift || alt => {
            state.composer.insert_newline();
            KeyDispatchOutcome::None
        }
        KeyCode::Enter => submit_composer(state, delegate_runtime_slash),
        KeyCode::Backspace if ctrl || alt => {
            state.composer.delete_word_backward();
            KeyDispatchOutcome::None
        }
        KeyCode::Backspace | KeyCode::Char('\u{8}' | '\u{7f}') => {
            state.composer.backspace();
            KeyDispatchOutcome::None
        }
        KeyCode::Delete if ctrl || alt => {
            state.composer.delete_word_forward();
            KeyDispatchOutcome::None
        }
        KeyCode::Delete => {
            state.composer.delete_char();
            KeyDispatchOutcome::None
        }
        KeyCode::Char('h' | 'H') if ctrl && !alt => {
            state.composer.backspace();
            KeyDispatchOutcome::None
        }
        KeyCode::Char('w' | 'W') if ctrl && !alt => {
            state.composer.delete_word_backward();
            KeyDispatchOutcome::None
        }
        KeyCode::Char('k' | 'K') if ctrl && !alt => {
            state.composer.kill_to_end();
            KeyDispatchOutcome::None
        }
        KeyCode::Char('u' | 'U') if ctrl && !alt => {
            state.composer.kill_to_line_start();
            KeyDispatchOutcome::None
        }
        KeyCode::Char('y' | 'Y') if ctrl && !alt => {
            state.composer.yank();
            KeyDispatchOutcome::None
        }
        KeyCode::Char('y' | 'Y') if alt && !ctrl => {
            state.composer.yank_pop();
            KeyDispatchOutcome::None
        }
        KeyCode::Char('-' | '_' | '\u{1f}') if ctrl && !alt => {
            state.composer.undo();
            KeyDispatchOutcome::None
        }
        KeyCode::Char('^' | '6' | '\u{1e}') if ctrl && !alt => {
            state.composer.redo();
            KeyDispatchOutcome::None
        }
        KeyCode::Char(']') if ctrl => {
            let dir = if alt {
                CharJumpDirection::Backward
            } else {
                CharJumpDirection::Forward
            };
            state.composer.arm_char_jump(dir);
            KeyDispatchOutcome::None
        }
        KeyCode::Char('j' | 'J') if ctrl && !alt => {
            state.composer.insert_newline();
            KeyDispatchOutcome::None
        }
        KeyCode::Char('m' | 'M') if ctrl && !alt => submit_composer(state, delegate_runtime_slash),
        KeyCode::Char('d' | 'D') if ctrl && !alt => {
            if state.composer.is_empty() {
                KeyDispatchOutcome::Quit
            } else {
                state.composer.delete_char();
                KeyDispatchOutcome::None
            }
        }
        KeyCode::Char('d' | 'D') if alt && !ctrl => {
            state.composer.delete_word_forward();
            KeyDispatchOutcome::None
        }
        KeyCode::Char('b' | 'B') if alt && !ctrl => {
            state.composer.move_word_left();
            KeyDispatchOutcome::None
        }
        KeyCode::Char('f' | 'F') if alt && !ctrl => {
            state.composer.move_word_right();
            KeyDispatchOutcome::None
        }
        KeyCode::Char('a' | 'A') if ctrl && !alt => {
            state.composer.move_home();
            KeyDispatchOutcome::None
        }
        KeyCode::Char('e' | 'E') if ctrl && !alt => {
            state.composer.move_end();
            KeyDispatchOutcome::None
        }
        KeyCode::Left if ctrl || alt => {
            state.composer.move_word_left();
            KeyDispatchOutcome::None
        }
        KeyCode::Right if ctrl || alt => {
            state.composer.move_word_right();
            KeyDispatchOutcome::None
        }
        KeyCode::Left => {
            state.composer.move_left();
            KeyDispatchOutcome::None
        }
        KeyCode::Right => {
            state.composer.move_right();
            KeyDispatchOutcome::None
        }
        KeyCode::Home if ctrl => {
            if state.composer.is_empty() {
                state.scroll_to_top();
            } else {
                state.composer.move_doc_start();
            }
            KeyDispatchOutcome::None
        }
        KeyCode::End if ctrl => {
            if state.composer.is_empty() {
                state.scroll_to_bottom();
            } else {
                state.composer.move_doc_end();
            }
            KeyDispatchOutcome::None
        }
        KeyCode::Home => {
            state.composer.move_home();
            KeyDispatchOutcome::None
        }
        KeyCode::End => {
            state.composer.move_end();
            KeyDispatchOutcome::None
        }
        KeyCode::Esc => handle_composer_esc(state),
        KeyCode::Up => {
            if !state.composer.move_up() {
                state.composer.history_prev();
            }
            KeyDispatchOutcome::None
        }
        KeyCode::Down => {
            if !state.composer.move_down() {
                state.composer.history_next();
            }
            KeyDispatchOutcome::None
        }
        KeyCode::Char(ch) if (!ctrl && !alt) || is_altgr_text(ch, key.modifiers) => {
            if !ch.is_control() {
                state.composer.insert_char(ch);
                if ch == ':' {
                    let cursor = state.composer.cursor_byte();
                    if let Some((start, glyph)) =
                        try_inline_emoji_replace(state.composer.text(), cursor)
                    {
                        state.composer.replace_range(start, cursor, glyph);
                    }
                }
            }
            KeyDispatchOutcome::None
        }
        _ => KeyDispatchOutcome::None,
    }
}

fn handle_composer_esc(state: &mut TuiAppState) -> KeyDispatchOutcome {
    if let Some(run_id) = state.run_cancelled_by_esc() {
        state.last_idle_esc_ms = None;
        "Cancelling".clone_into(&mut state.dock.status_label);
        return KeyDispatchOutcome::CancelTurn(run_id);
    }
    if state.composer.is_empty() && state.dock.active_turn_id.is_none() {
        let now = state.chrome.now_ms;
        if state
            .last_idle_esc_ms
            .is_some_and(|prev| now.saturating_sub(prev) <= DOUBLE_ESC_REWIND_WINDOW_MS)
        {
            state.last_idle_esc_ms = None;
            state.open_rewind_overlay();
            return KeyDispatchOutcome::Action(TuiAction::TriggerRewind);
        }
        state.last_idle_esc_ms = Some(now);
    }
    KeyDispatchOutcome::None
}

fn submit_composer(state: &mut TuiAppState, delegate_runtime_slash: bool) -> KeyDispatchOutcome {
    let submitted = state.composer.take_submission();
    if submitted.trim().is_empty() {
        KeyDispatchOutcome::None
    } else {
        apply_submitted_text(state, submitted, delegate_runtime_slash)
    }
}

/// Whether `ch` is text although `Ctrl` or `Alt` is held, because `AltGr` types it here.
pub(super) fn is_altgr_text(ch: char, modifiers: KeyModifiers) -> bool {
    ALTGR_IS_CTRL_ALT && is_altgr_character(ch, modifiers)
}

/// Whether `ch` was typed with `AltGr`, if that is reported as `Ctrl` and `Alt` together.
///
/// `Ctrl+Alt` with a plain letter or digit is a shortcut: keyboard layouts put other characters on
/// `AltGr`.
fn is_altgr_character(ch: char, modifiers: KeyModifiers) -> bool {
    modifiers.contains(KeyModifiers::CONTROL | KeyModifiers::ALT) && !ch.is_ascii_alphanumeric()
}

fn apply_submitted_text(
    state: &mut TuiAppState,
    raw: String,
    delegate_runtime_slash: bool,
) -> KeyDispatchOutcome {
    match parse_composer_submission(&raw) {
        ComposerSubmission::Empty => KeyDispatchOutcome::None,
        ComposerSubmission::InlineShell {
            command,
            exclude_from_context,
        } => {
            state.scroll_offset = 0;
            KeyDispatchOutcome::Action(TuiAction::SubmitInlineShell {
                command,
                exclude_from_context,
            })
        }
        ComposerSubmission::InlineEval {
            code,
            exclude_from_context,
        } => {
            state.scroll_offset = 0;
            KeyDispatchOutcome::Action(TuiAction::SubmitInlineEval {
                code,
                exclude_from_context,
            })
        }
        ComposerSubmission::YieldQueue { text } => {
            state.scroll_offset = 0;
            KeyDispatchOutcome::Action(TuiAction::SubmitYieldQueue { text })
        }
        ComposerSubmission::Continue => {
            state.scroll_offset = 0;
            KeyDispatchOutcome::Action(TuiAction::SubmitContinue)
        }
        ComposerSubmission::SlashCommand(trimmed) => {
            state.slash_frecency.record_usage(&trimmed);
            if delegate_runtime_slash && TuiAppState::is_runtime_handled_slash_command(&trimmed) {
                return delegate_command(state, &trimmed);
            }
            match state.execute_slash_command(&raw) {
                SlashCommandEffect::Quit => KeyDispatchOutcome::Quit,
                SlashCommandEffect::Copy(text) => KeyDispatchOutcome::Copy(text),
                SlashCommandEffect::SettingChanged { key, value } if delegate_runtime_slash => {
                    let change = state.new_setting_change(key, &value);
                    KeyDispatchOutcome::ChangeSetting { key, change }
                }
                SlashCommandEffect::Handled | SlashCommandEffect::SettingChanged { .. } => {
                    KeyDispatchOutcome::None
                }
                SlashCommandEffect::NotASlashCommand => {
                    state.push_user_message(&raw);
                    state.scroll_offset = 0;
                    KeyDispatchOutcome::PromptSubmit(raw)
                }
            }
        }
        ComposerSubmission::Prompt(text) => {
            state.push_user_message(&text);
            state.scroll_offset = 0;
            KeyDispatchOutcome::PromptSubmit(text)
        }
    }
}

/// Pass a command on to the runtime worker. The session picker opens at once and gets its content
/// later, because the worker is busy while a turn runs.
fn delegate_command(state: &mut TuiAppState, command: &str) -> KeyDispatchOutcome {
    state.scroll_offset = 0;
    let (name, argument) = command
        .split_once(char::is_whitespace)
        .unwrap_or((command, ""));
    let command_name = find_slash_command(name).map(|spec| spec.command);
    let has_argument = !argument.trim().is_empty();
    if command_name == Some("/new") && has_argument {
        state.composer.take_back_submission();
        state.push_notice(
            NoticeLevel::Warning,
            "NEW",
            "`/new` takes no text, so nothing was done. Run `/new` alone, then send the text as a prompt.",
        );
        return KeyDispatchOutcome::None;
    }
    if command_name == Some("/resume") && !has_argument {
        state.open_session_picker(false);
    }
    if command_name == Some("/tree") {
        let mode = crate::overlay::TreeFilter::parse(argument).unwrap_or_default();
        state.open_tree_overlay(mode);
    }
    if command_name == Some("/rewind") {
        state.open_rewind_overlay();
    }
    KeyDispatchOutcome::RuntimeCommand(command.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn altgr_characters_are_text_where_altgr_is_ctrl_and_alt() {
        let altgr = KeyModifiers::CONTROL | KeyModifiers::ALT;
        for ch in ['@', '{', '[', '\\', '|', '€'] {
            assert!(is_altgr_character(ch, altgr), "{ch}");
            assert!(is_altgr_character(ch, altgr | KeyModifiers::SHIFT), "{ch}");
            assert!(!is_altgr_character(ch, KeyModifiers::CONTROL), "{ch}");
            assert!(!is_altgr_character(ch, KeyModifiers::ALT), "{ch}");

            let mut state = TuiAppState::new();
            dispatch_terminal_key(&mut state, KeyEvent::new(KeyCode::Char(ch), altgr));
            let typed = state.composer.text().to_owned();
            assert_eq!(typed == ch.to_string(), ALTGR_IS_CTRL_ALT, "{ch}: {typed}");
        }
        assert!(!is_altgr_character('b', altgr), "a shortcut");
    }
}
