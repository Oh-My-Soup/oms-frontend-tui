//! Unified `KeybindingMap`-driven shortcut dispatch, mid-turn steering / follow-up queue
//! dispatch (`Ctrl+Enter`, `Ctrl+Q`, `Alt+Up`), and Vim modal composer dispatch.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::keys::{KeyDispatchOutcome, apply_submitted_text, handle_composer_esc};
use crate::{
    actions::{ComposerSubmission, TuiAction, parse_composer_submission},
    app::{NoticeLevel, TuiAppState},
    composer::{VimCommandAction, VimDispatchResult, VimMode},
    keybindings::{KeyActionId, KeyChord},
    overlay::LinkBrowserOverlay,
    slash::find_slash_command,
    steering::{MAX_STEERING_QUEUE_ITEMS, SteeringKind},
    tsp::sanitize_single_line,
};

/// Ordered list of shortcuts evaluated in Step 5 exclusively through `state.keybindings`.
const STEP5_ACTIONS: [KeyActionId; 23] = [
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
    KeyActionId::AppClipboardPasteTextRaw,
    KeyActionId::AppSuspend,
    KeyActionId::AppTranscriptPageUp,
    KeyActionId::AppTranscriptPageDown,
    KeyActionId::AppTranscriptTop,
    KeyActionId::AppTranscriptBottom,
    KeyActionId::AppTreeGraph,
    KeyActionId::AppLinksHint,
    KeyActionId::AppVimToggle,
    KeyActionId::AppExit,
];

/// Handle mid-turn steering (`Ctrl+Enter`), follow-up queuing (`Ctrl+Q` on non-empty draft),
/// and dequeue-to-composer (`Alt+Up` / `Shift+Up`) respecting active [`crate::KeybindingMap`].
///
/// Only ordinary prompts enter the steering/follow-up queue; slash commands (`/compact`, `/quit`,
/// etc.) and inline prefixes (`!`, `!!`, `$`, `$$`, `->`, `.`) execute identically to `Enter`.
pub(super) fn dispatch_steering_key(
    state: &mut TuiAppState,
    key: KeyEvent,
    delegate_runtime_slash: bool,
) -> Option<KeyDispatchOutcome> {
    let shadowed_by_override = |action: KeyActionId| -> bool {
        !state.keybindings.is_overridden(action)
            && state.keybindings.has_other_override_matching(action, key)
    };

    if !shadowed_by_override(KeyActionId::AppMessageSteer)
        && state.keybindings.matches(KeyActionId::AppMessageSteer, key)
    {
        return Some(queue_or_submit_draft(
            state,
            SteeringKind::Steer,
            delegate_runtime_slash,
        ));
    }

    if !shadowed_by_override(KeyActionId::AppMessageFollowUp)
        && state
            .keybindings
            .matches(KeyActionId::AppMessageFollowUp, key)
    {
        let is_ctrl_q = key.modifiers.contains(KeyModifiers::CONTROL)
            && !key.modifiers.contains(KeyModifiers::ALT)
            && matches!(key.code, KeyCode::Char('q' | 'Q'));
        let turn_active =
            state.dock.active_turn_id.is_some() || state.chrome.turn_started_at_ms.is_some();
        // When a turn is active (or follow-up was rebound away from `Ctrl+Q`), a non-empty draft
        // queues an ordinary prompt as a follow-up (or executes a command/inline prefix just like
        // `Enter`). When idle on default `Ctrl+Q`, preserve standard quit behavior.
        if !state.composer.is_empty() && (turn_active || !is_ctrl_q) {
            return Some(queue_or_submit_draft(
                state,
                SteeringKind::FollowUp,
                delegate_runtime_slash,
            ));
        }
        if is_ctrl_q {
            return Some(KeyDispatchOutcome::Quit);
        }
        return Some(KeyDispatchOutcome::None);
    }

    if !shadowed_by_override(KeyActionId::AppMessageDequeue)
        && state
            .keybindings
            .matches(KeyActionId::AppMessageDequeue, key)
    {
        // The host may be starting this message right now, so it stays in the queue until the host
        // has given it back.
        let id = state.steering_queue.items().last()?.id;
        return Some(KeyDispatchOutcome::Action(TuiAction::DequeueToComposer {
            id,
        }));
    }

    None
}

/// Whether `candidate` is an ordinary user prompt eligible for the steering/follow-up queue
/// rather than a known slash command or inline prefix (`!`, `!!`, `$`, `$$`, `->`, `.`).
fn is_queueable_prompt(candidate: &str) -> bool {
    match parse_composer_submission(candidate) {
        ComposerSubmission::Prompt(_) => true,
        ComposerSubmission::SlashCommand(ref trimmed) => trimmed
            .split_whitespace()
            .next()
            .and_then(find_slash_command)
            .is_none(),
        ComposerSubmission::Empty
        | ComposerSubmission::InlineShell { .. }
        | ComposerSubmission::InlineEval { .. }
        | ComposerSubmission::YieldQueue { .. }
        | ComposerSubmission::Continue => false,
    }
}

