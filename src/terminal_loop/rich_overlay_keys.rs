//! Specialized keyboard dispatch for rich overlays: `/btw` side-panel, 6-scene setup wizard,
//! and enhanced `Alt+/` incremental transcript search navigation.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::keys::KeyDispatchOutcome;
use crate::{
    actions::TuiAction,
    app::{NoticeLevel, TuiAppState},
    keybindings::KeyActionId,
    overlay::{BtwStatus, Overlay, SetupWizardScene},
};

/// Whether `key` triggers the `/btw` side-panel inject-as-steer action under active keybindings.
pub(super) fn is_btw_inject_key(state: &TuiAppState, key: KeyEvent) -> bool {
    if state.keybindings.matches(KeyActionId::AppBtwInject, key) {
        return true;
    }
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    !state.keybindings.is_overridden(KeyActionId::AppBtwInject)
        && !ctrl
        && !alt
        && matches!(key.code, KeyCode::Char('i' | 'I'))
}

/// Handle keys specific to `Overlay::Btw`.
pub(super) fn dispatch_btw_key(state: &mut TuiAppState, key: KeyEvent) -> KeyDispatchOutcome {
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);

    if is_btw_inject_key(state, key) {
        let text = if let Some(Overlay::Btw(panel)) = state.overlay_mut() {
            if panel.answer().trim().is_empty() {
                None
            } else {
                panel.mark_injected();
                Some(panel.answer().to_owned())
            }
        } else {
            None
        };
        return text.map_or(KeyDispatchOutcome::None, |answer| {
            KeyDispatchOutcome::Action(TuiAction::BtwInject { text: answer })
        });
    }

    match key.code {
        KeyCode::Esc => {
            let was_streaming = matches!(
                state.overlay(),
                Some(Overlay::Btw(panel)) if panel.status() == BtwStatus::Streaming
            );
            if was_streaming {
                if let Some(Overlay::Btw(panel)) = state.overlay_mut() {
                    panel.mark_aborted();
                }
            } else {
                state.close_overlay();
            }
            KeyDispatchOutcome::None
        }
        KeyCode::Up => {
            if let Some(Overlay::Btw(panel)) = state.overlay_mut() {
                panel.scroll_up(1);
            }
            KeyDispatchOutcome::None
        }
        KeyCode::Down => {
            if let Some(Overlay::Btw(panel)) = state.overlay_mut() {
                panel.scroll_down(1);
            }
            KeyDispatchOutcome::None
        }
        KeyCode::PageUp => {
            if let Some(Overlay::Btw(panel)) = state.overlay_mut() {
                panel.scroll_up(8);
            }
            KeyDispatchOutcome::None
        }
        KeyCode::PageDown => {
            if let Some(Overlay::Btw(panel)) = state.overlay_mut() {
                panel.scroll_down(8);
            }
            KeyDispatchOutcome::None
        }
        KeyCode::Char('c' | 'C') if !ctrl && !alt => {
            let text = if let Some(Overlay::Btw(panel)) = state.overlay_mut() {
                if panel.answer().trim().is_empty() {
                    None
                } else {
                    panel.mark_copied();
                    Some(panel.answer().to_owned())
                }
            } else {
                None
            };
            text.map_or(KeyDispatchOutcome::None, KeyDispatchOutcome::Copy)
        }
        KeyCode::Char('b' | 'B') if !ctrl && !alt => {
            let qa = match state.overlay() {
                Some(Overlay::Btw(panel)) if !panel.answer().trim().is_empty() => {
                    Some((panel.question().to_owned(), panel.answer().to_owned()))
                }
                _ => None,
            };
            if let Some((question, answer)) = qa {
                state.close_overlay();
                KeyDispatchOutcome::Action(TuiAction::BtwBranch { question, answer })
            } else {
                KeyDispatchOutcome::None
            }
        }
        _ => KeyDispatchOutcome::None,
    }
}

