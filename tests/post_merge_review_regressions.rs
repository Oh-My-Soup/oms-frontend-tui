//! Behavior-named regression tests (`CS-84`) covering all 10 blocking fixes and high-value
//! improvements from the post-merge `oms-frontend-tui#7` review.

#![forbid(unsafe_code)]

use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use oms_contracts::{EffectLifecycleState, EngineEvent, LogicalCallId, RunId, SessionId, TurnId};
use oms_frontend_tui::{
    ApprovalIndicator, CopyExtractKind, CopyExtractorOverlay, InteractiveTuiSession, KeyActionId,
    KeyDispatchOutcome, KeybindingLoadError, KeybindingProfile, LinkBrowserOverlay, NoticeLevel,
    OmsTheme, Overlay, SettingKey, SettingRow, SettingsSnapshot, SetupWizardScene,
    StatusAttachment, StatusBarInput, StatusBarPreset, StatusSegmentMetadata,
    StatusSegmentRegistry, SymbolPreset, TerminalInputEvent, ThinkingEffort, ToolExecutionView,
    TranscriptEntry, TrustedTuiApprovalChannel, TuiAction, TuiAppState, UiChromeConfig,
    ViewportMode, VimMode, WorkerRequest, buffer_to_string, dispatch_terminal_key,
    format_structured_details, render_oh_my_soup_to_test_buffer, render_status_bar_with_preset,
};
use ratatui::{Terminal, backend::TestBackend, style::Modifier};
use serde_json::json;
use tokio::sync::mpsc;

fn press(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ctrl(ch: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL)
}

fn alt(ch: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(ch), KeyModifiers::ALT)
}

fn ctrl_enter() -> KeyEvent {
    KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL)
}

fn type_keys(state: &mut TuiAppState, keys: &str) {
    for ch in keys.chars() {
        dispatch_terminal_key(state, press(KeyCode::Char(ch)));
    }
}

fn screen(state: &TuiAppState, width: u16, height: u16) -> String {
    buffer_to_string(&render_oh_my_soup_to_test_buffer(state, width, height))
}

fn new_session(
    with_worker: bool,
    worker_cap: usize,
) -> (
    InteractiveTuiSession,
    mpsc::Receiver<String>,
    Option<mpsc::Receiver<WorkerRequest>>,
) {
    let (_approval_tx, approval_driver, _ui_handle) =
        TrustedTuiApprovalChannel::new_isolated(8, Duration::from_secs(2));
    let (_update_tx, update_rx) = mpsc::channel(16);
    let (prompt_tx, prompt_rx) = mpsc::channel(16);
    let mut session = InteractiveTuiSession::new(
        UiChromeConfig::default(),
        approval_driver,
        update_rx,
        prompt_tx,
    );
    session.state.enable_oh_my_soup();
    let worker_rx = if with_worker {
        let (worker_tx, rx) = mpsc::channel(worker_cap);
        session = session.with_worker_request_tx(worker_tx);
        Some(rx)
    } else {
        None
    };
    (session, prompt_rx, worker_rx)
}

// ============================================================================
// Items 1 & 2: Ctrl+Enter / Ctrl+Q command/prefix routing & no-worker behavior
// ============================================================================

#[tokio::test]
async fn steering_and_followup_execute_slash_commands_and_inline_prefixes_instead_of_queuing() {
    let (mut session, _prompt_rx, worker_rx) = new_session(true, 16);
    let mut worker_rx = worker_rx.expect("worker connected");
    session.state.apply_event(&EngineEvent::TurnStarted {
        session_id: SessionId::initial(),
        run_id: RunId::new(1),
        turn_id: TurnId::new(1),
    });

    // `/compact` + `Ctrl+Enter` runs the slash command instead of queuing "/compact" as a prompt.
    session.state.composer.set_text("/compact");
    assert!(!session.handle_key_event(ctrl_enter()).await.unwrap());
    assert_eq!(
        worker_rx.try_recv().unwrap(),
        WorkerRequest::Command("/compact".to_owned())
    );
    assert!(session.state.steering_queue.is_empty());

    // `/quit` + `Ctrl+Q` during a turn exits cleanly instead of queuing "/quit".
    session.state.composer.set_text("/quit");
    assert!(session.handle_key_event(ctrl('q')).await.unwrap());
    assert!(session.state.steering_queue.is_empty());

    // Inline shell/eval/yield/continue prefixes execute identically to `Enter`, never queuing.
    for (draft, key, expected) in [
        (
            "!ls -la",
            ctrl_enter(),
            TuiAction::SubmitInlineShell {
                command: "ls -la".to_owned(),
                exclude_from_context: false,
            },
        ),
        (
            "!!pwd",
            ctrl('q'),
            TuiAction::SubmitInlineShell {
                command: "pwd".to_owned(),
                exclude_from_context: true,
            },
        ),
        (
            "$1 + 1",
            ctrl_enter(),
            TuiAction::SubmitInlineEval {
                code: "1 + 1".to_owned(),
                exclude_from_context: false,
            },
        ),
        (
            "$$2 + 2",
            ctrl('q'),
            TuiAction::SubmitInlineEval {
                code: "2 + 2".to_owned(),
                exclude_from_context: true,
            },
        ),
        (
            "-> later note",
            ctrl_enter(),
            TuiAction::SubmitYieldQueue {
                text: "later note".to_owned(),
            },
        ),
        (".", ctrl('q'), TuiAction::SubmitContinue),
    ] {
        session.state.composer.set_text(draft);
        assert!(!session.handle_key_event(key).await.unwrap(), "{draft}");
        assert_eq!(
            worker_rx.try_recv().unwrap(),
            WorkerRequest::Action(expected),
            "{draft}"
        );
        assert!(session.state.steering_queue.is_empty(), "{draft}");
    }

    // Ordinary prompts still go into the steering / follow-up queue.
    session.state.composer.set_text("check parser edge cases");
    assert!(!session.handle_key_event(ctrl_enter()).await.unwrap());
    assert!(matches!(
        worker_rx.try_recv().unwrap(),
        WorkerRequest::Action(TuiAction::SubmitSteering { ref text, .. })
            if text == "check parser edge cases"
    ));
    assert_eq!(session.state.steering_queue.len(), 1);
}

