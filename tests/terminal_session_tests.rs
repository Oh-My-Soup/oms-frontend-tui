//! The interactive session: keys, drafts, pastes, queued requests and approval prompts.

#![allow(clippy::let_underscore_must_use, reason = "test code")]

use std::{sync::Arc, time::Duration};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};
use oms_contracts::{
    ApprovalDecision, ApprovalRequest, ApprovalSeverity, ArtifactDigest, AuthorizationBinding,
    BranchId, CapabilityEpoch, CapabilitySpec, ContentDigest, EngineEvent, FsConstraints,
    HOST_FILESYSTEM_HANDLE, LeaseEpoch, LogicalCallId, PolicyEpoch, ProviderFinishReason,
    ResourceHandleId, RunId, SessionId, SpeculationClass, TurnId,
};
use oms_frontend_tui::{
    ApprovalChoice, ApprovalDismissReason, ApprovalIndicator, ApprovalLifecycleEvent,
    ComposerEditor, ComposerShapeId, InteractiveRuntimeUpdate, InteractiveTuiSession,
    KeyDispatchOutcome, NoticeLevel, OmsTheme, RenderedComposer, SlashCommandEffect,
    StatusBarInput, TerminalInputEvent, ThinkingEffort, TranscriptEntry, TrustedTuiApprovalChannel,
    TuiAppState, UiChromeConfig, WorkerRequest, buffer_to_string, dispatch_terminal_key,
    render_composer, render_composer_in_height, render_oh_my_soup_frame,
    render_oh_my_soup_to_test_buffer, render_to_test_buffer, sanitize_pasted_text,
};
use oms_sdk::TrustedApprovalChannel;
use ratatui::{Terminal, backend::TestBackend};
use tokio::sync::mpsc;
use unicode_width::UnicodeWidthStr;

fn key_with(code: KeyCode, modifiers: KeyModifiers, kind: KeyEventKind) -> KeyEvent {
    KeyEvent {
        code,
        modifiers,
        kind,
        state: KeyEventState::NONE,
    }
}

fn press(code: KeyCode) -> KeyEvent {
    key_with(code, KeyModifiers::NONE, KeyEventKind::Press)
}

fn ctrl(ch: char) -> KeyEvent {
    key_with(
        KeyCode::Char(ch),
        KeyModifiers::CONTROL,
        KeyEventKind::Press,
    )
}

fn sample_approval_request(approval_id: &str) -> ApprovalRequest {
    ApprovalRequest {
        approval_id: approval_id.to_owned(),
        severity: ApprovalSeverity::High,
        summary: "Write workspace file src/lib.rs".to_owned(),
        requested_capabilities: vec![CapabilitySpec::FsRead {
            root_handle: ResourceHandleId::new("workspace").unwrap(),
            subpath: None,
            constraints: FsConstraints {
                max_read_bytes: Some(65_536),
                allow_list_dir: true,
                allow_subdirectories: true,
                allowed_extensions: vec![],
            },
        }],
        binding: AuthorizationBinding {
            module_digest: ArtifactDigest::sha256_of(b"oms-tool-files"),
            tool_id: "fs_write".to_owned(),
            finalized_op_digest: ContentDigest::sha256_of(b"write:src/lib.rs"),
            resolved_resource_ids: vec![ResourceHandleId::new("workspace").unwrap()],
            logical_call_id: LogicalCallId::new(19),
            session_id: SessionId::new(1),
            branch_id: BranchId::new(1),
            lease_epoch: LeaseEpoch::new(3),
            policy_epoch: PolicyEpoch::new(2),
            capability_epoch: CapabilityEpoch::new(4),
        },
        speculation_class: SpeculationClass::None,
    }
}

fn sample_status<'a>(theme: &OmsTheme) -> StatusBarInput<'a> {
    StatusBarInput {
        model_label: "test-model",
        thinking_effort: ThinkingEffort::High,
        cwd_display: "~",
        home_dir: None,
        git_branch: None,
        git_dirty: false,
        context_used_tokens: 0,
        context_window_tokens: 131_072,
        turn_running: false,
        awaiting_approval: false,
        approval: ApprovalIndicator::Default,
        elapsed_secs: 0,
        now_ms: 0,
        unused_gauge_color: theme.border,
    }
}

#[test]
fn backspace_normalization_readline_shortcuts_repeat_release_and_control_filtering() {
    let mut state = TuiAppState::oh_my_soup();

    // Backspace on empty composer is a safe no-op
    dispatch_terminal_key(&mut state, press(KeyCode::Backspace));
    dispatch_terminal_key(&mut state, press(KeyCode::Char('\u{8}')));
    dispatch_terminal_key(&mut state, press(KeyCode::Char('\u{7f}')));
    dispatch_terminal_key(&mut state, ctrl('h'));
    assert_eq!(state.composer.text(), "");

    // Type "abcdef"
    for ch in "abcdef".chars() {
        dispatch_terminal_key(&mut state, press(KeyCode::Char(ch)));
    }
    assert_eq!(state.composer.text(), "abcdef");

    // Raw 0x08 (BS / CSI-u 8), raw 0x7f (DEL / CSI-u 127), Ctrl+H, and KeyCode::Backspace all delete backward
    dispatch_terminal_key(&mut state, press(KeyCode::Char('\u{8}')));
    assert_eq!(state.composer.text(), "abcde");

    dispatch_terminal_key(&mut state, press(KeyCode::Char('\u{7f}')));
    assert_eq!(state.composer.text(), "abcd");

    dispatch_terminal_key(&mut state, ctrl('h'));
    assert_eq!(state.composer.text(), "abc");

    // CSI-u 127 & 8 delivered with CONTROL/SHIFT variants or Repeat kind also delete backward
    dispatch_terminal_key(
        &mut state,
        key_with(
            KeyCode::Char('\u{7f}'),
            KeyModifiers::NONE,
            KeyEventKind::Repeat,
        ),
    );
    assert_eq!(state.composer.text(), "ab");

    dispatch_terminal_key(
        &mut state,
        key_with(
            KeyCode::Char('\u{8}'),
            KeyModifiers::CONTROL,
            KeyEventKind::Press,
        ),
    );
    assert_eq!(state.composer.text(), "a");

    // KeyEventKind::Release MUST be ignored!
    dispatch_terminal_key(
        &mut state,
        key_with(
            KeyCode::Backspace,
            KeyModifiers::NONE,
            KeyEventKind::Release,
        ),
    );
    assert_eq!(state.composer.text(), "a");

    // KeyEventKind::Repeat on Backspace MUST work!
    dispatch_terminal_key(
        &mut state,
        key_with(KeyCode::Backspace, KeyModifiers::NONE, KeyEventKind::Repeat),
    );
    assert_eq!(state.composer.text(), "");

    // Middle-of-text backspace and forward Delete
    state.composer.set_text("hello world");
    for _ in 0..5 {
        dispatch_terminal_key(&mut state, press(KeyCode::Left));
    }
    // Cursor right before 'w': "hello |world"
    dispatch_terminal_key(&mut state, press(KeyCode::Backspace));
    assert_eq!(state.composer.text(), "helloworld");
    dispatch_terminal_key(&mut state, press(KeyCode::Delete));
    assert_eq!(state.composer.text(), "helloorld");

    // Backspace across newline joins lines
    state.composer.set_text("line1");
    dispatch_terminal_key(&mut state, ctrl('j')); // works in every terminal
    assert_eq!(state.composer.text(), "line1\n");
    dispatch_terminal_key(&mut state, press(KeyCode::Backspace));
    assert_eq!(state.composer.text(), "line1");

    // Ctrl+W, Ctrl+Backspace, Alt+Backspace delete preceding word
    state.composer.set_text("one two three four");
    dispatch_terminal_key(&mut state, ctrl('w'));
    assert_eq!(state.composer.text(), "one two three ");
    dispatch_terminal_key(
        &mut state,
        key_with(
            KeyCode::Backspace,
            KeyModifiers::CONTROL,
            KeyEventKind::Press,
        ),
    );
    assert_eq!(state.composer.text(), "one two ");
    dispatch_terminal_key(
        &mut state,
        key_with(KeyCode::Backspace, KeyModifiers::ALT, KeyEventKind::Press),
    );
    assert_eq!(state.composer.text(), "one ");

    // Ctrl+K kills to end of line without eating following lines
    state.composer.set_text("alpha beta\ngamma");
    dispatch_terminal_key(&mut state, press(KeyCode::Home));
    // Move to line 1 col 5 ("alpha| beta\ngamma")
    state.composer.set_text("alpha beta\ngamma");
    for _ in 0..11 {
        dispatch_terminal_key(&mut state, press(KeyCode::Left));
    }
    dispatch_terminal_key(&mut state, ctrl('k'));
    assert_eq!(state.composer.text(), "alpha\ngamma");

    // Raw C0/C1 control chars NEVER pollute the draft
    state.composer.set_text("clean");
    for bad in ['\u{0}', '\u{1}', '\u{1b}', '\u{9b}'] {
        dispatch_terminal_key(&mut state, press(KeyCode::Char(bad)));
    }
    assert_eq!(state.composer.text(), "clean");

    // Ctrl+M submits like Enter
    let outcome = dispatch_terminal_key(&mut state, ctrl('m'));
    assert_eq!(
        outcome,
        KeyDispatchOutcome::PromptSubmit("clean".to_owned())
    );
    assert!(state.composer.is_empty());
}

