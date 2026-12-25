//! Wave 2A keybinding overrides, mid-turn steering / follow-up queue dispatch (`Ctrl+Enter`,
//! `Ctrl+Q`, `Alt+Up`), and Vim modal composer dispatch (`P1-18`).

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::keys::{KeyDispatchOutcome, apply_submitted_text};
use crate::{
    actions::TuiAction,
    app::TuiAppState,
    composer::{VimCommandAction, VimDispatchResult},
    keybindings::KeyActionId,
    overlay::LinkBrowserOverlay,
    steering::SteeringKind,
};

/// Handle mid-turn steering (`Ctrl+Enter`), follow-up queuing (`Ctrl+Q` on non-empty draft),
/// and dequeue-to-composer (`Alt+Up` / `Shift+Up`) respecting active [`crate::KeybindingMap`].
pub(super) fn dispatch_steering_key(
    state: &mut TuiAppState,
    key: KeyEvent,
) -> Option<KeyDispatchOutcome> {
    if state.keybindings.matches(KeyActionId::AppMessageSteer, key) {
        if !state.composer.is_empty() {
            let text = state.composer.take_submission();
            if state.enqueue_steering(SteeringKind::Steer, &text).is_some() {
                return Some(KeyDispatchOutcome::Action(TuiAction::SubmitSteering {
                    text,
                }));
            }
        }
        return Some(KeyDispatchOutcome::None);
    }

    if state
        .keybindings
        .matches(KeyActionId::AppMessageFollowUp, key)
    {
        let is_ctrl_q = key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('q' | 'Q'));
        let turn_active =
            state.dock.active_turn_id.is_some() || state.chrome.turn_started_at_ms.is_some();
        // When a turn is active (or follow-up was rebound away from `Ctrl+Q`), a non-empty draft
        // queues a follow-up message. When idle on default `Ctrl+Q`, preserve Wave 1 quit behavior.
        if !state.composer.is_empty() && (turn_active || !is_ctrl_q) {
            let text = state.composer.take_submission();
            if state
                .enqueue_steering(SteeringKind::FollowUp, &text)
                .is_some()
            {
                return Some(KeyDispatchOutcome::Action(TuiAction::EnqueueFollowUp {
                    text,
                }));
            }
            return Some(KeyDispatchOutcome::None);
        }
        if is_ctrl_q {
            return Some(KeyDispatchOutcome::Quit);
        }
        return Some(KeyDispatchOutcome::None);
    }

    if state
        .keybindings
        .matches(KeyActionId::AppMessageDequeue, key)
        && !state.steering_queue.is_empty()
    {
        if let Some(item) = state.dequeue_steering_to_composer() {
            return Some(KeyDispatchOutcome::Action(TuiAction::DequeueToComposer {
                kind: item.kind,
                text: item.text,
            }));
        }
    }

    None
}

/// Evaluate user-overridden bindings from `state.keybindings` (`keybindings.yml`) plus new
/// Wave 2A global shortcuts (`Alt+B` visual branch graph on empty composer, `Alt+V` Vim toggle,
/// `Alt+O` link browser when links exist).
pub(super) fn dispatch_wave2_global_shortcuts(
    state: &mut TuiAppState,
    key: KeyEvent,
    delegate_runtime_slash: bool,
) -> Option<KeyDispatchOutcome> {
    // 1. Evaluate explicitly overridden user keybindings first so `keybindings.yml` always wins.
    for action in [
        KeyActionId::AppTranscriptSearch,
        KeyActionId::AppRetry,
        KeyActionId::AppHistorySearch,
        KeyActionId::AppThinkingCycle,
        KeyActionId::AppThinkingToggle,
        KeyActionId::AppThinkingSelect,
        KeyActionId::AppModelSelect,
        KeyActionId::AppModelSelectTemporary,
        KeyActionId::AppAgentsHub,
        KeyActionId::AppToolsExpand,
        KeyActionId::AppToolsToggleVisibility,
        KeyActionId::AppDisplayReset,
        KeyActionId::AppEditorExternal,
        KeyActionId::AppSuspend,
        KeyActionId::AppTreeGraph,
        KeyActionId::AppLinksHint,
        KeyActionId::AppVimToggle,
    ] {
        if state.keybindings.is_overridden(action) && state.keybindings.matches(action, key) {
            return execute_bound_action(state, action, delegate_runtime_slash);
        }
    }

    // 2. Default Wave 2A global shortcuts preserving every Wave 1 composer invariant:
    // - `Alt+B` opens the Visual Branch Graph picker when the composer is empty (when non-empty,
    //   it falls through to Wave 1 `move_word_left()`!).
    if state.composer.is_empty() && state.keybindings.matches(KeyActionId::AppTreeGraph, key) {
        return execute_bound_action(state, KeyActionId::AppTreeGraph, delegate_runtime_slash);
    }

    // - `Alt+V` toggles Vim modal editing.
    if state.keybindings.matches(KeyActionId::AppVimToggle, key) {
        return execute_bound_action(state, KeyActionId::AppVimToggle, delegate_runtime_slash);
    }

    // - `Alt+O` opens the interactive Link Browser when the transcript contains safe links;
    //   otherwise falls through to Wave 1 `ToggleLinkHints` behavior.
    if state.keybindings.matches(KeyActionId::AppLinksHint, key)
        && !LinkBrowserOverlay::from_transcript(&state.transcript).is_empty()
    {
        state.toggle_link_hints();
        state.open_link_browser();
        return Some(KeyDispatchOutcome::Action(TuiAction::OpenLinkBrowser));
    }

    None
}

