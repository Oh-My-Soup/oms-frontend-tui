//! Translation of physical keys into state changes and requests.

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use oms_contracts::{ExecutionContextScope, RunId};

use super::{
    host_ui_keys::dispatch_host_ui_key,
    overlay_keys::dispatch_overlay_key,
    popup_keys::dispatch_completion_popup_key,
    shortcut_keys::{
        dispatch_keybound_shortcuts, dispatch_steering_key, dispatch_vim_composer_key,
    },
};
use crate::{
    actions::{ComposerSubmission, ReloadMode, TuiAction, parse_composer_submission},
    app::{ApprovalModalSelection, NoticeLevel, SlashCommandEffect, TuiAppState},
    approval::ApprovalChoice,
    autocomplete::try_inline_emoji_replace,
    composer::CharJumpDirection,
    keybindings::KeyActionId,
    overlay::SettingChange,
    settings::SettingKey,
    slash::find_slash_command,
    tsp::is_unicode_bidi_control,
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

/// Whether `key` is `Ctrl+C`.
pub(super) fn is_interrupt(key: KeyEvent) -> bool {
    key.modifiers.contains(KeyModifiers::CONTROL) && matches!(key.code, KeyCode::Char('c' | 'C'))
}

/// Whether `key` is a global interrupt/quit chord (`Ctrl+C` or `Ctrl+Q`).
pub(super) fn ends_session(key: KeyEvent) -> bool {
    let is_quit = key.modifiers.contains(KeyModifiers::CONTROL)
        && matches!(key.code, KeyCode::Char('q' | 'Q'));
    is_quit || is_interrupt(key)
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

    if !state.keybindings.matches(KeyActionId::AppInterrupt, key) {
        state.last_idle_esc_ms = None;
    }

    // 1. Active Dock Approval Dialog intercepts physical keyboard input (`R16`).
    // Global quit chords (`Ctrl+Q`, `Ctrl+C`) still exit cleanly even during an approval modal.
    if let Some(modal) = state.approval_modal.clone() {
        if ends_session(key) {
            return KeyDispatchOutcome::Quit;
        }
        return dispatch_approval_key(state, modal, key);
    }

    // 2. Global clear/cancel/exit (`AppClear`, default `Ctrl+C`) and global `Ctrl+Q` exit
    //    whenever any overlay or visible `HostUiRequest` dialog is open.
    if state.keybindings.matches(KeyActionId::AppClear, key)
        && (state.keybindings.is_overridden(KeyActionId::AppClear)
            || !state
                .keybindings
                .has_other_override_matching(KeyActionId::AppClear, key))
    {
        return handle_ctrl_c(state);
    }
    let has_visible_host_ui =
        state.dock.pending_host_ui.is_some() && !state.host_ui_dialog.is_hidden();
    if (state.has_active_overlay() || has_visible_host_ui)
        && ctrl
        && !alt
        && matches!(key.code, KeyCode::Char('q' | 'Q'))
    {
        return KeyDispatchOutcome::Quit;
    }

    // 3. The open panel takes every key that is left, so it never competes with an approval.
    if let Some(outcome) = dispatch_overlay_key(state, key) {
        return outcome;
    }

    // 3b. Active non-security HostUiRequest (`ask` dialog) cleanly isolated from R16 approval!
    if let Some(outcome) = dispatch_host_ui_key(state, key) {
        return outcome;
    }

    // 4. Mid-turn steering (`AppMessageSteer`), follow-up queue (`AppMessageFollowUp`),
    //    and dequeue-to-composer (`AppMessageDequeue`).
    //    Only active when a runtime worker is connected; without a worker (`oms tui` in
    //    `oms-engine`), `Ctrl+Enter` submits normally and `Ctrl+Q` exits as before.
    if delegate_runtime_slash {
        if let Some(outcome) = dispatch_steering_key(state, key, delegate_runtime_slash) {
            return outcome;
        }
    }

    // 4b. Armed `Ctrl+]` character jump consumes the next printable char (or `Esc` cancels it).
    if state.composer.pending_char_jump().is_some() {
        match key.code {
            KeyCode::Esc => {
                state.composer.cancel_char_jump();
                return KeyDispatchOutcome::None;
            }
            KeyCode::Char(ch)
                if !ch.is_control()
                    && !is_unicode_bidi_control(ch)
                    && ((!ctrl && !alt) || is_altgr_text(ch, key.modifiers)) =>
            {
                state.composer.apply_char_jump(ch);
                return KeyDispatchOutcome::None;
            }
            _ => {
                state.composer.cancel_char_jump();
            }
        }
    }

    // 5. Unified `KeybindingMap`-driven global / transcript / composer / overlay shortcuts
    if let Some(outcome) = dispatch_keybound_shortcuts(state, key, delegate_runtime_slash) {
        return outcome;
    }

    // 5b. Fallback global `Ctrl+Q` quit when not bound to an active composer shortcut.
    if ctrl
        && !alt
        && matches!(key.code, KeyCode::Char('q' | 'Q'))
        && !state.keybindings.matches_composer_action(key)
    {
        return KeyDispatchOutcome::Quit;
    }

    // 6. Active unified completion popup (`/`, `#` actions/refs, `:emoji:`)
    if let Some(popup) = state.active_completion_popup() {
        if let Some(outcome) =
            dispatch_completion_popup_key(state, &popup, key, delegate_runtime_slash)
        {
            return outcome;
        }
    }

    // 7. Vim modal composer (when enabled) & multi-line readline Composer editing
    if let Some(outcome) = dispatch_vim_composer_key(state, key, delegate_runtime_slash) {
        return outcome;
    }
    dispatch_composer_key(state, key, delegate_runtime_slash)
}

fn handle_ctrl_c(state: &mut TuiAppState) -> KeyDispatchOutcome {
    // While an approval modal is open, `Ctrl+C` exits immediately without altering the draft.
    if state.approval_modal.is_some() {
        return KeyDispatchOutcome::Quit;
    }
    // First `Ctrl+C` with a non-empty draft clears the draft instead of exiting.
    if !state.composer.is_empty() {
        // The draft gets no keys behind a panel or a dialog, so that one is closed instead.
        let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
        let closed = dispatch_overlay_key(state, esc).or_else(|| dispatch_host_ui_key(state, esc));
        if let Some(outcome) = closed {
            return outcome;
        }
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

fn dispatch_composer_key(
    state: &mut TuiAppState,
    key: KeyEvent,
    delegate_runtime_slash: bool,
) -> KeyDispatchOutcome {
    dispatch_composer_key_with_altgr(state, key, delegate_runtime_slash, ALTGR_IS_CTRL_ALT)
}

fn dispatch_composer_key_with_altgr(
    state: &mut TuiAppState,
    key: KeyEvent,
    delegate_runtime_slash: bool,
    altgr_is_ctrl_alt: bool,
) -> KeyDispatchOutcome {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);

    if state.keybindings.matches(KeyActionId::TuiInputNewLine, key) {
        state.composer.insert_newline();
        return KeyDispatchOutcome::None;
    }
    if state.keybindings.matches(KeyActionId::TuiInputSubmit, key)
        || (!delegate_runtime_slash
            && key.code == KeyCode::Enter
            && ctrl
            && !alt
            && !shift
            && !state
                .keybindings
                .has_other_override_matching(KeyActionId::TuiInputSubmit, key))
    {
        return submit_composer(state, delegate_runtime_slash);
    }
    if state.keybindings.matches(KeyActionId::AppInterrupt, key) {
        return handle_composer_esc(state);
    }

    match key.code {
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
        KeyCode::Char(']') if ctrl && !is_altgr_text_for(']', key.modifiers, altgr_is_ctrl_alt) => {
            let dir = if alt || shift {
                CharJumpDirection::Backward
            } else {
                CharJumpDirection::Forward
            };
            state.composer.arm_char_jump(dir);
            KeyDispatchOutcome::None
        }
        KeyCode::Char('d' | 'D') if ctrl && !alt => {
            state.composer.delete_char();
            KeyDispatchOutcome::None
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
        KeyCode::Char('e' | 'E') if alt && !ctrl => {
            state.composer.expand_paste_at_cursor();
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
            state.composer.move_doc_start();
            KeyDispatchOutcome::None
        }
        KeyCode::End if ctrl => {
            state.composer.move_doc_end();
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
        KeyCode::Char(ch)
            if (!ctrl && !alt) || is_altgr_text_for(ch, key.modifiers, altgr_is_ctrl_alt) =>
        {
            if !ch.is_control() && !is_unicode_bidi_control(ch) {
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

pub(super) fn handle_composer_esc(state: &mut TuiAppState) -> KeyDispatchOutcome {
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
    is_altgr_text_for(ch, modifiers, ALTGR_IS_CTRL_ALT)
}

fn is_altgr_text_for(ch: char, modifiers: KeyModifiers, altgr_is_ctrl_alt: bool) -> bool {
    altgr_is_ctrl_alt && is_altgr_character(ch, modifiers)
}

/// Whether `ch` was typed with `AltGr`, if that is reported as `Ctrl` and `Alt` together.
///
/// `Ctrl+Alt` with a plain letter or digit is a shortcut: keyboard layouts put other characters on
/// `AltGr`.
fn is_altgr_character(ch: char, modifiers: KeyModifiers) -> bool {
    modifiers.contains(KeyModifiers::CONTROL | KeyModifiers::ALT) && !ch.is_ascii_alphanumeric()
}

pub(super) fn apply_submitted_text(
    state: &mut TuiAppState,
    raw: String,
    delegate_runtime_slash: bool,
) -> KeyDispatchOutcome {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return KeyDispatchOutcome::None;
    }

    // Without a connected worker channel (e.g. `oms tui`), inline shell/eval/queue/continue
    // prefixes (`!`, `$`, `->`, `.`) have no worker handler and must be sent as ordinary prompts
    // instead of being dropped.
    if !delegate_runtime_slash {
        if trimmed.starts_with('/') {
            state.slash_frecency.record_usage(trimmed);
            return execute_local_slash_or_prompt(state, raw);
        }
        state.push_user_message(&raw);
        state.scroll_offset = 0;
        return KeyDispatchOutcome::PromptSubmit(raw);
    }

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
            if TuiAppState::is_runtime_handled_slash_command(&trimmed) {
                return delegate_command(state, &trimmed);
            }
            match state.execute_slash_command(&raw) {
                SlashCommandEffect::Quit => KeyDispatchOutcome::Quit,
                SlashCommandEffect::Copy(text) => KeyDispatchOutcome::Copy(text),
                SlashCommandEffect::SettingChanged { key, value } => {
                    let change = state.new_setting_change(key, &value);
                    KeyDispatchOutcome::ChangeSetting { key, change }
                }
                SlashCommandEffect::Handled => KeyDispatchOutcome::None,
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

fn execute_local_slash_or_prompt(state: &mut TuiAppState, raw: String) -> KeyDispatchOutcome {
    match state.execute_slash_command(&raw) {
        SlashCommandEffect::Quit => KeyDispatchOutcome::Quit,
        SlashCommandEffect::Copy(text) => KeyDispatchOutcome::Copy(text),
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
    if command_name == Some("/model") && !has_argument {
        state.open_model_picker(true);
        return KeyDispatchOutcome::Action(TuiAction::OpenModelPicker { persistent: true });
    }
    if command_name == Some("/resume") && !has_argument {
        state.open_session_picker(false);
    }
    if command_name == Some("/effort") && !has_argument {
        state.open_thinking_selector();
    }
    if command_name == Some("/tree") {
        let mode = crate::overlay::TreeFilter::parse(argument).unwrap_or_default();
        state.open_tree_overlay(mode);
    }
    if command_name == Some("/rewind") {
        state.open_rewind_overlay();
    }
    if command_name == Some("/context") {
        state.open_context_overlay();
        return KeyDispatchOutcome::Action(TuiAction::OpenContextInspector);
    }
    if command_name == Some("/branch")
        && argument.trim().eq_ignore_ascii_case("graph")
        && state.has_branch_graph()
    {
        state.open_branch_graph();
        return KeyDispatchOutcome::Action(TuiAction::OpenBranchGraph);
    }
    if command_name == Some("/reload") {
        return match ReloadMode::parse(argument) {
            Ok(mode) => KeyDispatchOutcome::Action(TuiAction::ReloadConfig { mode }),
            Err(problem) => {
                state.push_notice(NoticeLevel::Warning, "RELOAD", problem);
                KeyDispatchOutcome::None
            }
        };
    }
    KeyDispatchOutcome::RuntimeCommand(command.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn altgr_characters_are_text_where_altgr_is_ctrl_and_alt() {
        let altgr = KeyModifiers::CONTROL | KeyModifiers::ALT;
        for ch in ['@', '{', '}', '[', ']', '\\', '|', '€'] {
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

    #[test]
    fn a_jump_finds_characters_typed_with_altgr() {
        let mut state = TuiAppState::new();
        state.composer.set_text("a@b");
        state.composer.move_home();
        state.composer.arm_char_jump(CharJumpDirection::Forward);
        let altgr = KeyModifiers::CONTROL | KeyModifiers::ALT;
        dispatch_terminal_key(&mut state, KeyEvent::new(KeyCode::Char('@'), altgr));
        assert_eq!(state.composer.text(), "a@b");
        assert_eq!(state.composer.cursor_byte() == 1, ALTGR_IS_CTRL_ALT);
    }

    #[test]
    fn deleting_a_character_brings_a_closed_popup_back() {
        let mut state = TuiAppState::new();
        state.composer.set_text("/xmodel");
        state.composer.move_home();
        state.composer.move_right();
        state.composer.dismiss_popup();
        let delete = KeyEvent::new(KeyCode::Delete, KeyModifiers::NONE);
        dispatch_terminal_key(&mut state, delete);
        assert_eq!(state.composer.text(), "/model");
        assert!(state.active_completion_popup().is_some());
    }

    #[test]
    fn windows_altgr_right_bracket_types_literal_instead_of_arming_char_jump() {
        let altgr = KeyModifiers::CONTROL | KeyModifiers::ALT;
        let mut win_state = TuiAppState::oh_my_soup();
        dispatch_composer_key_with_altgr(
            &mut win_state,
            KeyEvent::new(KeyCode::Char(']'), altgr),
            false,
            true,
        );
        assert_eq!(win_state.composer.text(), "]");
        assert_eq!(win_state.composer.pending_char_jump(), None);

        // Ctrl+] still arms forward jump and Ctrl+Shift+] arms backward jump on Windows.
        dispatch_composer_key_with_altgr(
            &mut win_state,
            KeyEvent::new(KeyCode::Char(']'), KeyModifiers::CONTROL),
            false,
            true,
        );
        assert_eq!(
            win_state.composer.pending_char_jump(),
            Some(CharJumpDirection::Forward)
        );
        dispatch_composer_key_with_altgr(
            &mut win_state,
            KeyEvent::new(
                KeyCode::Char(']'),
                KeyModifiers::CONTROL | KeyModifiers::SHIFT,
            ),
            false,
            true,
        );
        assert_eq!(
            win_state.composer.pending_char_jump(),
            Some(CharJumpDirection::Backward)
        );

        // On non-Windows (AltGr != Ctrl+Alt), Ctrl+Alt+] still arms backward jump.
        let mut unix_state = TuiAppState::oh_my_soup();
        dispatch_composer_key_with_altgr(
            &mut unix_state,
            KeyEvent::new(KeyCode::Char(']'), altgr),
            false,
            false,
        );
        assert_eq!(unix_state.composer.text(), "");
        assert_eq!(
            unix_state.composer.pending_char_jump(),
            Some(CharJumpDirection::Backward)
        );
    }
}