#[tokio::test]
async fn without_connected_worker_ctrl_enter_submits_and_ctrl_q_quits_even_during_turn() {
    let (mut session, mut prompt_rx, _) = new_session(false, 1);
    session.state.apply_event(&EngineEvent::TurnStarted {
        session_id: SessionId::initial(),
        run_id: RunId::new(1),
        turn_id: TurnId::new(1),
    });

    // `Ctrl+Enter` submits normally via `prompt_tx` with zero WORKER_UNCONNECTED warnings.
    session.state.composer.set_text("hello standalone tui");
    assert!(!session.handle_key_event(ctrl_enter()).await.unwrap());
    assert_eq!(prompt_rx.try_recv().unwrap(), "hello standalone tui");
    assert!(session.state.steering_queue.is_empty());
    assert!(
        session
            .state
            .transcript
            .iter()
            .all(|entry| !matches!(entry, TranscriptEntry::Notice { code, .. } if code == "WORKER_UNCONNECTED"))
    );

    // `Ctrl+Q` exits cleanly even during an active turn with a non-empty draft.
    session.state.composer.set_text("draft while running");
    assert!(session.handle_key_event(ctrl('q')).await.unwrap());
}

// ============================================================================
// Item 3: Keybindings YAML diagnostics without ambient file I/O
// ============================================================================

#[test]
fn keybindings_yaml_reports_syntax_unknown_action_and_conflict_diagnostics_without_file_io() {
    let mut state = TuiAppState::oh_my_soup();
    let report = state
        .load_keybindings_yaml(
            "app.retry: ctrl+t\napp.thinking.toggle: ctrl+t\nfoo.unknown: alt+z\n",
        )
        .expect("parse yaml with diagnostics");
    assert!(report.has_warnings());
    assert_eq!(report.unknown_actions, vec!["foo.unknown".to_owned()]);
    assert_eq!(report.conflicts.len(), 1);
    let msgs = report.warning_messages();
    assert!(msgs.iter().any(|msg| msg.contains("foo.unknown")));
    assert!(msgs.iter().any(|msg| msg.contains("app.retry")));

    // Syntax error returns structured error and keeps previous bindings intact.
    assert!(matches!(
        state.load_keybindings_yaml("missing colon line\n"),
        Err(KeybindingLoadError::Syntax { line: 1, .. })
    ));
    assert!(state.keybindings.matches(KeyActionId::AppRetry, ctrl('t')));
}

// ============================================================================
// Items 4, 5, 6, 7 & 11 (Vim): :cmd, r/f/t/text-objects, cw/dw/Vc, Visual highlight,
// Insert single undo, Normal non-editing guard, combining marks & paste chips
// ============================================================================

#[test]
fn vim_command_line_accepts_bang_aliases_and_rejects_unknown_commands_without_prompting_llm() {
    let mut state = TuiAppState::oh_my_soup();
    state.set_vim_mode(true);

    for cmd in ["w!", "wq!", "x!"] {
        state.composer.set_text("ready prompt");
        type_keys(&mut state, &format!(":{cmd}"));
        assert_eq!(
            dispatch_terminal_key(&mut state, press(KeyCode::Enter)),
            KeyDispatchOutcome::PromptSubmit("ready prompt".to_owned()),
            ":{cmd}"
        );
    }

    for quit_cmd in ["qa", "qa!"] {
        type_keys(&mut state, &format!(":{quit_cmd}"));
        assert_eq!(
            dispatch_terminal_key(&mut state, press(KeyCode::Enter)),
            KeyDispatchOutcome::Quit,
            ":{quit_cmd}"
        );
    }

    // Unknown Vim commands show a warning notice instead of sending `"/..."` to the LLM.
    for unknown in ["s/old/new/", "5", "bogus_cmd"] {
        state.composer.set_text("keep my draft");
        let before_notices = state.transcript.len();
        type_keys(&mut state, &format!(":{unknown}"));
        assert_eq!(
            dispatch_terminal_key(&mut state, press(KeyCode::Enter)),
            KeyDispatchOutcome::None,
            ":{unknown}"
        );
        assert_eq!(state.composer.text(), "keep my draft");
        assert_eq!(state.transcript.len(), before_notices + 1);
        assert!(matches!(
            state.transcript.last(),
            Some(TranscriptEntry::Notice {
                level: NoticeLevel::Warning,
                code,
                message,
            }) if code == "VIM" && message.contains(unknown)
        ));
    }
}