/// Queue an ordinary prompt draft, or handle a slash command / inline prefix identically to
/// `Enter`.
fn queue_or_submit_draft(
    state: &mut TuiAppState,
    kind: SteeringKind,
    delegate_runtime_slash: bool,
) -> KeyDispatchOutcome {
    let candidate = state.composer.expanded_text();
    if candidate.trim().is_empty() {
        return KeyDispatchOutcome::None;
    }
    if !is_queueable_prompt(&candidate) {
        let submitted = state.composer.take_submission();
        return apply_submitted_text(state, submitted, delegate_runtime_slash);
    }
    queue_draft(state, kind, &candidate).map_or(KeyDispatchOutcome::None, |(id, text)| match kind {
        SteeringKind::Steer => KeyDispatchOutcome::Action(TuiAction::SubmitSteering { id, text }),
        SteeringKind::FollowUp => {
            KeyDispatchOutcome::Action(TuiAction::EnqueueFollowUp { id, text })
        }
    })
}

/// Move the draft into the queue. Returns its number and its whole text, or `None` if the draft
/// stays because it is blank or the queue is full.
fn queue_draft(
    state: &mut TuiAppState,
    kind: SteeringKind,
    candidate: &str,
) -> Option<(u64, String)> {
    if let Some(id) = state.enqueue_steering(kind, candidate) {
        return Some((id, state.composer.take_submission()));
    }
    if !candidate.trim().is_empty() && state.steering_queue.len() >= MAX_STEERING_QUEUE_ITEMS {
        state.push_notice(
            NoticeLevel::Warning,
            "STEERING_QUEUE_FULL",
            "Steering queue is full; draft retained.",
        );
    }
    None
}

/// Evaluate all Step 5 shortcuts strictly through `state.keybindings` (`keybindings.yml`),
/// honoring user overrides, explicit unbinding (`[]`), Vim Normal-mode `Ctrl+R` redo, and
/// standard composer ergonomics (`Alt+B` word-left, `Ctrl+D` delete-char, `Ctrl+Home`/`End`).
pub(super) fn dispatch_keybound_shortcuts(
    state: &mut TuiAppState,
    key: KeyEvent,
    delegate_runtime_slash: bool,
) -> Option<KeyDispatchOutcome> {
    // 1. Explicitly overridden user keybindings always take priority over un-overridden defaults.
    if state.keybindings.is_overridden(KeyActionId::AppInterrupt)
        && key.code != KeyCode::Esc
        && state.keybindings.matches(KeyActionId::AppInterrupt, key)
    {
        return Some(handle_composer_esc(state));
    }
    for action in STEP5_ACTIONS {
        if state.keybindings.is_overridden(action) && matches_step5_action(state, action, key) {
            return execute_bound_action(state, action, key, delegate_runtime_slash);
        }
    }

    // 2. Active non-overridden defaults (skipping any chord explicitly claimed by another override).
    for action in STEP5_ACTIONS {
        if !state.keybindings.is_overridden(action)
            && !state.keybindings.has_other_override_matching(action, key)
            && matches_step5_action(state, action, key)
        {
            return execute_bound_action(state, action, key, delegate_runtime_slash);
        }
    }

    None
}

