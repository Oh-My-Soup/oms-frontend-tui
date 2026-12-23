//! Translation of physical keys into state changes and requests.

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use oms_contracts::{ExecutionContextScope, RunId};

use super::overlay_keys::dispatch_overlay_key;
use crate::{
    app::{ApprovalModalSelection, SlashCommandEffect, TuiAppState},
    approval::ApprovalChoice,
    overlay::SettingChange,
    settings::SettingKey,
    slash::find_slash_command,
};

/// Action produced by translating a physical terminal [`KeyEvent`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyDispatchOutcome {
    /// State updated locally; redraw frame.
    None,
    /// User submitted a prompt string (`PromptSubmit(String)`).
    PromptSubmit(String),
    /// User invoked a slash command delegated to the live runtime worker.
    RuntimeCommand(String),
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
    /// Operator requested session exit (`Ctrl+C`, `Ctrl+Q`, or `/quit`).
    Quit,
}

/// Whether `key` ends the session wherever it is pressed.
pub(super) fn ends_session(key: KeyEvent) -> bool {
    key.modifiers.contains(KeyModifiers::CONTROL)
        && matches!(key.code, KeyCode::Char('c' | 'C' | 'q' | 'Q'))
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

    // 1. Global exit & expand toggles
    if ends_session(key) {
        return KeyDispatchOutcome::Quit;
    }
    if ctrl && matches!(key.code, KeyCode::Char('o' | 'O')) {
        state.toggle_expanded();
        return KeyDispatchOutcome::None;
    }

    // 2. Active Dock Approval Dialog intercepts physical keyboard input (`R16`)
    if let Some(modal) = state.approval_modal.clone() {
        let approval_id = modal.request.approval_id.clone();
        let scope = ExecutionContextScope::Session {
            session_id: modal.request.binding.session_id,
            branch_id: modal.request.binding.branch_id,
        };
        match key.code {
            KeyCode::Up | KeyCode::Char('k') if !ctrl => {
                state.approval_select_prev();
                return KeyDispatchOutcome::None;
            }
            KeyCode::Down | KeyCode::Char('j') if !ctrl => {
                state.approval_select_next();
                return KeyDispatchOutcome::None;
            }
            KeyCode::PageUp => {
                state.approval_page_up();
                return KeyDispatchOutcome::None;
            }
            KeyCode::PageDown => {
                state.approval_page_down();
                return KeyDispatchOutcome::None;
            }
            // With `Alt` or `Ctrl` it is no answer: terminals report control characters like that.
            KeyCode::Char('y' | 'Y') if !ctrl && !alt => {
                state.clear_approval_modal();
                return KeyDispatchOutcome::TrustedApproval {
                    approval_id,
                    choice: ApprovalChoice::ApproveOnce,
                };
            }
            KeyCode::Char('s' | 'S') if !ctrl && !alt => {
                state.clear_approval_modal();
                return KeyDispatchOutcome::TrustedApproval {
                    approval_id,
                    choice: ApprovalChoice::ApproveForScope { scope },
                };
            }
            KeyCode::Char('n' | 'N') | KeyCode::Esc
                if key.code == KeyCode::Esc || (!ctrl && !alt) =>
            {
                state.clear_approval_modal();
                return KeyDispatchOutcome::TrustedApproval {
                    approval_id,
                    choice: ApprovalChoice::Deny {
                        reason: "operator denied in interactive TUI".to_owned(),
                        hard_denial: false,
                    },
                };
            }
            KeyCode::Enter | KeyCode::Char('m' | 'M')
                if key.code == KeyCode::Enter || (ctrl && !alt) =>
            {
                let choice = match modal.selected {
                    ApprovalModalSelection::ApproveOnce => ApprovalChoice::ApproveOnce,
                    ApprovalModalSelection::ApproveForScope => {
                        ApprovalChoice::ApproveForScope { scope }
                    }
                    ApprovalModalSelection::Deny => ApprovalChoice::Deny {
                        reason: "operator selected Deny in interactive TUI".to_owned(),
                        hard_denial: false,
                    },
                };
                state.clear_approval_modal();
                return KeyDispatchOutcome::TrustedApproval {
                    approval_id,
                    choice,
                };
            }
            _ => return KeyDispatchOutcome::None,
        }
    }

    // 3. The open panel takes every key that is left, so it never competes with an approval.
    if let Some(outcome) = dispatch_overlay_key(state, key) {
        return outcome;
    }

    // 4. Global effort cycling & transcript scrolling
    if key.code == KeyCode::BackTab {
        let next = state.chrome.thinking_effort.cycle_next();
        if delegate_runtime_slash {
            return KeyDispatchOutcome::RuntimeCommand(format!("/model {}", next.as_str()));
        }
        state.chrome.thinking_effort = next;
        return KeyDispatchOutcome::None;
    }
    if key.code == KeyCode::PageUp {
        state.scroll_up(8);
        return KeyDispatchOutcome::None;
    }
    if key.code == KeyCode::PageDown {
        state.scroll_down(8);
        return KeyDispatchOutcome::None;
    }

    // 5. Active `/` Slash-Command Completion Popup navigation
    if state.composer.is_slash_popup_open() {
        match key.code {
            KeyCode::Up => {
                state.composer.popup_up();
                return KeyDispatchOutcome::None;
            }
            KeyCode::Down => {
                state.composer.popup_down();
                return KeyDispatchOutcome::None;
            }
            KeyCode::Tab => {
                state.composer.popup_tab_complete();
                return KeyDispatchOutcome::None;
            }
            KeyCode::Esc => {
                state.composer.dismiss_popup();
                return KeyDispatchOutcome::None;
            }
            KeyCode::Enter if !shift && !alt => {
                if let Some(resolved) = state.composer.popup_enter_accept() {
                    return apply_submitted_text(state, resolved, delegate_runtime_slash);
                }
                return KeyDispatchOutcome::None;
            }
            KeyCode::Char('m' | 'M') if ctrl && !alt => {
                if let Some(resolved) = state.composer.popup_enter_accept() {
                    return apply_submitted_text(state, resolved, delegate_runtime_slash);
                }
                return KeyDispatchOutcome::None;
            }
            _ => {}
        }
    }

    // 6. Multi-line Composer editing & submission
    match key.code {
        KeyCode::Enter if shift || alt => {
            state.composer.insert_newline();
            KeyDispatchOutcome::None
        }
        KeyCode::Enter => {
            let submitted = state.composer.take_submission();
            if submitted.trim().is_empty() {
                KeyDispatchOutcome::None
            } else {
                apply_submitted_text(state, submitted, delegate_runtime_slash)
            }
        }
        KeyCode::Backspace if ctrl || alt => {
            state.composer.delete_word_backward();
            KeyDispatchOutcome::None
        }
        KeyCode::Backspace | KeyCode::Char('\u{8}' | '\u{7f}') => {
            state.composer.backspace();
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
        KeyCode::Char('j' | 'J') if ctrl && !alt => {
            state.composer.insert_newline();
            KeyDispatchOutcome::None
        }
        KeyCode::Char('m' | 'M') if ctrl && !alt => {
            let submitted = state.composer.take_submission();
            if submitted.trim().is_empty() {
                KeyDispatchOutcome::None
            } else {
                apply_submitted_text(state, submitted, delegate_runtime_slash)
            }
        }
        KeyCode::Delete => {
            state.composer.delete_char();
            KeyDispatchOutcome::None
        }
        KeyCode::Char('d' | 'D') if ctrl => {
            state.composer.delete_char();
            KeyDispatchOutcome::None
        }
        KeyCode::Char('a' | 'A') if ctrl => {
            state.composer.move_home();
            KeyDispatchOutcome::None
        }
        KeyCode::Char('e' | 'E') if ctrl => {
            state.composer.move_end();
            KeyDispatchOutcome::None
        }
        KeyCode::Char('u' | 'U') if ctrl => {
            state.composer.clear();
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
        KeyCode::Home => {
            state.composer.move_home();
            KeyDispatchOutcome::None
        }
        KeyCode::End => {
            state.composer.move_end();
            KeyDispatchOutcome::None
        }
        KeyCode::Esc => match state.run_cancelled_by_esc() {
            Some(run_id) => {
                "Cancelling".clone_into(&mut state.dock.status_label);
                KeyDispatchOutcome::CancelTurn(run_id)
            }
            None => KeyDispatchOutcome::None,
        },
        KeyCode::Up => {
            state.composer.history_prev();
            KeyDispatchOutcome::None
        }
        KeyCode::Down => {
            state.composer.history_next();
            KeyDispatchOutcome::None
        }
        KeyCode::Char(ch) if (!ctrl && !alt) || is_altgr_text(ch, key.modifiers) => {
            if !ch.is_control() {
                state.composer.insert_char(ch);
            }
            KeyDispatchOutcome::None
        }
        _ => KeyDispatchOutcome::None,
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
    let trimmed = raw.trim();
    if trimmed.starts_with('/') {
        if delegate_runtime_slash && TuiAppState::is_runtime_handled_slash_command(trimmed) {
            return delegate_command(state, trimmed);
        }
        match state.execute_slash_command(&raw) {
            SlashCommandEffect::Quit => return KeyDispatchOutcome::Quit,
            SlashCommandEffect::Copy(text) => return KeyDispatchOutcome::Copy(text),
            SlashCommandEffect::SettingChanged { key, value } if delegate_runtime_slash => {
                let change = state.new_setting_change(&value);
                return KeyDispatchOutcome::ChangeSetting { key, change };
            }
            SlashCommandEffect::Handled | SlashCommandEffect::SettingChanged { .. } => {
                return KeyDispatchOutcome::None;
            }
            SlashCommandEffect::NotASlashCommand => {}
        }
    }
    state.push_user_message(&raw);
    state.scroll_offset = 0;
    KeyDispatchOutcome::PromptSubmit(raw)
}

/// Pass a command on to the runtime worker. The session picker opens at once and gets its content
/// later, because the worker is busy while a turn runs.
fn delegate_command(state: &mut TuiAppState, command: &str) -> KeyDispatchOutcome {
    state.scroll_offset = 0;
    let (name, argument) = command
        .split_once(char::is_whitespace)
        .unwrap_or((command, ""));
    let is_resume = find_slash_command(name).is_some_and(|spec| spec.command == "/resume");
    if is_resume && argument.trim().is_empty() {
        state.open_session_picker(false);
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