#[test]
fn vim_char_find_replace_text_objects_ignored_args_and_pending_enter_work_accurately() {
    let mut state = TuiAppState::oh_my_soup();
    state.set_vim_mode(true);

    // `rx` replaces under cursor; `3rx` replaces 3 chars.
    state.composer.set_text("abc");
    type_keys(&mut state, "0rx");
    assert_eq!(state.composer.text(), "xbc");
    state.composer.set_text("hello");
    type_keys(&mut state, "03rx");
    assert_eq!(state.composer.text(), "xxxlo");

    // `fx` jumps to `'x'` without deleting; `tcw` does NOT delete a word or enter Insert mode!
    state.composer.set_text("abxc");
    type_keys(&mut state, "0fx");
    assert_eq!(state.composer.text(), "abxc");
    assert_eq!(state.composer.cursor_byte(), 2);

    state.composer.set_text("hello world");
    type_keys(&mut state, "0tcw");
    assert_eq!(state.composer.text(), "hello world");
    assert_eq!(state.vim.mode(), VimMode::Normal);

    // `f`/`t` + `;`/`,` + operator combinations (`df,`, `ct(`).
    state.composer.set_text("a,b,c,d");
    type_keys(&mut state, "0f,");
    assert_eq!(state.composer.cursor_byte(), 1);
    type_keys(&mut state, ";");
    assert_eq!(state.composer.cursor_byte(), 3);
    type_keys(&mut state, ",");
    assert_eq!(state.composer.cursor_byte(), 1);

    state.composer.set_text("foo(bar)");
    type_keys(&mut state, "0ct(baz");
    dispatch_terminal_key(&mut state, press(KeyCode::Esc));
    assert_eq!(state.composer.text(), "baz(bar)");

    // Text objects: `ciwxyz` on second word of `"foo bar baz"` -> `"foo xyz baz"`.
    state.composer.set_text("foo bar baz");
    type_keys(&mut state, "0wciwxyz");
    dispatch_terminal_key(&mut state, press(KeyCode::Esc));
    assert_eq!(state.vim.mode(), VimMode::Normal);
    assert_eq!(state.composer.text(), "foo xyz baz");

    // Quoted & delimited text objects: `ci"`, `da(`.
    state.composer.set_text("say \"hello world\" now");
    type_keys(&mut state, "0f\"lci\"hi");
    dispatch_terminal_key(&mut state, press(KeyCode::Esc));
    assert_eq!(state.composer.text(), "say \"hi\" now");

    state.composer.set_text("call(one, two) done");
    type_keys(&mut state, "0f(lda(");
    assert_eq!(state.composer.text(), "call done");

    // `/log` + `Enter` does NOT open a line or submit the draft!
    state.composer.set_text("fix the login bug");
    type_keys(&mut state, "0/log");
    assert_eq!(
        dispatch_terminal_key(&mut state, press(KeyCode::Enter)),
        KeyDispatchOutcome::None
    );
    assert_eq!(state.composer.text(), "fix the login bug");
    assert_eq!(state.vim.mode(), VimMode::Normal);

    // Unsupported arg-taking keys (`m`, `'`, `q`, `@`, `Z`) consume their argument cleanly.
    state.composer.set_text("keep intact");
    type_keys(&mut state, "0mx'xqx@xZx");
    assert_eq!(state.composer.text(), "keep intact");

    // `Enter` while an operator is pending (`d`) cancels the operator and NEVER submits.
    state.composer.set_text("do not send");
    type_keys(&mut state, "0d");
    assert_eq!(
        dispatch_terminal_key(&mut state, press(KeyCode::Enter)),
        KeyDispatchOutcome::None
    );
    assert_eq!(state.composer.text(), "do not send");
    assert!(!state.vim.has_pending());
}

#[test]
fn vim_cw_preserves_trailing_space_and_dw_and_visual_line_change_preserve_newlines() {
    let mut state = TuiAppState::oh_my_soup();
    state.set_vim_mode(true);

    // `cw` stops at the end of the word (preserving the trailing space).
    state.composer.set_text("foo bar baz");
    type_keys(&mut state, "0cwx");
    dispatch_terminal_key(&mut state, press(KeyCode::Esc));
    assert_eq!(state.composer.text(), "x bar baz");

    // Single-character word `cw` only changes that single character, not the next word.
    state.composer.set_text("a b");
    type_keys(&mut state, "0cwx");
    dispatch_terminal_key(&mut state, press(KeyCode::Esc));
    assert_eq!(state.composer.text(), "x b");

    // `dw` on the last word of a line preserves `\n`.
    state.composer.set_text("hello world\nsecond");
    type_keys(&mut state, "gg0wdw");
    assert_eq!(state.composer.text(), "hello \nsecond");

    // `Vc` preserves the trailing `\n` just like `cc`.
    state.composer.set_text("first\nsecond\nthird");
    type_keys(&mut state, "ggVcnew");
    dispatch_terminal_key(&mut state, press(KeyCode::Esc));
    assert_eq!(state.composer.text(), "new\nsecond\nthird");
}

#[test]
fn vim_visual_and_visual_line_selections_highlight_visible_cells_in_composer() {
    let mut state = TuiAppState::oh_my_soup();
    state.chrome.show_welcome = false;
    state.set_vim_mode(true);
    state.composer.set_text("alpha beta\nsecond");

    // Characterwise Visual (`vll` selects `"alp"`).
    type_keys(&mut state, "gg0vll");
    let buf = render_oh_my_soup_to_test_buffer(&state, 60, 12);
    let reversed_chars: String = buf
        .content()
        .iter()
        .filter(|cell| cell.modifier.contains(Modifier::REVERSED))
        .map(ratatui::buffer::Cell::symbol)
        .collect();
    assert_eq!(reversed_chars, "alp");

    // Linewise Visual (`V` selects the whole first line `"alpha beta"`).
    dispatch_terminal_key(&mut state, press(KeyCode::Esc));
    type_keys(&mut state, "ggV");
    let vline_buf = render_oh_my_soup_to_test_buffer(&state, 60, 12);
    let vline_reversed: String = vline_buf
        .content()
        .iter()
        .filter(|cell| cell.modifier.contains(Modifier::REVERSED))
        .map(ratatui::buffer::Cell::symbol)
        .collect();
    assert_eq!(vline_reversed, "alpha beta");

    // Leaving Visual mode clears the highlight completely.
    dispatch_terminal_key(&mut state, press(KeyCode::Esc));
    let normal_buf = render_oh_my_soup_to_test_buffer(&state, 60, 12);
    assert!(
        normal_buf
            .content()
            .iter()
            .all(|cell| !cell.modifier.contains(Modifier::REVERSED))
    );
}