#[test]
fn grapheme_cluster_unicode_editing_zwj_combining_skin_tone_and_flags() {
    let mut editor = ComposerEditor::new();
    // Combining acute, ZWJ family emoji, skin-tone thumbs up, regional indicator flag
    editor.set_text("e\u{0301}👨‍👩‍👧‍👦👍🏽🇺🇸");

    // Single backspace removes the ENTIRE US flag grapheme cluster
    editor.backspace();
    assert_eq!(editor.text(), "e\u{0301}👨‍👩‍👧‍👦👍🏽");

    // Single backspace removes the ENTIRE skin-tone thumbs-up cluster
    editor.backspace();
    assert_eq!(editor.text(), "e\u{0301}👨‍👩‍👧‍👦");

    // Move left steps over the ENTIRE ZWJ family cluster in ONE move_left!
    editor.move_left();
    assert_eq!(editor.cursor_byte(), "e\u{0301}".len());

    // Forward delete removes the ENTIRE ZWJ family cluster in ONE delete_char!
    editor.delete_char();
    assert_eq!(editor.text(), "e\u{0301}");

    // Single backspace removes BOTH 'e' and U+0301 combining acute accent!
    editor.backspace();
    assert_eq!(editor.text(), "");

    // Word delete removes whole emoji words cleanly
    editor.set_text("hello 👨‍👩‍👧‍👦");
    editor.delete_word_backward();
    assert_eq!(editor.text(), "hello ");

    // Cursor positioning matches grapheme display widths consistently (no drift on ZWJ/combining)
    let theme = OmsTheme::dark();
    let status = sample_status(&theme);
    editor.set_text("e\u{0301}👍🏽");
    let rendered = render_composer(&theme, ComposerShapeId::Box, &editor, &status, 40);
    // Box text_col_offset = 3; width("e\u{0301}") = 1, width("👍🏽") = 2 => col = 3 + 3 = 6
    assert_eq!(rendered.cursor_pos, Some((6, 1)));
}

#[test]
fn soft_wrap_boundary_and_full_row_trailing_caret() {
    let theme = OmsTheme::dark();
    let status = sample_status(&theme);
    // In `Box` shape with width = 12: content_width = 12 - 6 = 6, text_col_offset = 3, first_text_row = 1.
    let width = 12;

    // 1. Caret at end of an EXACTLY FULL visual row ("abcdef" == 6 cols) opens a real next row (row+1, col 0)
    let mut editor = ComposerEditor::new();
    editor.set_text("abcdef");
    let rendered = render_composer(&theme, ComposerShapeId::Box, &editor, &status, width);
    assert_eq!(
        rendered.lines.len(),
        3,
        "expected top chrome + 2 body rows when caret trails an exact full row"
    );
    assert_eq!(
        rendered.cursor_pos,
        Some((3, 2)),
        "trailing caret after exact full row must sit on next row col 0 (offset 3), not clamp on 'f' or border"
    );

    // 2. Caret moved left onto 'f' stays on row 0 col 5 (offset 3 + 5 = 8) without opening extra blank row
    editor.move_left();
    let rendered_on_f = render_composer(&theme, ComposerShapeId::Box, &editor, &status, width);
    assert_eq!(rendered_on_f.lines.len(), 2);
    assert_eq!(rendered_on_f.cursor_pos, Some((8, 1)));

    // 3. Caret positioned at soft-wrap boundary on 'g' in "abcdefg" lands at (row 1, col 0) BEFORE wrapping drift
    editor.set_text("abcdefg");
    editor.move_left(); // now on 'g' (byte 6)
    let rendered_on_g = render_composer(&theme, ComposerShapeId::Box, &editor, &status, width);
    assert_eq!(rendered_on_g.lines.len(), 3);
    assert_eq!(rendered_on_g.cursor_pos, Some((3, 2)));

    // 4. Wide CJK character forced to wrap ("abcde你", width 5 + 2 > 6) places caret on row 1 col 0 when on '你'
    editor.set_text("abcde你");
    editor.move_left(); // cursor on '你'
    let rendered_cjk = render_composer(&theme, ComposerShapeId::Box, &editor, &status, width);
    assert_eq!(rendered_cjk.lines.len(), 3);
    assert_eq!(rendered_cjk.cursor_pos, Some((3, 2)));
}