/// Route a composer key through [`crate::VimComposerState`] when Vim mode is enabled.
pub(super) fn dispatch_vim_composer_key(
    state: &mut TuiAppState,
    key: KeyEvent,
    delegate_runtime_slash: bool,
) -> Option<KeyDispatchOutcome> {
    if !state.vim.is_enabled() {
        return None;
    }
    match state.vim.handle_key(&mut state.composer, key) {
        VimDispatchResult::PassThrough => None,
        VimDispatchResult::Consumed(VimCommandAction::None) => Some(KeyDispatchOutcome::None),
        VimDispatchResult::Consumed(VimCommandAction::Quit) => Some(KeyDispatchOutcome::Quit),
        VimDispatchResult::Consumed(VimCommandAction::SubmitDraft) => {
            state.mention_scope_lock = None;
            let submitted = state.composer.take_submission();
            if submitted.trim().is_empty() {
                Some(KeyDispatchOutcome::None)
            } else {
                Some(apply_submitted_text(
                    state,
                    submitted,
                    delegate_runtime_slash,
                ))
            }
        }
        VimDispatchResult::Consumed(VimCommandAction::RunSlashCommand(cmd)) => {
            Some(apply_submitted_text(state, cmd, delegate_runtime_slash))
        }
    }
}

fn execute_bound_action(
    state: &mut TuiAppState,
    action: KeyActionId,
    delegate_runtime_slash: bool,
) -> Option<KeyDispatchOutcome> {
    Some(match action {
        KeyActionId::AppTranscriptSearch => {
            state.open_transcript_search();
            KeyDispatchOutcome::Action(TuiAction::OpenTranscriptSearch)
        }
        KeyActionId::AppRetry => KeyDispatchOutcome::Action(TuiAction::RetryLastTurn),
        KeyActionId::AppHistorySearch => {
            state.open_history_search();
            KeyDispatchOutcome::None
        }
        KeyActionId::AppThinkingCycle => {
            let next = state.chrome.thinking_effort.cycle_next();
            if delegate_runtime_slash {
                KeyDispatchOutcome::RuntimeCommand(format!("/model {}", next.as_str()))
            } else {
                state.chrome.thinking_effort = next;
                KeyDispatchOutcome::None
            }
        }
        KeyActionId::AppThinkingToggle => {
            let visible = state.toggle_thinking();
            KeyDispatchOutcome::Action(TuiAction::ToggleThinking { visible })
        }
        KeyActionId::AppThinkingSelect => {
            state.open_thinking_selector();
            KeyDispatchOutcome::Action(TuiAction::OpenThinkingSelector)
        }
        KeyActionId::AppModelSelect => {
            state.open_model_picker(true);
            KeyDispatchOutcome::Action(TuiAction::OpenModelPicker { persistent: true })
        }
        KeyActionId::AppModelSelectTemporary => {
            state.open_model_picker(false);
            KeyDispatchOutcome::Action(TuiAction::OpenModelPicker { persistent: false })
        }
        KeyActionId::AppAgentsHub => {
            state.open_model_picker(false);
            KeyDispatchOutcome::Action(TuiAction::OpenAgentHub)
        }
        KeyActionId::AppToolsExpand => {
            state.toggle_expanded();
            KeyDispatchOutcome::None
        }
        KeyActionId::AppToolsToggleVisibility => {
            let visibility = state.cycle_tool_visibility();
            KeyDispatchOutcome::Action(TuiAction::CycleToolVisibility { visibility })
        }
        KeyActionId::AppDisplayReset => {
            state.invalidate_render_cache();
            KeyDispatchOutcome::Action(TuiAction::RedrawScreen)
        }
        KeyActionId::AppEditorExternal => {
            KeyDispatchOutcome::Action(TuiAction::OpenExternalEditor {
                draft: state.composer.expanded_text(),
            })
        }
        KeyActionId::AppSuspend => KeyDispatchOutcome::Action(TuiAction::Suspend),
        KeyActionId::AppTreeGraph => {
            state.open_branch_graph();
            KeyDispatchOutcome::Action(TuiAction::OpenBranchGraph)
        }
        KeyActionId::AppLinksHint => {
            let enabled = state.toggle_link_hints();
            if LinkBrowserOverlay::from_transcript(&state.transcript).is_empty() {
                KeyDispatchOutcome::Action(TuiAction::ToggleLinkHints { enabled })
            } else {
                state.open_link_browser();
                KeyDispatchOutcome::Action(TuiAction::OpenLinkBrowser)
            }
        }
        KeyActionId::AppVimToggle => {
            let enabled = state.toggle_vim_mode();
            KeyDispatchOutcome::Action(TuiAction::ToggleVimMode { enabled })
        }
        _ => return None,
    })
}