#[test]
fn vim_insert_visit_groups_into_single_undo_step_and_normal_mode_blocks_editing_keys() {
    let mut state = TuiAppState::oh_my_soup();
    state.set_vim_mode(true);
    state.composer.set_text("foo bar");

    // One Insert-mode visit (`A baz` + `Esc`) undoes completely in a single `u`.
    type_keys(&mut state, "A baz");
    dispatch_terminal_key(&mut state, press(KeyCode::Esc));
    assert_eq!(state.composer.text(), "foo bar baz");
    type_keys(&mut state, "u");
    assert_eq!(state.composer.text(), "foo bar");

    // `cwx` + `Esc` also undoes in a single `u`.
    type_keys(&mut state, "0cwqux");
    dispatch_terminal_key(&mut state, press(KeyCode::Esc));
    assert_eq!(state.composer.text(), "qux bar");
    type_keys(&mut state, "u");
    assert_eq!(state.composer.text(), "foo bar");

    // In Normal mode, `Backspace` moves left without deleting, and `Ctrl+U`/`Ctrl+W`/`Ctrl+K`
    // do not edit the draft.
    state.composer.set_text("alpha beta");
    type_keys(&mut state, "$");
    let before_cursor = state.composer.cursor_byte();
    dispatch_terminal_key(&mut state, press(KeyCode::Backspace));
    assert_eq!(state.composer.text(), "alpha beta");
    assert!(state.composer.cursor_byte() < before_cursor);

    for edit_key in [
        ctrl('u'),
        ctrl('w'),
        ctrl('k'),
        ctrl('d'),
        press(KeyCode::Delete),
    ] {
        dispatch_terminal_key(&mut state, edit_key);
        assert_eq!(state.composer.text(), "alpha beta", "{edit_key:?}");
    }
}

#[test]
fn vim_normal_motions_and_deletions_traverse_paste_chips_cleanly() {
    let paste = ["row"; 12].join("\n");
    let mut state = TuiAppState::oh_my_soup();
    state.composer.insert_str("see ");
    assert!(state.composer.insert_pasted_text(&paste, false).is_some());
    state.composer.insert_str(" after");
    state.set_vim_mode(true);

    // Pressing `h` repeatedly from the end traverses right across the chip to byte 0.
    type_keys(&mut state, "$");
    for _ in 0..40 {
        type_keys(&mut state, "h");
    }
    assert_eq!(state.composer.cursor_byte(), 0);

    // `X` right behind the chip deletes the chip atomically.
    let chip_end = state
        .composer
        .text()
        .find(" after")
        .expect("space after chip");
    type_keys(&mut state, "0");
    while state.composer.cursor_byte() < chip_end {
        type_keys(&mut state, "l");
    }
    type_keys(&mut state, "X");
    assert_eq!(state.composer.text(), "see  after");

    // When a chip is at the very end of the draft, `x` and `D` both delete it cleanly.
    for key in ["x", "D"] {
        let mut end_state = TuiAppState::oh_my_soup();
        end_state.composer.insert_str("see ");
        assert!(
            end_state
                .composer
                .insert_pasted_text(&paste, false)
                .is_some()
        );
        end_state.set_vim_mode(true);
        type_keys(&mut end_state, key);
        assert_eq!(end_state.composer.text(), "see ", "{key}");
    }
}

#[test]
fn vim_word_motions_handle_combining_marks_and_unicode_graphemes() {
    let mut state = TuiAppState::oh_my_soup();
    state.set_vim_mode(true);

    // Devanagari with combining marks: `w` advances past the entire first word; `dw` deletes it.
    state.composer.set_text("नमस्ते दुनिया");
    type_keys(&mut state, "0w");
    assert_eq!(
        state.composer.text().get(state.composer.cursor_byte()..),
        Some("दुनिया")
    );
    type_keys(&mut state, "0dw");
    assert_eq!(state.composer.text(), "दुनिया");

    // Decomposed `e` + combining acute accent (`e\u{0301}`) stays one word.
    state.composer.set_text("cafe\u{0301} bar");
    type_keys(&mut state, "0w");
    assert_eq!(
        state.composer.text().get(state.composer.cursor_byte()..),
        Some("bar")
    );
    type_keys(&mut state, "0dw");
    assert_eq!(state.composer.text(), "bar");
}

// ============================================================================
// Item 8: SetupWizard initializes from active settings & guards Confirm scene
// ============================================================================