/// Handle keys specific to `Overlay::SetupWizard` (6-scene interactive onboarding).
pub(super) fn dispatch_setup_wizard_key(
    state: &mut TuiAppState,
    key: KeyEvent,
) -> KeyDispatchOutcome {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    match key.code {
        KeyCode::Esc => {
            state.close_overlay();
            KeyDispatchOutcome::None
        }
        KeyCode::Up => {
            if let Some(Overlay::SetupWizard(wizard)) = state.overlay_mut() {
                wizard.select_prev();
            }
            KeyDispatchOutcome::None
        }
        KeyCode::Down => {
            if let Some(Overlay::SetupWizard(wizard)) = state.overlay_mut() {
                wizard.select_next();
            }
            KeyDispatchOutcome::None
        }
        KeyCode::Left => {
            if let Some(Overlay::SetupWizard(wizard)) = state.overlay_mut() {
                if wizard.scene() == SetupWizardScene::Confirm {
                    let _ = wizard.prev_scene();
                } else {
                    wizard.cycle_focused(false);
                }
            }
            KeyDispatchOutcome::None
        }
        KeyCode::Right => {
            if let Some(Overlay::SetupWizard(wizard)) = state.overlay_mut() {
                wizard.cycle_focused(true);
            }
            KeyDispatchOutcome::None
        }
        KeyCode::Char(' ') if !ctrl && !alt => {
            if let Some(Overlay::SetupWizard(wizard)) = state.overlay_mut() {
                wizard.cycle_focused(true);
            }
            KeyDispatchOutcome::None
        }
        KeyCode::Backspace => {
            if let Some(Overlay::SetupWizard(wizard)) = state.overlay_mut() {
                let _ = wizard.prev_scene();
            }
            KeyDispatchOutcome::None
        }
        KeyCode::Enter if key.modifiers.is_empty() => {
            enum EnterStep {
                Advance { entered_confirm: bool },
                NoChanges,
                Confirm(crate::overlay::SetupWizardResult),
                None,
            }
            let step = if let Some(Overlay::SetupWizard(wizard)) = state.overlay_mut() {
                if wizard.can_finish() {
                    if !wizard.has_changes() {
                        EnterStep::NoChanges
                    } else if let Some(result) = wizard.confirm() {
                        EnterStep::Confirm(result)
                    } else {
                        EnterStep::None
                    }
                } else {
                    let moved = wizard.next_scene();
                    EnterStep::Advance {
                        entered_confirm: moved && wizard.can_finish(),
                    }
                }
            } else {
                EnterStep::None
            };
            match step {
                EnterStep::Advance { entered_confirm } => {
                    if entered_confirm {
                        state.bump_overlay_question();
                    }
                    KeyDispatchOutcome::None
                }
                EnterStep::NoChanges => {
                    state.close_overlay();
                    state.push_notice(
                        NoticeLevel::Info,
                        "SETUP",
                        "No setup settings were changed.",
                    );
                    KeyDispatchOutcome::None
                }
                EnterStep::Confirm(result) => {
                    state.apply_setup_wizard_result(&result);
                    state.close_overlay();
                    KeyDispatchOutcome::Action(TuiAction::CompleteSetup(result))
                }
                EnterStep::None => KeyDispatchOutcome::None,
            }
        }
        _ => KeyDispatchOutcome::None,
    }
}

/// Handle match-stepping shortcuts (`Ctrl+G`/`Ctrl+N` next match, `Shift+Enter`/`Ctrl+P` prev match)
/// inside `Overlay::TranscriptSearch`, returning `Some` if handled.
pub(super) fn dispatch_transcript_search_step(
    state: &mut TuiAppState,
    key: KeyEvent,
) -> Option<KeyDispatchOutcome> {
    if !matches!(state.overlay(), Some(Overlay::TranscriptSearch(_))) {
        return None;
    }
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    let alt = key.modifiers.contains(KeyModifiers::ALT);

    let go_next =
        ctrl && !alt && !shift && matches!(key.code, KeyCode::Char('g' | 'G' | 'n' | 'N'));
    let go_prev = (ctrl && !alt && shift && matches!(key.code, KeyCode::Char('g' | 'G')))
        || (ctrl && !alt && matches!(key.code, KeyCode::Char('p' | 'P')))
        || (shift && !ctrl && !alt && key.code == KeyCode::Enter);

    if !go_next && !go_prev {
        return None;
    }

    let matched_entry = if let Some(Overlay::TranscriptSearch(search)) = state.overlay_mut() {
        let span = if go_next {
            search.next_match()
        } else {
            search.prev_match()
        };
        span.map(|hit| hit.entry_index)
    } else {
        None
    };

    if let Some(idx) = matched_entry {
        state.scroll_to_transcript_entry(idx);
    }
    Some(KeyDispatchOutcome::None)
}