#[test]
fn tall_draft_keeps_top_and_bottom_chrome_visible_and_scrolls_caret_into_viewport() {
    let theme = OmsTheme::dark();
    let status = sample_status(&theme);
    let mut editor = ComposerEditor::new();
    let draft = (0..25)
        .map(|i| format!("draft-line-{i:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    editor.set_text(draft);

    // 1. Constrained Claude shape (1 top chrome + 2 bottom chrome) in height 7 -> 4 visible draft rows
    let claude = render_composer_in_height(
        &theme,
        ComposerShapeId::Claude,
        &editor,
        &status,
        80,
        Some(7),
    );
    assert_eq!(claude.lines.len(), 7);
    let claude_text: String = claude
        .lines
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    // Top rule chip (`131K`), caret line (`draft-line-24`), and bottom status (`test-model`) MUST all be visible!
    assert!(claude_text.contains("131K"), "{claude_text}");
    assert!(claude_text.contains("draft-line-24"), "{claude_text}");
    assert!(claude_text.contains("test-model"), "{claude_text}");
    let (_, cy) = claude.cursor_pos.expect("cursor visible");
    assert_eq!(cy, 4, "caret on last visible body row (1 top + 3)");

    // 2. Full frame render in a short 10-row terminal with `Box` shape keeps top chrome, bottom border, and cursor!
    let mut state = TuiAppState::oh_my_soup();
    state.chrome.composer_shape = ComposerShapeId::Box;
    state.composer = editor.clone();

    let mut terminal = Terminal::new(TestBackend::new(80, 10)).unwrap();
    terminal
        .draw(|frame| render_oh_my_soup_frame(frame, &state))
        .unwrap();
    let snap = buffer_to_string(terminal.backend().buffer());
    assert!(snap.contains("╭──"), "missing Box top chrome:\n{snap}");
    assert!(
        snap.contains("╰─ draft-line-24"),
        "missing Box merged bottom chrome & caret line:\n{snap}"
    );
    let cursor = terminal.get_cursor_position().unwrap();
    assert!(
        cursor.y < 10 && cursor.y >= 1,
        "cursor must stay inside visible composer viewport, got {cursor:?}"
    );

    // 3. Move caret all the way to line 0 -> viewport scrolls back to show draft-line-00 and keeps chrome!
    for _ in 0..500 {
        state.composer.move_left();
    }
    terminal
        .draw(|frame| render_oh_my_soup_frame(frame, &state))
        .unwrap();
    let snap_top = buffer_to_string(terminal.backend().buffer());
    assert!(snap_top.contains("╭──"), "{snap_top}");
    assert!(snap_top.contains("draft-line-00"), "{snap_top}");
    assert!(snap_top.contains("╰─ "), "{snap_top}");
    let cursor_top = terminal.get_cursor_position().unwrap();
    assert_eq!(
        cursor_top.y, 1,
        "caret on line 0 should sit right below top chrome"
    );
}

#[tokio::test]
async fn multiline_paste_normalizes_sanitizes_never_submits_and_never_approves_modal() {
    let (_ch, driver, _untrusted) =
        TrustedTuiApprovalChannel::new_isolated(8, Duration::from_secs(2));
    let (_update_tx, update_rx) = mpsc::channel(8);
    let (prompt_tx, mut prompt_rx) = mpsc::channel(8);

    let mut session =
        InteractiveTuiSession::new(UiChromeConfig::default(), driver, update_rx, prompt_tx);

    // Pure sanitizer check
    assert_eq!(
        sanitize_pasted_text("a\r\nb\rc\td\x1b[31m!\x1b[0m\u{202E}\x07"),
        "a\nb\nc    d!"
    );

    // Multiline paste inserts atomically without submitting on newlines
    let quit = session
        .handle_input_event(TerminalInputEvent::Paste(
            "first line\r\nsecond line\rthird\tline\x1b]52;c;ZXZpbA==\x07".to_owned(),
        ))
        .await
        .unwrap();
    assert!(!quit);
    assert_eq!(
        session.state.composer.text(),
        "first line\nsecond line\nthird    line"
    );
    assert!(
        prompt_rx.try_recv().is_err(),
        "pasted newlines MUST NEVER auto-submit!"
    );

    // R16: pasted text MUST NEVER drive or resolve an active approval modal!
    session
        .state
        .show_approval_modal(sample_approval_request("appr-paste-guard"));
    session
        .handle_input_event(TerminalInputEvent::PastedKey(press(KeyCode::Char('y'))))
        .await
        .unwrap();
    session.handle_paste("y\n");
    assert!(
        session.state.approval_modal.is_some(),
        "paste MUST NOT dismiss or approve active R16 approval modal"
    );
    assert_eq!(
        session.state.composer.text(),
        "first line\nsecond line\nthird    line",
        "paste while approval modal is open must not mutate composer either"
    );
}

#[tokio::test]
async fn nonblocking_full_queue_retains_draft_and_unified_worker_fifo_ordering() {
    // Part A: Full queue (capacity 1) never blocks UI, retains draft, emits QUEUE_FULL, and allows Ctrl+C quit!
    let (_ch, driver, _untrusted) =
        TrustedTuiApprovalChannel::new_isolated(8, Duration::from_secs(2));
    let (_update_tx, update_rx) = mpsc::channel(8);
    let (legacy_prompt_tx, _legacy_prompt_rx) = mpsc::channel(8);
    let (worker_tx, mut worker_rx) = mpsc::channel::<WorkerRequest>(1);

    let mut session = InteractiveTuiSession::new(
        UiChromeConfig::default(),
        driver,
        update_rx,
        legacy_prompt_tx,
    )
    .with_worker_request_tx(worker_tx);

    // Fill queue capacity (1) with first prompt
    session.state.composer.set_text("first prompt");
    assert!(
        !session
            .handle_key_event(press(KeyCode::Enter))
            .await
            .unwrap()
    );

    // Submit second prompt while queue is FULL: must return immediately without blocking!
    session.state.composer.set_text("precious unsent draft");
    let before_entries = session.state.transcript.len();
    let res = tokio::time::timeout(
        Duration::from_millis(100),
        session.handle_key_event(press(KeyCode::Enter)),
    )
    .await
    .expect("handle_key_event MUST NEVER block when worker queue is full")
    .unwrap();
    assert!(!res);

    // Draft retained in composer!
    assert_eq!(session.state.composer.text(), "precious unsent draft");
    // Optimistic User message was NOT left in transcript; instead a QUEUE_FULL warning notice was added!
    assert_eq!(session.state.transcript.len(), before_entries + 1);
    assert!(matches!(
        session.state.transcript.last(),
        Some(TranscriptEntry::Notice {
            level: NoticeLevel::Warning,
            code,
            ..
        }) if code == "QUEUE_FULL"
    ));

    // First Ctrl+C clears the retained draft (P0-21), second Ctrl+C quits immediately even while
    // the worker queue is completely full!
    assert!(!session.handle_key_event(ctrl('c')).await.unwrap());
    assert!(session.state.composer.is_empty());
    assert!(session.handle_key_event(ctrl('c')).await.unwrap());
    assert_eq!(
        worker_rx.try_recv().ok(),
        Some(WorkerRequest::Prompt("first prompt".to_owned()))
    );

    // Part B: Unified WorkerRequest FIFO ordering + Shift+Tab routing
    let (_ch2, driver2, _untrusted2) =
        TrustedTuiApprovalChannel::new_isolated(8, Duration::from_secs(2));
    let (_update_tx2, update_rx2) = mpsc::channel(8);
    let (legacy_prompt_tx2, _legacy_prompt_rx2) = mpsc::channel(8);
    let (fifo_sender, mut fifo_receiver) = mpsc::channel::<WorkerRequest>(8);

    let chrome = UiChromeConfig {
        thinking_effort: ThinkingEffort::High,
        ..UiChromeConfig::default()
    };
    let mut session2 = InteractiveTuiSession::new(chrome, driver2, update_rx2, legacy_prompt_tx2)
        .with_worker_request_tx(fifo_sender);

    // 1. Prompt
    session2.state.composer.set_text("msg 1");
    session2
        .handle_key_event(press(KeyCode::Enter))
        .await
        .unwrap();

    // 2. Shift+Tab: routes `/model xhigh` to worker WITHOUT mutating local chrome prematurely!
    session2
        .handle_key_event(press(KeyCode::BackTab))
        .await
        .unwrap();
    assert_eq!(
        session2.state.chrome.thinking_effort,
        ThinkingEffort::High,
        "local chrome must wait for runtime confirmation instead of mutating silently"
    );

    // 3. Slash command `/status`
    session2.state.composer.set_text("/status");
    session2
        .handle_key_event(press(KeyCode::Enter))
        .await
        .unwrap();

    // 4. Prompt 2
    session2.state.composer.set_text("msg 2");
    session2
        .handle_key_event(press(KeyCode::Enter))
        .await
        .unwrap();

    // Verify exact FIFO order across prompts and commands!
    assert_eq!(
        fifo_receiver.try_recv().ok(),
        Some(WorkerRequest::Prompt("msg 1".to_owned()))
    );
    assert_eq!(
        fifo_receiver.try_recv().ok(),
        Some(WorkerRequest::Command("/model xhigh".to_owned()))
    );
    assert_eq!(
        fifo_receiver.try_recv().ok(),
        Some(WorkerRequest::Command("/status".to_owned()))
    );
    assert_eq!(
        fifo_receiver.try_recv().ok(),
        Some(WorkerRequest::Prompt("msg 2".to_owned()))
    );

    // Standalone `dispatch_terminal_key` (non-delegated) still cycles local chrome directly
    let mut standalone = TuiAppState::oh_my_soup();
    standalone.chrome.thinking_effort = ThinkingEffort::High;
    assert_eq!(
        dispatch_terminal_key(&mut standalone, press(KeyCode::BackTab)),
        KeyDispatchOutcome::None
    );
    assert_eq!(standalone.chrome.thinking_effort, ThinkingEffort::Xhigh);
}

#[test]
fn reasoning_delta_and_turn_failed_clear_working_state_while_error_does_not() {
    let mut state = TuiAppState::oh_my_soup();
    state.chrome.show_welcome = false;
    let sid = SessionId::initial();
    let rid = RunId::initial();
    let tid = TurnId::initial();

    state.apply_event(&EngineEvent::TurnStarted {
        session_id: sid,
        run_id: rid,
        turn_id: tid,
    });
    assert_eq!(state.dock.active_turn_id, Some(tid));
    assert_eq!(state.dock.active_run_id, Some(rid));
    assert!(state.chrome.turn_started_at_ms.is_some());

    // AssistantReasoningDelta streams thinking trace into `thinking_traces`
    state.apply_event(&EngineEvent::AssistantReasoningDelta {
        session_id: sid,
        run_id: rid,
        turn_id: tid,
        delta: "Analyzing safety invariants...".to_owned(),
    });
    assert_eq!(
        state.assistant_thinking_text(tid),
        Some("Analyzing safety invariants...")
    );
    assert!(state.thinking_traces[&tid].tokens > 0);

    // Generic EngineEvent::Error / Warning MUST NOT prematurely clear the active turn!
    state.apply_event(&EngineEvent::Warning {
        code: "RATE_LIMIT_RETRY".to_owned(),
        message: "retrying backoff".to_owned(),
    });
    state.apply_event(&EngineEvent::Error {
        code: "TRANSIENT_WARN".to_owned(),
        message: "recoverable stream glitch".to_owned(),
    });
    assert_eq!(state.dock.active_turn_id, Some(tid));
    assert_eq!(state.dock.active_run_id, Some(rid));
    assert!(state.chrome.turn_started_at_ms.is_some());

    let working_snap = buffer_to_string(&render_oh_my_soup_to_test_buffer(&state, 100, 20));
    assert!(working_snap.contains("Working…"), "{working_snap}");

    // EngineEvent::TurnFailed clears active turn/run/timer, updates status, and pushes Error notice!
    state.apply_event(&EngineEvent::TurnFailed {
        session_id: sid,
        run_id: rid,
        turn_id: tid,
        code: "PROVIDER_UNAVAILABLE".to_owned(),
        message: "upstream 503 service unavailable".to_owned(),
    });
    assert_eq!(state.dock.active_turn_id, None);
    assert_eq!(state.dock.active_run_id, None);
    assert_eq!(state.chrome.turn_started_at_ms, None);
    assert_eq!(state.dock.status_label, "Failed: PROVIDER_UNAVAILABLE");
    assert!(matches!(
        state.transcript.last(),
        Some(TranscriptEntry::Notice {
            level: NoticeLevel::Error,
            code,
            message,
        }) if code == "PROVIDER_UNAVAILABLE" && message == "upstream 503 service unavailable"
    ));

    let failed_snap = buffer_to_string(&render_oh_my_soup_to_test_buffer(&state, 100, 20));
    assert!(
        !failed_snap.contains("Working…"),
        "Working… shimmer must stop after TurnFailed:\n{failed_snap}"
    );
}

#[tokio::test]
async fn run_with_input_channel_handles_paste_resize_and_turn_failed_stream() {
    let (_ch, driver, _untrusted) =
        TrustedTuiApprovalChannel::new_isolated(8, Duration::from_secs(2));
    let (update_tx, update_rx) = mpsc::channel(16);
    let (prompt_tx, mut prompt_rx) = mpsc::channel(8);
    let (input_tx, mut input_rx) = mpsc::channel(32);

    let chrome = UiChromeConfig {
        show_welcome: false,
        ..UiChromeConfig::default()
    };
    let mut session = InteractiveTuiSession::new(chrome, driver, update_rx, prompt_tx)
        .with_frame_interval(Duration::from_millis(12));

    let sid = SessionId::initial();
    let rid = RunId::initial();
    let tid = TurnId::initial();
    update_tx
        .send(InteractiveRuntimeUpdate::Engine(EngineEvent::TurnStarted {
            session_id: sid,
            run_id: rid,
            turn_id: tid,
        }))
        .await
        .unwrap();
    update_tx
        .send(InteractiveRuntimeUpdate::Engine(EngineEvent::TurnFailed {
            session_id: sid,
            run_id: rid,
            turn_id: tid,
            code: "E_FAIL".to_owned(),
            message: "turn aborted".to_owned(),
        }))
        .await
        .unwrap();

    let feeder = tokio::spawn(async move {
        input_tx
            .send(Ok(TerminalInputEvent::Paste("lineA\r\nlineB".to_owned())))
            .await
            .unwrap();
        input_tx
            .send(Ok(TerminalInputEvent::Resize(90, 28)))
            .await
            .unwrap();
        input_tx
            .send(Ok(TerminalInputEvent::Key(press(KeyCode::Enter))))
            .await
            .unwrap();
        input_tx
            .send(Ok(TerminalInputEvent::Key(ctrl('c'))))
            .await
            .unwrap();
    });

    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    tokio::time::timeout(
        Duration::from_secs(2),
        session.run_with_input_channel(&mut terminal, &mut input_rx),
    )
    .await
    .expect("run_with_input_channel must exit promptly on Ctrl+C")
    .unwrap();
    feeder.await.unwrap();

    assert_eq!(prompt_rx.try_recv().ok().as_deref(), Some("lineA\nlineB"));
    assert_eq!(session.state.dock.active_turn_id, None);
    assert_eq!(session.state.dock.status_label, "Failed: E_FAIL");
}

#[tokio::test]
async fn approval_timeout_and_cancellation_dismiss_modal_and_release_keyboard() {
    let (channel, driver, _untrusted) =
        TrustedTuiApprovalChannel::new_isolated(8, Duration::from_millis(60));
    let channel = Arc::new(channel);
    let (_update_tx, update_rx) = mpsc::channel(8);
    let (prompt_tx, _prompt_rx) = mpsc::channel(8);

    let mut session =
        InteractiveTuiSession::new(UiChromeConfig::default(), driver, update_rx, prompt_tx);

    // 1. Timeout dismisses modal automatically and releases keyboard input back to composer!
    let ch_clone = Arc::clone(&channel);
    let req = sample_approval_request("appr-timeout-1");
    let task = tokio::spawn(async move { ch_clone.request_approval(req).await });

    tokio::time::sleep(Duration::from_millis(15)).await;
    session.drain_pending_updates(3_100);
    assert!(session.state.approval_modal.is_some());

    // Mismatched dismissal id MUST NOT close the active modal
    assert!(!session.state.dismiss_approval_modal("appr-wrong-id"));
    assert!(session.state.approval_modal.is_some());

    // While modal is open, typing 'z' is intercepted and does NOT enter the composer
    session
        .handle_key_event(press(KeyCode::Char('z')))
        .await
        .unwrap();
    assert_eq!(session.state.composer.text(), "");

    // Wait for timeout -> fail-closed Denied + Expired lifecycle dismissal!
    let decision = task.await.unwrap().unwrap();
    assert!(matches!(decision, ApprovalDecision::Denied { .. }));

    session.drain_pending_updates(3_200);
    assert!(
        session.state.approval_modal.is_none(),
        "timed-out approval modal MUST vanish automatically"
    );
    // Keyboard is immediately freed for composer typing!
    session
        .handle_key_event(press(KeyCode::Char('z')))
        .await
        .unwrap();
    assert_eq!(session.state.composer.text(), "z");

    // 2. Cancellation (dropped future) also emits Dismissed { Cancelled }!
    let (channel2, mut driver2, _untrusted2) =
        TrustedTuiApprovalChannel::new_isolated(8, Duration::from_secs(30));
    let channel2 = Arc::new(channel2);
    let requester = Arc::clone(&channel2);
    let req2 = sample_approval_request("appr-cancel-2");
    let cancel_task = tokio::spawn(async move { requester.request_approval(req2).await });

    let ev1 = driver2.next_lifecycle_event().await.unwrap();
    assert!(matches!(
        ev1,
        ApprovalLifecycleEvent::Requested(ref request) if request.approval_id == "appr-cancel-2"
    ));

    cancel_task.abort();
    let _ = cancel_task.await;

    let ev2 = tokio::time::timeout(Duration::from_millis(200), driver2.next_lifecycle_event())
        .await
        .expect("cancellation must emit lifecycle dismissal")
        .unwrap();
    assert_eq!(
        ev2,
        ApprovalLifecycleEvent::Dismissed {
            approval_id: "appr-cancel-2".to_owned(),
            reason: ApprovalDismissReason::Cancelled,
        }
    );
}

#[test]
fn history_navigation_preserves_and_restores_unsent_draft_and_detaches_on_edit() {
    let mut editor = ComposerEditor::new();
    editor.set_text("first sent");
    assert_eq!(editor.take_submission(), "first sent");
    editor.set_text("second sent");
    assert_eq!(editor.take_submission(), "second sent");

    // Compose unsent draft with cursor in the middle ("unsent |draft")
    editor.set_text("unsent draft");
    for _ in 0..5 {
        editor.move_left();
    }
    let saved_cursor = editor.cursor_byte();
    assert_eq!(saved_cursor, 7);

    // Up twice through history
    editor.history_prev();
    assert_eq!(editor.text(), "second sent");
    editor.history_prev();
    assert_eq!(editor.text(), "first sent");

    // Down twice -> restores BOTH unsent draft AND exact cursor offset!
    editor.history_next();
    assert_eq!(editor.text(), "second sent");
    editor.history_next();
    assert_eq!(editor.text(), "unsent draft");
    assert_eq!(editor.cursor_byte(), saved_cursor);

    // Editing a recalled history entry detaches from history so Down doesn't discard the edit
    editor.history_prev();
    assert_eq!(editor.text(), "second sent");
    editor.insert_char('!');
    assert_eq!(editor.text(), "second sent!");
    editor.history_next();
    assert_eq!(editor.text(), "second sent!");
}

#[test]
fn scroll_offset_clamps_to_layout_max_scroll_and_updates_on_resize() {
    let mut state = TuiAppState::oh_my_soup();
    state.chrome.show_welcome = false;
    for i in 0..12 {
        state.push_user_message(format!("Message number {i}"));
    }

    // Initial render at height 12 establishes exact `last_max_scroll`
    let _ = render_oh_my_soup_to_test_buffer(&state, 60, 12);
    let max_scroll = state.last_max_scroll().expect("layout records max_scroll");
    assert!(max_scroll > 0);

    // Press PageUp 50 times -> scroll_offset MUST clamp at max_scroll instead of accumulating to 400!
    for _ in 0..50 {
        dispatch_terminal_key(&mut state, press(KeyCode::PageUp));
    }
    assert_eq!(state.scroll_offset, max_scroll);

    // A SINGLE PageDown scrolls immediately down by 8 (or to 0 if max_scroll < 8)
    dispatch_terminal_key(&mut state, press(KeyCode::PageDown));
    assert_eq!(state.scroll_offset, max_scroll.saturating_sub(8));

    // Resizing taller reduces max_scroll and clamping updates scroll_offset cleanly
    state.scroll_up(max_scroll);
    let _ = render_oh_my_soup_to_test_buffer(&state, 60, 100);
    let taller_max = state.last_max_scroll().unwrap();
    assert_eq!(taller_max, 0);
    state.clamp_scroll_to_last_layout();
    assert_eq!(state.scroll_offset, 0);
}

#[test]
fn render_cache_reuses_completed_transcript_entries_across_frames_and_invalidates_cleanly() {
    let mut state = TuiAppState::oh_my_soup();
    state.chrome.show_welcome = false;
    let sid = SessionId::initial();
    let rid = RunId::initial();
    let tid = TurnId::initial();

    state.push_user_message("Show markdown");
    state.apply_event(&EngineEvent::AssistantTextDelta {
        session_id: sid,
        turn_id: tid,
        delta: "## Cached\n```rust\nfn main() {}\n```".to_owned(),
    });
    state.apply_event(&EngineEvent::TurnCompleted {
        session_id: sid,
        run_id: rid,
        turn_id: tid,
        finish_reason: ProviderFinishReason::Stop,
    });

    // Frame 1 populates cache (2 misses: User + completed Assistant)
    let _ = render_oh_my_soup_to_test_buffer(&state, 80, 24);
    let (hits1, misses1) = state.render_cache_stats();
    assert_eq!(hits1, 0);
    assert_eq!(misses1, 2);

    // Frame 2 & 3 at same width/theme/expanded hit cache with ZERO additional misses!
    let _ = render_oh_my_soup_to_test_buffer(&state, 80, 24);
    let _ = render_oh_my_soup_to_test_buffer(&state, 80, 24);
    let (hits3, misses3) = state.render_cache_stats();
    assert_eq!(hits3, 4);
    assert_eq!(misses3, 2);

    // Changing width invalidates cache and re-renders at the new width
    let _ = render_oh_my_soup_to_test_buffer(&state, 100, 24);
    let (hits4, misses4) = state.render_cache_stats();
    assert_eq!(hits4, 4);
    assert_eq!(misses4, 4);
}

#[test]
fn help_notice_and_long_fenced_code_lines_soft_wrap_without_right_edge_clipping() {
    let mut state = TuiAppState::oh_my_soup();
    state.chrome.show_welcome = false;

    // 1. `/help` notice wraps cleanly inside an 80-col viewport so tail commands & key hints stay visible!
    state.execute_slash_command("/help");
    let help_snap = buffer_to_string(&render_to_test_buffer(&state, 80, 24));
    assert!(help_snap.contains("ℹ HELP"), "{help_snap}");
    assert!(!help_snap.contains("Warning"), "{help_snap}");
    assert!(
        help_snap.contains("/doctor"),
        "wrapped /help lost /doctor:\n{help_snap}"
    );
    assert!(
        help_snap.contains("/quit"),
        "wrapped /help lost /quit:\n{help_snap}"
    );
    assert!(
        help_snap.contains("Ctrl+C quit"),
        "wrapped /help clipped trailing key hints:\n{help_snap}"
    );

    // 2. Long fenced code line soft-wraps with `│ ` gutter instead of clipping at column 60!
    let mut code_state = TuiAppState::oh_my_soup();
    code_state.chrome.show_welcome = false;
    let sid = SessionId::initial();
    let tid = TurnId::initial();
    code_state.apply_event(&EngineEvent::AssistantTextDelta {
        session_id: sid,
        turn_id: tid,
        delta: "```rust\nlet very_long_variable_name = \"prefix_chunk_middle_chunk_UNIQUE_TAIL_MARKER_999\";\n```"
            .to_owned(),
    });
    let code_snap = buffer_to_string(&render_to_test_buffer(&code_state, 60, 20));
    assert!(
        code_snap.contains("UNIQUE_TAIL_MARKER_999"),
        "long fenced code line was clipped instead of soft-wrapped:\n{code_snap}"
    );
    let gutter_rows = code_snap
        .lines()
        .filter(|line| line.starts_with("  │ "))
        .count();
    assert!(
        gutter_rows >= 2,
        "expected wrapped fenced code line to span >= 2 guttered rows, got {gutter_rows}:\n{code_snap}"
    );
}

// ============================================================================
// `/btw` without a runtime worker
// ============================================================================

#[test]
fn btw_without_runtime_shows_notice_and_is_not_sent_as_prompt() {
    let mut state = TuiAppState::new();
    assert_eq!(
        state.execute_slash_command("/btw why?"),
        SlashCommandEffect::Handled
    );
    assert!(
        matches!(
            state.transcript.last(),
            Some(TranscriptEntry::Notice {
                level: NoticeLevel::Warning,
                ..
            })
        ),
        "{:?}",
        state.transcript
    );

    state.composer.set_text("/btw why?");
    state.composer.dismiss_popup();
    assert_eq!(
        dispatch_terminal_key(&mut state, press(KeyCode::Enter)),
        KeyDispatchOutcome::None
    );
    assert!(
        !state
            .transcript
            .iter()
            .any(|entry| matches!(entry, TranscriptEntry::User { .. })),
        "{:?}",
        state.transcript
    );
}

// ============================================================================
// Status bar truncation keeps joined emoji whole
// ============================================================================

#[test]
fn truncated_model_label_never_splits_joined_emoji() {
    let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}\u{200D}\u{1F466}";
    let members = ['\u{1F468}', '\u{1F469}', '\u{1F467}', '\u{1F466}'];

    let mut state = TuiAppState::oh_my_soup();
    state.chrome.show_welcome = false;
    state.chrome.model_label = format!("{family} {}", "long-model-name-".repeat(6));

    let mut widths_with_family = 0;
    for width in 8..=60 {
        let snap = buffer_to_string(&render_oh_my_soup_to_test_buffer(&state, width, 12));
        if snap.contains(family) {
            widths_with_family += 1;
        }
        assert!(
            !snap.replace(family, "").contains(members),
            "width {width} shows part of the emoji:\n{snap}"
        );
    }
    assert!(widths_with_family > 0);
}

// ============================================================================
// The approval prompt shows the full request text
// ============================================================================

fn approval_state(summary: &str) -> TuiAppState {
    let mut state = TuiAppState::oh_my_soup();
    state.chrome.show_welcome = false;
    let mut request = sample_approval_request("appr-text");
    summary.clone_into(&mut request.summary);
    state.show_approval_modal(request);
    state
}

/// The bordered rows of the approval dialog between its title and its divider.
fn dialog_rows(snap: &str) -> Vec<String> {
    snap.lines()
        .skip_while(|line| !line.contains("Approve fs_write"))
        .skip(1)
        .take_while(|line| line.starts_with("│ "))
        .map(str::to_owned)
        .collect()
}

fn row_text(row: &str) -> &str {
    row.trim_start_matches("│ ")
        .trim_end_matches('│')
        .trim_end()
}

fn without_spaces(text: &str) -> String {
    text.chars().filter(|ch| !ch.is_whitespace()).collect()
}

fn thirty_line_summary() -> String {
    let mut lines = vec!["Approve tool `fs_write` (call 19)".to_owned()];
    lines.extend((0..30).map(|idx| format!("line-{idx:02}")));
    lines.join("\n")
}

#[test]
fn long_command_is_wrapped_and_shown_in_full() {
    let args: Vec<String> = (0..60).map(|idx| format!("arg{idx:02}")).collect();
    let summary = format!(
        "Approve tool `shell` (call 19)\ncommand: run {}",
        args.join(" ")
    );
    let state = approval_state(&summary);
    let snap = buffer_to_string(&render_oh_my_soup_to_test_buffer(&state, 80, 40));

    let rows = dialog_rows(&snap);
    assert!(rows.iter().all(|row| row.ends_with('│')), "{snap}");
    let shown: String = rows.iter().map(|row| row_text(row)).collect();
    assert!(
        without_spaces(&shown).contains(&without_spaces(&summary)),
        "{snap}"
    );
    assert!(!snap.contains("hidden"), "{snap}");
    for choice in ["❯ Allow once", "Allow for session", "Deny"] {
        assert!(snap.contains(choice), "missing `{choice}`:\n{snap}");
    }
}

#[test]
fn multi_line_command_keeps_its_lines() {
    let lines = [
        "Approve tool `shell` (call 19)",
        "command: set -e",
        "cd /srv/app",
        "rm -rf build",
        "timeout_ms: 1000",
    ];
    let state = approval_state(&lines.join("\n"));
    let snap = buffer_to_string(&render_oh_my_soup_to_test_buffer(&state, 80, 30));
    let rows = dialog_rows(&snap);
    let shown: Vec<&str> = rows
        .iter()
        .take(lines.len())
        .map(|row| row_text(row))
        .collect();
    assert_eq!(shown, lines, "{snap}");
}

#[test]
fn wrapped_value_cannot_look_like_another_argument() {
    for padding in 1..=120 {
        let state = approval_state(&format!("command: ls{}path: tmp", " ".repeat(padding)));
        let snap = buffer_to_string(&render_oh_my_soup_to_test_buffer(&state, 60, 30));
        assert!(!snap.contains("│ path: tmp"), "padding {padding}:\n{snap}");
    }
}

#[test]
fn control_characters_cannot_hide_the_rest_of_a_command() {
    // An unterminated OSC sequence runs to the end of the text.
    let state = approval_state("command: echo hi \x1b]0;x; rm -rf /srv\ncwd:\t/\u{202E}app");
    let snap = buffer_to_string(&render_oh_my_soup_to_test_buffer(&state, 80, 30));
    assert!(
        snap.contains("command: echo hi ]0;x; rm -rf /srv"),
        "{snap}"
    );
    assert!(snap.contains("cwd:    /app"), "{snap}");
    assert!(!snap.contains(['\x1b', '\u{202E}']), "{snap}");

    let frames = state.project_tsp_frames("surf");
    assert_eq!(
        frames[2].body["summary"].as_str(),
        Some("command: echo hi ]0;x; rm -rf /srv\ncwd:\t/app")
    );
}

#[test]
fn wide_characters_wrap_by_display_width() {
    let state = approval_state(&format!("path: {}", "文".repeat(100)));
    let snap = buffer_to_string(&render_oh_my_soup_to_test_buffer(&state, 40, 24));
    assert_eq!(snap.matches('文').count(), 100, "{snap}");
    for row in dialog_rows(&snap) {
        assert_eq!(UnicodeWidthStr::width(row.as_str()), 40, "{row}\n{snap}");
        assert!(row.ends_with('│'), "{snap}");
    }
}

#[test]
fn small_terminal_scrolls_through_all_text_and_keeps_choices() {
    let summary = thirty_line_summary();
    let mut state = approval_state(&summary);
    let mut unseen: Vec<&str> = summary.lines().collect();

    let first = buffer_to_string(&render_oh_my_soup_to_test_buffer(&state, 40, 10));
    assert!(
        first.contains("27 lines hidden · pgup/pgdn scroll"),
        "{first}"
    );
    let mut snap = first.clone();
    for _ in 0..12 {
        assert!(snap.contains("Allow once"), "{snap}");
        assert!(snap.contains("y approve · s scope · esc deny"), "{snap}");
        assert!(snap.contains("27 lines hidden"), "{snap}");
        unseen.retain(|line| !snap.contains(line));
        assert_eq!(
            dispatch_terminal_key(&mut state, press(KeyCode::PageDown)),
            KeyDispatchOutcome::None
        );
        snap = buffer_to_string(&render_oh_my_soup_to_test_buffer(&state, 40, 10));
    }
    assert_eq!(unseen, [] as [&str; 0]);
    assert!(snap.contains("line-29"), "{snap}");

    for _ in 0..12 {
        dispatch_terminal_key(&mut state, press(KeyCode::PageUp));
    }
    let top = buffer_to_string(&render_oh_my_soup_to_test_buffer(&state, 40, 10));
    assert_eq!(top, first);

    for modifiers in [KeyModifiers::ALT, KeyModifiers::CONTROL] {
        for answer in ['y', 's', 'n'] {
            let key = key_with(KeyCode::Char(answer), modifiers, KeyEventKind::Press);
            assert_eq!(
                dispatch_terminal_key(&mut state, key),
                KeyDispatchOutcome::None,
                "{modifiers:?} {answer}"
            );
        }
    }
    assert!(matches!(
        dispatch_terminal_key(&mut state, press(KeyCode::Char('y'))),
        KeyDispatchOutcome::TrustedApproval {
            choice: ApprovalChoice::ApproveOnce,
            ..
        }
    ));
}

#[test]
fn a_draft_leaves_only_deliberate_keys_for_the_approval_prompt() {
    let mut state = approval_state("command: ls");
    state.composer.set_text("abc");
    let before = state.approval_modal.clone();
    for letter in ['y', 'Y', 's', 'S', 'j', 'k'] {
        assert_eq!(
            dispatch_terminal_key(&mut state, press(KeyCode::Char(letter))),
            KeyDispatchOutcome::None,
            "{letter}"
        );
        assert_eq!(state.approval_modal, before, "{letter}");
    }
    assert_eq!(state.composer.text(), "abc");

    dispatch_terminal_key(&mut state, press(KeyCode::Down));
    let mut denied = state.clone();
    assert!(matches!(
        dispatch_terminal_key(&mut state, press(KeyCode::Enter)),
        KeyDispatchOutcome::TrustedApproval {
            choice: ApprovalChoice::ApproveForScope { .. },
            ..
        }
    ));
    assert!(matches!(
        dispatch_terminal_key(&mut denied, press(KeyCode::Char('n'))),
        KeyDispatchOutcome::TrustedApproval {
            choice: ApprovalChoice::Deny { .. },
            ..
        }
    ));
}

#[test]
fn modified_enter_and_alt_navigation_do_not_drive_approval_prompt() {
    for draft in ["", "draft line"] {
        let mut state = approval_state("command: rm -rf build");
        state.composer.set_text(draft);
        let before = state.approval_modal.clone();

        for modifiers in [
            KeyModifiers::SHIFT,
            KeyModifiers::ALT,
            KeyModifiers::CONTROL,
            KeyModifiers::SHIFT | KeyModifiers::ALT,
            KeyModifiers::SUPER,
        ] {
            let key = key_with(KeyCode::Enter, modifiers, KeyEventKind::Press);
            assert_eq!(
                dispatch_terminal_key(&mut state, key),
                KeyDispatchOutcome::None,
                "draft={draft:?} modifiers={modifiers:?}"
            );
            assert_eq!(
                state.approval_modal, before,
                "modified Enter must not alter or resolve approval modal"
            );
        }

        for letter in ['j', 'k'] {
            let key = key_with(
                KeyCode::Char(letter),
                KeyModifiers::ALT,
                KeyEventKind::Press,
            );
            assert_eq!(
                dispatch_terminal_key(&mut state, key),
                KeyDispatchOutcome::None,
                "draft={draft:?} alt+{letter}"
            );
            assert_eq!(
                state.approval_modal, before,
                "Alt+{letter} must not move approval selection"
            );
        }

        assert!(matches!(
            dispatch_terminal_key(&mut state, press(KeyCode::Enter)),
            KeyDispatchOutcome::TrustedApproval {
                choice: ApprovalChoice::ApproveOnce,
                ..
            }
        ));
    }
}

#[test]
fn hidden_text_is_reported_at_every_terminal_height() {
    let state = approval_state(&thirty_line_summary());
    for height in 1..=24 {
        let snap = buffer_to_string(&render_oh_my_soup_to_test_buffer(&state, 40, height));
        assert!(snap.contains("hidden"), "height {height}:\n{snap}");
        if height >= 2 {
            assert!(snap.contains("Allow once"), "height {height}:\n{snap}");
        }
    }
    for width in 4..=11 {
        let snap = buffer_to_string(&render_oh_my_soup_to_test_buffer(&state, width, 6));
        assert!(snap.contains('+'), "width {width}:\n{snap}");
        assert!(snap.contains("y/n?"), "width {width}:\n{snap}");
    }
}

#[test]
fn wider_authority_stays_visible_at_every_size_and_scroll_position() {
    let mut request = sample_approval_request("appr-wide");
    request.summary = thirty_line_summary();
    request.requested_capabilities = vec![
        CapabilitySpec::ProcessSpawn {
            allowed_program_handles: vec![ResourceHandleId::new("posix-shell").unwrap()],
            allow_network: true,
        },
        CapabilitySpec::FsWrite {
            root_handle: ResourceHandleId::new(HOST_FILESYSTEM_HANDLE).unwrap(),
            subpath: None,
            max_write_bytes: None,
        },
    ];
    let mut state = TuiAppState::oh_my_soup();
    state.show_approval_modal(request.clone());
    let mut contract = TuiAppState::new();
    contract.show_approval_modal(request);
    for page in 0..3 {
        for (width, height) in (1..=24)
            .flat_map(|height| [(40, height), (80, height)])
            .chain([(11, 6), (10, 3)])
        {
            let snap = buffer_to_string(&render_oh_my_soup_to_test_buffer(&state, width, height));
            assert!(
                snap.contains("NO SANDBOX"),
                "page {page}, {width}x{height}:\n{snap}"
            );
        }
        let snap = buffer_to_string(&render_to_test_buffer(&contract, 100, 26));
        assert!(snap.contains("NO SANDBOX"), "page {page}:\n{snap}");
        state.approval_page_down();
        contract.approval_page_down();
    }

    let narrow = approval_state("command: ls");
    let snap = buffer_to_string(&render_oh_my_soup_to_test_buffer(&narrow, 80, 24));
    assert!(!snap.contains("NO SANDBOX"), "{snap}");
}

#[test]
fn long_draft_does_not_squeeze_the_approval_text() {
    let mut state = approval_state(&thirty_line_summary());
    state.composer.set_text("draft\n".repeat(40));
    let snap = buffer_to_string(&render_oh_my_soup_to_test_buffer(&state, 80, 50));
    assert!(snap.contains("line-29"), "{snap}");
    assert!(!snap.contains("hidden"), "{snap}");
}

#[test]
fn contract_layout_shows_and_scrolls_the_approval_text() {
    let summary = thirty_line_summary();
    let mut state = TuiAppState::new();
    let mut request = sample_approval_request("appr-text");
    request.summary.clone_from(&summary);
    state.show_approval_modal(request);

    let mut unseen: Vec<&str> = summary.lines().collect();
    for _ in 0..30 {
        let snap = buffer_to_string(&render_to_test_buffer(&state, 100, 26));
        assert!(snap.contains("Trusted Approval Required"), "{snap}");
        assert!(snap.contains("lines hidden"), "{snap}");
        assert!(snap.contains("y: Approve Once"), "{snap}");
        assert!(snap.contains("n: Deny"), "{snap}");
        unseen.retain(|line| !snap.contains(line));
        state.approval_page_down();
    }
    assert_eq!(unseen, [] as [&str; 0]);
}

/// The text of the draft rows without the prompt sign or the indentation in front of them.
fn draft_rows(rendered: &RenderedComposer) -> Vec<String> {
    let rows = rendered.lines.iter().take(rendered.lines.len() - 1);
    rows.map(|line| line.to_string().chars().skip(2).collect())
        .collect()
}

#[test]
fn a_limited_composer_shows_the_rows_around_the_caret_of_the_whole_draft() {
    let theme = OmsTheme::dark();
    let status = sample_status(&theme);
    let shape = ComposerShapeId::Borderless;
    let mut editor = ComposerEditor::new();
    editor.set_text("one\n\nabcdefgh\n文字文字文字\n\n\nlong long long line\nabcdefgh");
    loop {
        let full = render_composer(&theme, shape, &editor, &status, 10);
        let all = draft_rows(&full);
        let (full_x, full_y) = full.cursor_pos.unwrap();
        for height in 2..=16_usize {
            let limited =
                render_composer_in_height(&theme, shape, &editor, &status, 10, Some(height));
            let budget = height - 1;
            let start = (usize::from(full_y) + 1).saturating_sub(budget);
            let end = (start + budget).min(all.len());
            let context = format!("caret {}, height {height}", editor.cursor_byte());
            assert_eq!(draft_rows(&limited), all[start..end], "{context}");
            let (x, y) = limited.cursor_pos.unwrap();
            assert_eq!(
                (x, usize::from(y) + start),
                (full_x, full_y.into()),
                "{context}"
            );
        }
        if editor.cursor_byte() == 0 {
            break;
        }
        editor.move_left();
    }
}

#[test]
fn a_character_that_joins_its_neighbours_leaves_the_caret_at_a_border() {
    let mut editor = ComposerEditor::new();
    editor.set_text("a👨👩");
    editor.move_left();
    editor.insert_char('\u{200D}');
    assert_eq!(editor.cursor_byte(), 1, "in front of the joined emoji");
}