#[tokio::test]
async fn setup_wizard_initializes_from_active_settings_preserves_unchanged_and_guards_confirm_scene()
 {
    let (mut session, _prompt_rx, worker_rx) = new_session(true, 16);
    let mut worker_rx = worker_rx.expect("worker connected");
    session.state.chrome.theme_name = "light".to_owned();
    session.state.chrome.symbol_preset = SymbolPreset::Ascii;
    session.state.chrome.thinking_effort = ThinkingEffort::Medium;
    session.state.set_vim_mode(true);
    session.state.apply_settings(SettingsSnapshot {
        rows: vec![
            SettingRow::read_only(SettingKey::DefaultProvider, "openai"),
            SettingRow::read_only(SettingKey::DefaultModel, "gpt-5"),
            SettingRow::editable(SettingKey::ThinkingEffort, "medium"),
            SettingRow::editable(SettingKey::ToolPack, "safe"),
        ],
        ..SettingsSnapshot::default()
    });

    // Opening `/setup` initializes EVERY scene from active settings.
    session.state.open_setup_wizard();
    if let Some(Overlay::SetupWizard(wizard)) = session.state.overlay() {
        assert_eq!(wizard.selected_provider(), "openai");
        assert_eq!(wizard.selected_model_id(), "gpt-5");
        assert_eq!(wizard.selected_effort(), ThinkingEffort::Medium);
        assert_eq!(wizard.selected_tool_pack(), "safe");
        assert_eq!(wizard.selected_theme_name(), "light");
        assert_eq!(wizard.selected_symbol_preset(), SymbolPreset::Ascii);
        assert!(wizard.is_vim_enabled());
        assert!(!wizard.has_changes());
    } else {
        panic!("expected SetupWizard");
    }

    // Pressing `Enter` through all 6 scenes without changes does NOT clobber anything!
    for _ in 0..6 {
        let _ = dispatch_terminal_key(&mut session.state, press(KeyCode::Enter));
    }
    assert!(session.state.overlay().is_none());
    assert_eq!(session.state.chrome.theme_name, "light");
    assert_eq!(session.state.chrome.symbol_preset, SymbolPreset::Ascii);
    assert!(session.state.vim.is_enabled());
    assert!(worker_rx.try_recv().is_err());

    // Changing ONLY theme keeps provider/model/effort/tools/symbols/Vim intact!
    session.state.open_setup_wizard();
    for _ in 0..4 {
        dispatch_terminal_key(&mut session.state, press(KeyCode::Enter));
    }
    // Scene 5 (ThemeKeybindings): cycle theme `light` -> `alabaster`.
    dispatch_terminal_key(&mut session.state, press(KeyCode::Right));
    // Scene 5 -> Scene 6 (Confirm).
    dispatch_terminal_key(&mut session.state, press(KeyCode::Enter));
    assert!(matches!(
        session.state.overlay(),
        Some(Overlay::SetupWizard(w)) if w.scene() == SetupWizardScene::Confirm
    ));

    // Held `Enter` repeat on Scene 6 MUST be blocked by the Confirmation answer guard!
    let repeat_enter =
        KeyEvent::new_with_kind(KeyCode::Enter, KeyModifiers::NONE, KeyEventKind::Repeat);
    let backend = TestBackend::new(96, 24);
    let mut terminal = Terminal::new(backend).expect("create test terminal");
    let (input_tx, mut input_rx) = mpsc::channel(16);
    input_tx
        .send(Ok(TerminalInputEvent::Key(repeat_enter)))
        .await
        .unwrap();
    input_tx
        .send(Ok(TerminalInputEvent::Key(press(KeyCode::Enter))))
        .await
        .unwrap();
    drop(input_tx);
    session
        .run_with_input_channel(&mut terminal, &mut input_rx)
        .await
        .unwrap();

    // Wizard MUST STILL BE OPEN on Scene 6 because both Repeat and immediate Enter were blocked!
    assert!(matches!(
        session.state.overlay(),
        Some(Overlay::SetupWizard(w)) if w.scene() == SetupWizardScene::Confirm
    ));
    assert!(worker_rx.try_recv().is_err());

    // Deliberate `Enter` after settle applies ONLY the changed theme while keeping all other
    // settings identical to the active configuration.
    let outcome = dispatch_terminal_key(&mut session.state, press(KeyCode::Enter));
    let KeyDispatchOutcome::Action(TuiAction::CompleteSetup(result)) = outcome else {
        panic!("expected CompleteSetup, got {outcome:?}");
    };
    assert_eq!(result.theme_name, "alabaster");
    assert_eq!(result.provider, "openai");
    assert_eq!(result.model_id, "gpt-5");
    assert_eq!(result.thinking_effort, ThinkingEffort::Medium);
    assert_eq!(result.tool_pack, "safe");
    assert_eq!(result.symbol_preset, SymbolPreset::Ascii);
    assert_eq!(result.keybinding_profile, KeybindingProfile::Vim);
    assert_eq!(result.enabled_modules, Vec::<String>::new());
}