fn matches_step5_action(state: &TuiAppState, action: KeyActionId, key: KeyEvent) -> bool {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);

    match action {
        KeyActionId::AppHistorySearch => {
            // In Vim Normal mode, `Ctrl+R` performs Vim redo at Step 7 instead of HistorySearch.
            let is_vim_normal_ctrl_r = state.vim.is_enabled()
                && state.vim.mode() == VimMode::Normal
                && ctrl
                && !alt
                && !shift
                && matches!(key.code, KeyCode::Char('r' | 'R'));
            !is_vim_normal_ctrl_r && state.keybindings.matches(action, key)
        }
        KeyActionId::AppTranscriptPageUp => {
            state.keybindings.matches(action, key)
                || (key.code == KeyCode::PageUp
                    && alt
                    && !ctrl
                    && !shift
                    && state
                        .keybindings
                        .bindings_for(action)
                        .contains(&KeyChord::plain(KeyCode::PageUp)))
        }
        KeyActionId::AppTranscriptPageDown => {
            state.keybindings.matches(action, key)
                || (key.code == KeyCode::PageDown
                    && alt
                    && !ctrl
                    && !shift
                    && state
                        .keybindings
                        .bindings_for(action)
                        .contains(&KeyChord::plain(KeyCode::PageDown)))
        }
        KeyActionId::AppTranscriptTop => {
            let is_default_ctrl_home = ctrl && !alt && !shift && key.code == KeyCode::Home;
            state.keybindings.matches(action, key)
                && (state.composer.is_empty() || !is_default_ctrl_home)
        }
        KeyActionId::AppTranscriptBottom => {
            let is_default_ctrl_end = ctrl && !alt && !shift && key.code == KeyCode::End;
            state.keybindings.matches(action, key)
                && (state.composer.is_empty() || !is_default_ctrl_end)
        }
        KeyActionId::AppTreeGraph => {
            // Default `Alt+B` opens the Visual Branch Graph only when composer is empty; on a
            // non-empty draft it falls through to `move_word_left()`. Explicit overrides
            // to other chords work regardless of draft content.
            let is_default_alt_b =
                alt && !ctrl && !shift && matches!(key.code, KeyCode::Char('b' | 'B'));
            state.has_branch_graph()
                && state.keybindings.matches(action, key)
                && (state.composer.is_empty()
                    || (state.keybindings.is_overridden(action) && !is_default_alt_b))
        }
        KeyActionId::AppExit => state.composer.is_empty() && state.keybindings.matches(action, key),
        _ => state.keybindings.matches(action, key),
    }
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
    // Honor rebound/unbound `tui.input.submit` on plain `Enter` in Vim Normal mode when no
    // operator or argument-taking Vim command is pending.
    if state.vim.mode() == VimMode::Normal
        && !state.vim.has_pending()
        && key.code == KeyCode::Enter
        && key.modifiers.is_empty()
        && !state.keybindings.matches(KeyActionId::TuiInputSubmit, key)
    {
        return None;
    }
    match state.vim.handle_key(&mut state.composer, key) {
        VimDispatchResult::PassThrough => None,
        VimDispatchResult::Consumed(VimCommandAction::None) => Some(KeyDispatchOutcome::None),
        VimDispatchResult::Consumed(VimCommandAction::Quit) => Some(KeyDispatchOutcome::Quit),
        VimDispatchResult::Consumed(VimCommandAction::SubmitDraft) => {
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
        VimDispatchResult::Consumed(VimCommandAction::UnknownCommand(cmd)) => {
            let safe = sanitize_single_line(&cmd);
            state.push_notice(
                NoticeLevel::Warning,
                "VIM",
                format!("Unknown Vim command `:{safe}`."),
            );
            Some(KeyDispatchOutcome::None)
        }
    }
}

fn execute_bound_action(
    state: &mut TuiAppState,
    action: KeyActionId,
    key: KeyEvent,
    delegate_runtime_slash: bool,
) -> Option<KeyDispatchOutcome> {
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    Some(match action {
        KeyActionId::AppExit => KeyDispatchOutcome::Quit,
        KeyActionId::AppTranscriptSearch => {
            state.open_transcript_search();
            KeyDispatchOutcome::None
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
            let _ = state.toggle_thinking();
            KeyDispatchOutcome::None
        }
        KeyActionId::AppThinkingSelect => {
            state.open_thinking_selector();
            KeyDispatchOutcome::None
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
            let _ = state.cycle_tool_visibility();
            KeyDispatchOutcome::None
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
        KeyActionId::AppClipboardPasteTextRaw => {
            state.composer.arm_raw_paste();
            KeyDispatchOutcome::None
        }
        KeyActionId::AppSuspend => KeyDispatchOutcome::Action(TuiAction::Suspend),
        KeyActionId::AppTranscriptPageUp => {
            let rows = if key.code == KeyCode::PageUp && alt {
                16
            } else {
                8
            };
            state.scroll_up(rows);
            KeyDispatchOutcome::None
        }
        KeyActionId::AppTranscriptPageDown => {
            let rows = if key.code == KeyCode::PageDown && alt {
                16
            } else {
                8
            };
            state.scroll_down(rows);
            KeyDispatchOutcome::None
        }
        KeyActionId::AppTranscriptTop => {
            state.scroll_to_top();
            KeyDispatchOutcome::None
        }
        KeyActionId::AppTranscriptBottom => {
            state.scroll_to_bottom();
            KeyDispatchOutcome::None
        }
        KeyActionId::AppTreeGraph => {
            state.open_branch_graph();
            KeyDispatchOutcome::Action(TuiAction::OpenBranchGraph)
        }
        KeyActionId::AppLinksHint => {
            let _ = state.toggle_link_hints();
            if !LinkBrowserOverlay::from_transcript(&state.transcript).is_empty() {
                state.open_link_browser();
            }
            KeyDispatchOutcome::None
        }
        KeyActionId::AppVimToggle => {
            let enabled = state.toggle_vim_mode();
            KeyDispatchOutcome::Action(TuiAction::ToggleVimMode { enabled })
        }
        _ => return None,
    })
}