#[test]
fn setup_wizard_treats_not_set_rows_as_unset_and_prefers_in_use_notes() {
    // Case 1: `oms-next` sends `value: "not set"` with `note: Some("in use: <active>")` when
    // config.toml leaves default_provider/default_model unset while running with env/CLI flags.
    let mut state = TuiAppState::oh_my_soup();
    state
        .apply_theme_by_name("light", None)
        .expect("light theme");
    let mut provider_row = SettingRow::read_only(SettingKey::DefaultProvider, "not set");
    provider_row.note = Some("in use: openai".to_owned());
    let mut model_row = SettingRow::read_only(SettingKey::DefaultModel, "Not Set");
    model_row.note = Some("in use: gpt-5".to_owned());
    let mut pack_row = SettingRow::read_only(SettingKey::ToolPack, "NOT SET");
    pack_row.note = Some("In Use: safe".to_owned());
    state.apply_settings(SettingsSnapshot {
        rows: vec![provider_row, model_row, pack_row],
        ..SettingsSnapshot::default()
    });

    state.open_setup_wizard();
    for _ in 0..4 {
        dispatch_terminal_key(&mut state, press(KeyCode::Enter));
    }
    // Change ONLY theme on Scene 5 (`light` -> `alabaster`) and confirm on Scene 6.
    dispatch_terminal_key(&mut state, press(KeyCode::Right));
    dispatch_terminal_key(&mut state, press(KeyCode::Enter));
    let outcome = dispatch_terminal_key(&mut state, press(KeyCode::Enter));
    let KeyDispatchOutcome::Action(TuiAction::CompleteSetup(result)) = outcome else {
        panic!("expected CompleteSetup, got {outcome:?}");
    };
    assert_eq!(result.theme_name, "alabaster");
    assert_eq!(result.provider, "openai");
    assert_eq!(result.auth_env_var, "OPENAI_API_KEY");
    assert_eq!(result.model_id, "gpt-5");
    assert_eq!(result.tool_pack, "safe");

    // Case 2: `"not set"` with `note: None` or an unrelated note falls back to preset defaults,
    // never emitting literal `"not set"` or `"NOT_SET_API_KEY"`.
    let mut state_no_note = TuiAppState::oh_my_soup();
    state_no_note
        .apply_theme_by_name("light", None)
        .expect("light theme");
    let mut unrelated_pack = SettingRow::read_only(SettingKey::ToolPack, "not set");
    unrelated_pack.note = Some("saved in config".to_owned());
    state_no_note.apply_settings(SettingsSnapshot {
        rows: vec![
            SettingRow::read_only(SettingKey::DefaultProvider, "not set"),
            SettingRow::read_only(SettingKey::DefaultModel, "not set"),
            unrelated_pack,
        ],
        ..SettingsSnapshot::default()
    });

    state_no_note.open_setup_wizard();
    for _ in 0..4 {
        dispatch_terminal_key(&mut state_no_note, press(KeyCode::Enter));
    }
    dispatch_terminal_key(&mut state_no_note, press(KeyCode::Right));
    dispatch_terminal_key(&mut state_no_note, press(KeyCode::Enter));
    let outcome_default = dispatch_terminal_key(&mut state_no_note, press(KeyCode::Enter));
    let KeyDispatchOutcome::Action(TuiAction::CompleteSetup(default_res)) = outcome_default else {
        panic!("expected CompleteSetup, got {outcome_default:?}");
    };
    assert_eq!(default_res.provider, "anthropic");
    assert_eq!(default_res.auth_env_var, "ANTHROPIC_API_KEY");
    assert_eq!(default_res.model_id, "claude-sonnet-4-5");
    assert_eq!(default_res.tool_pack, "standard");
}

// ============================================================================
// Item 9: TranscriptSearch exact matches & accurate scroll on tall transcripts
// ============================================================================

#[test]
fn transcript_search_lists_only_exact_matches_and_steps_to_tall_entries_accurately() {
    let mut state = TuiAppState::oh_my_soup();
    state.chrome.show_welcome = false;
    state.push_user_message("EARLY_NEEDLE_TARGET");
    for idx in 1..=10 {
        let tall_body = (0..35)
            .map(|row| format!("filler answer {idx} line {row}"))
            .collect::<Vec<_>>()
            .join("\n");
        state.transcript.push(TranscriptEntry::Assistant {
            turn_id: TurnId::new(idx),
            text: tall_body,
            completed: true,
            finish_reason: None,
        });
    }
    state.transcript.push(TranscriptEntry::Assistant {
        turn_id: TurnId::new(11),
        text: "final index without exact substring and LATE_NEEDLE_TARGET".to_owned(),
        completed: true,
        finish_reason: None,
    });

    // Subsequence-only query `"fix"` ("final index") MUST NOT list non-matching rows!
    state.open_transcript_search();
    type_keys(&mut state, "fix");
    if let Some(Overlay::TranscriptSearch(search)) = state.overlay() {
        assert_eq!(search.visible().len(), 0);
        assert_eq!(search.match_counter_label(), "No matches");
    } else {
        panic!("expected TranscriptSearch");
    }
    dispatch_terminal_key(&mut state, press(KeyCode::Esc));

    // Stepping with `Ctrl+N` across 10 x 35-row answers scrolls accurately to `EARLY_NEEDLE_TARGET`.
    state.scroll_offset = 0;
    let _ = render_oh_my_soup_to_test_buffer(&state, 80, 24);
    state.open_transcript_search();
    type_keys(&mut state, "NEEDLE_TARGET");
    if let Some(Overlay::TranscriptSearch(search)) = state.overlay() {
        assert_eq!(search.visible().len(), 2);
        assert_eq!(search.match_count(), 2);
    }
    // `Ctrl+N` wraps from newest (entry 11) to oldest (entry 0).
    dispatch_terminal_key(&mut state, ctrl('n'));
    let stepped_snap = screen(&state, 80, 24);
    assert!(
        stepped_snap.contains("EARLY_NEEDLE_TARGET"),
        "Ctrl+N must scroll entry 0 into view across tall answers:\n{stepped_snap}"
    );

    // `Esc` restores the pre-search scroll offset cleanly.
    dispatch_terminal_key(&mut state, press(KeyCode::Esc));
    let restored_snap = screen(&state, 80, 24);
    assert!(
        restored_snap.contains("LATE_NEEDLE_TARGET"),
        "Esc must restore pre-search scroll position:\n{restored_snap}"
    );
}

// ============================================================================
// Item 10: Tool presenters use real structured counts & top-level detail keys
// ============================================================================

#[test]
fn tool_presenters_use_real_structured_counts_and_top_level_detail_keys() {
    let reg = oms_frontend_tui::ToolPresenterRegistry::with_builtins();
    let theme = OmsTheme::dark();

    // `grep` with 0 matches ("No matches found.") must NOT say `[1 matches]`.
    let empty_grep = ToolExecutionView {
        logical_call_id: LogicalCallId::new(1),
        tool_name: "grep".to_owned(),
        state: EffectLifecycleState::Completed,
        progress_messages: Vec::new(),
        bytes_processed: None,
        total_bytes: None,
        output_text: vec!["No matches found.".to_owned()],
        details_lines: format_structured_details(&json!({
            "path": ".",
            "pattern": "NONEXISTENT",
            "match_count": 0,
            "matches": []
        })),
        artifacts: Vec::new(),
        is_error: false,
        terminal_summary: Some("completed".to_owned()),
    };
    let grep_card = reg.present(&empty_grep, &theme);
    assert_eq!(grep_card.subtitle, "NONEXISTENT");
    assert_eq!(grep_card.summary_badges, vec!["0 matches".to_owned()]);

    // `glob` with nested `entries[0].path` MUST show top-level `pattern` (not first file path),
    // and `entry_count: 0` must NOT say `[1 files]`.
    let glob_tool = ToolExecutionView {
        logical_call_id: LogicalCallId::new(2),
        tool_name: "glob".to_owned(),
        state: EffectLifecycleState::Completed,
        progress_messages: Vec::new(),
        bytes_processed: None,
        total_bytes: None,
        output_text: vec!["No files matched.".to_owned()],
        details_lines: format_structured_details(&json!({
            "entries": [{ "path": "src/first_file.rs" }],
            "entry_count": 0,
            "path": ".",
            "pattern": "**/*.rs"
        })),
        artifacts: Vec::new(),
        is_error: false,
        terminal_summary: Some("completed".to_owned()),
    };
    let glob_card = reg.present(&glob_tool, &theme);
    assert_eq!(glob_card.subtitle, "**/*.rs");
    assert_eq!(glob_card.summary_badges, vec!["0 files".to_owned()]);

    // `edit` preview with duplicated unified diff text in `output_text` + `details_lines` must
    // report `[+1 -1]`, NEVER `[+2 -2]`.
    let edit_tool = ToolExecutionView {
        logical_call_id: LogicalCallId::new(3),
        tool_name: "edit".to_owned(),
        state: EffectLifecycleState::Completed,
        progress_messages: Vec::new(),
        bytes_processed: None,
        total_bytes: None,
        output_text: vec!["@@ -1,1 +1,1 @@\n-before\n+after".to_owned()],
        details_lines: format_structured_details(&json!({
            "preview_only": true,
            "diff_previews": [{
                "path": "src/lib.rs",
                "added_lines": 1,
                "removed_lines": 1,
                "rendered_unified": "@@ -1,1 +1,1 @@\n-before\n+after"
            }]
        })),
        artifacts: Vec::new(),
        is_error: false,
        terminal_summary: Some("completed".to_owned()),
    };
    let edit_card = reg.present(&edit_tool, &theme);
    assert_eq!(edit_card.subtitle, "src/lib.rs");
    assert_eq!(edit_card.summary_badges, vec!["+1 -1".to_owned()]);

    // Tool without structured counts produces no fabricated count badge.
    let raw_grep = ToolExecutionView {
        logical_call_id: LogicalCallId::new(4),
        tool_name: "grep".to_owned(),
        state: EffectLifecycleState::Completed,
        progress_messages: Vec::new(),
        bytes_processed: None,
        total_bytes: None,
        output_text: vec!["No matches found.".to_owned()],
        details_lines: Vec::new(),
        artifacts: Vec::new(),
        is_error: false,
        terminal_summary: Some("completed".to_owned()),
    };
    assert_eq!(
        reg.present(&raw_grep, &theme).summary_badges,
        Vec::<String>::new()
    );
}

// ============================================================================
// Item 11: 80-col /hotkeys, copy_extractor, link_browser, QUEUE_FULL vim rollback,
// unified status presets at 60 cols, and viewport settings note
// ============================================================================

#[test]
fn hotkeys_overlay_is_readable_at_80_columns_and_includes_editing_session_and_approval_keys() {
    let mut state = TuiAppState::oh_my_soup();
    state.open_hotkeys_overlay();

    // At 80 columns, descriptions are not truncated after ~11 characters (`Alt+M` vs `Alt+P` clear).
    let snap80 = screen(&state, 80, 44);
    assert!(snap80.contains("Open persistent model picker"), "{snap80}");
    assert!(
        snap80.contains("Open temporary session model picker"),
        "{snap80}"
    );

    // Fixed editing, session picker, and approval keys are present and searchable.
    for query in [
        "Ctrl+W",
        "Ctrl+Y",
        "Alt+Y",
        "Ctrl+]",
        "Pin or unpin",
        "Approve once",
    ] {
        state.open_hotkeys_overlay();
        type_keys(&mut state, query);
        let filtered = screen(&state, 80, 16);
        assert!(filtered.contains(query), "missing `{query}`:\n{filtered}");
    }
}

#[test]
fn copy_extractor_omits_status_fallback_and_preserves_quotes_and_link_browser_handles_parens() {
    let transcript = vec![
        TranscriptEntry::Tool(ToolExecutionView {
            logical_call_id: LogicalCallId::new(1),
            tool_name: "shell".to_owned(),
            state: EffectLifecycleState::Failed,
            progress_messages: Vec::new(),
            bytes_processed: None,
            total_bytes: None,
            output_text: Vec::new(),
            details_lines: vec!["exit_code: 1".to_owned()],
            artifacts: Vec::new(),
            is_error: true,
            terminal_summary: Some("completed (error)".to_owned()),
        }),
        TranscriptEntry::Tool(ToolExecutionView {
            logical_call_id: LogicalCallId::new(2),
            tool_name: "shell".to_owned(),
            state: EffectLifecycleState::Denied,
            progress_messages: Vec::new(),
            bytes_processed: None,
            total_bytes: None,
            output_text: Vec::new(),
            details_lines: Vec::new(),
            artifacts: Vec::new(),
            is_error: true,
            terminal_summary: Some("denied (hard=false): policy".to_owned()),
        }),
        TranscriptEntry::Tool(ToolExecutionView {
            logical_call_id: LogicalCallId::new(3),
            tool_name: "shell".to_owned(),
            state: EffectLifecycleState::Completed,
            progress_messages: Vec::new(),
            bytes_processed: None,
            total_bytes: None,
            output_text: Vec::new(),
            details_lines: vec![r#"command: grep -rn "TODO""#.to_owned()],
            artifacts: Vec::new(),
            is_error: false,
            terminal_summary: Some("completed".to_owned()),
        }),
        TranscriptEntry::Assistant {
            turn_id: TurnId::new(1),
            text: "Use arr[0] first, then read [the docs](https://en.wikipedia.org/wiki/Rust_(programming_language))."
                .to_owned(),
            completed: true,
            finish_reason: None,
        },
    ];

    let cmds = CopyExtractorOverlay::from_transcript(&transcript, CopyExtractKind::Command);
    assert_eq!(cmds.visible().len(), 1);
    assert_eq!(cmds.visible()[0].content, r#"grep -rn "TODO""#);

    let links = LinkBrowserOverlay::from_transcript(&transcript);
    assert_eq!(links.visible().len(), 1);
    assert_eq!(links.visible()[0].label, "the docs");
    assert_eq!(
        links.visible()[0].url,
        "https://en.wikipedia.org/wiki/Rust_(programming_language)"
    );

    let mut state = TuiAppState::oh_my_soup();
    state.transcript = transcript;
    state.open_link_browser();
    let link_snap = screen(&state, 100, 18);
    assert!(link_snap.contains("enter show address"), "{link_snap}");
}

#[tokio::test]
async fn queue_full_rollback_restores_vim_mode_and_chrome_flag() {
    let (mut session, _prompt_rx, worker_rx) = new_session(true, 1);
    let _worker_rx = worker_rx.expect("worker connected");

    // Fill the worker channel with capacity 1.
    session.state.composer.set_text("fill queue");
    assert!(
        !session
            .handle_key_event(press(KeyCode::Enter))
            .await
            .unwrap()
    );

    assert!(!session.state.vim.is_enabled());
    assert!(!session.state.chrome.vim_mode);

    // `Alt+V` fails to enqueue (`QUEUE_FULL`) and MUST roll back BOTH `vim` and `chrome.vim_mode`!
    assert!(!session.handle_key_event(alt('v')).await.unwrap());
    assert!(!session.state.vim.is_enabled());
    assert!(!session.state.chrome.vim_mode);
    assert!(matches!(
        session.state.transcript.last(),
        Some(TranscriptEntry::Notice { code, .. }) if code == "QUEUE_FULL"
    ));
}

#[test]
fn status_bar_unified_preset_keeps_model_visible_at_60_columns_with_vim_mode_enabled() {
    let theme = OmsTheme::dark();
    let input = StatusBarInput {
        model_label: "claude-sonnet-4-5",
        thinking_effort: ThinkingEffort::High,
        cwd_display: "/home/ada/oms",
        home_dir: Some("/home/ada"),
        git_branch: Some("main"),
        git_dirty: false,
        context_used_tokens: 16_000,
        context_window_tokens: 128_000,
        turn_running: false,
        awaiting_approval: false,
        approval: ApprovalIndicator::Default,
        elapsed_secs: 0,
        now_ms: 0,
        unused_gauge_color: theme.border,
    };
    let registry = StatusSegmentRegistry::default();
    let meta_vim = StatusSegmentMetadata {
        vim_badge: Some("NORMAL".to_owned()),
        ..StatusSegmentMetadata::default()
    };

    let rendered = render_status_bar_with_preset(
        &theme,
        &input,
        StatusAttachment::TopBorder,
        54, // 60-col Box fill width (`60 - 6`)
        StatusBarPreset::Default,
        &registry,
        &meta_vim,
    );
    let text: String = rendered
        .spans
        .iter()
        .map(|sp| sp.content.as_ref())
        .collect();
    assert!(text.contains("[NORMAL]"), "{text}");
    assert!(
        text.contains("claude-sonnet-4-5"),
        "model must survive longer than folder at 60 cols with Vim on:\n{text}"
    );

    // Settings description for ViewportMode notes when changes take effect.
    let desc = SettingKey::ViewportMode.description();
    assert!(
        desc.contains("next start") && desc.contains("Ctrl+G"),
        "{desc}"
    );
    assert_eq!(ViewportMode::Inline.as_str(), "inline");
}
