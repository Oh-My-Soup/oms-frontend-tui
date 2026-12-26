//! Regression behavior tests covering keybinding full-action dispatch and unbinding,
//! cross-scope conflict detection, Vim redo and operator-count cleanup, global quit across
//! overlays/dialogs, lossless steering queue rejection, undeletable/width-guaranteed status
//! approval badges, HUD and tool presenter sanitization, theme/keybinding loader hardening,
//! and overlay rendering/wizard invariants.

#![forbid(unsafe_code)]

use std::{
    fs,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use oms_contracts::{
    EffectLifecycleState, EngineEvent, HostUiRequest, LogicalCallId, RunId, SessionId, TurnId,
};
use oms_frontend_tui::{
    ApprovalIndicator, ComposerShapeId, CustomWidgetSlot, InteractiveTuiSession, KeyActionId,
    KeyChord, KeyDispatchOutcome, KeybindingMap, KeybindingScope, MAX_CUSTOM_WIDGET_LINES,
    MAX_STEERING_QUEUE_ITEMS, OmsTheme, Overlay, SettingKey, SettingsTab, SetupWizardScene,
    StatusAttachment, StatusBarInput, StatusBarPreset, StatusSegmentId, StatusSegmentMetadata,
    StatusSegmentRegistry, SteeringKind, ThemeError, ThinkingEffort, ToolExecutionView,
    ToolLineKind, ToolOutputVisibility, ToolPresenterRegistry, TranscriptEntry,
    TrustedTuiApprovalChannel, TuiAction, TuiAppState, UiChromeConfig, buffer_to_string,
    dispatch_terminal_key, load_custom_theme_from_dir, render_oh_my_soup_to_test_buffer,
    render_status_bar_with_preset,
};
use tokio::sync::mpsc;
use unicode_width::UnicodeWidthStr;

fn press(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ctrl(ch: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL)
}

fn ctrl_shift(ch: char) -> KeyEvent {
    KeyEvent::new(
        KeyCode::Char(ch),
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    )
}

fn alt(ch: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(ch), KeyModifiers::ALT)
}

fn type_keys(state: &mut TuiAppState, keys: &str) {
    for ch in keys.chars() {
        dispatch_terminal_key(state, press(KeyCode::Char(ch)));
    }
}

fn screen(state: &TuiAppState, width: u16, height: u16) -> String {
    buffer_to_string(&render_oh_my_soup_to_test_buffer(state, width, height))
}

fn unique_temp_dir(label: &str) -> std::path::PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |dur| dur.as_nanos());
    let dir = std::env::temp_dir().join(format!(
        "oms-tui-rem-{label}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

// ============================================================================
// Keybinding overrides, unbinding, and full action dispatch
// ============================================================================

#[test]
fn keybinding_overrides_and_unbinding_disable_old_default_chords_across_all_actions() {
    let yaml = r#"
app.tools.expand: "f4"
app.tools.toggleVisibility: []
app.suspend: []
app.retry: "ctrl+o"
app.clear: "ctrl+x"
app.exit: "f10"
app.interrupt: "f9"
app.clipboard.pasteTextRaw: "f7"
app.transcript.pageUp: "f2"
app.transcript.pageDown: "f3"
app.transcript.top: "alt+home"
app.transcript.bottom: "alt+end"
app.btw.inject: "ctrl+j"
tui.input.submit: "alt+s"
tui.input.newLine: "enter"
"#;
    let mut state = TuiAppState::oh_my_soup();
    state.chrome.show_welcome = false;
    state
        .load_keybindings_yaml(yaml)
        .expect("load full override map");

    // `Ctrl+O` now triggers overridden `app.retry`, NOT hardcoded Step 3 `toggle_expanded`!
    assert!(!state.chrome.expanded);
    assert_eq!(
        dispatch_terminal_key(&mut state, ctrl('o')),
        KeyDispatchOutcome::Action(TuiAction::RetryLastTurn)
    );
    assert!(!state.chrome.expanded);

    // `F4` toggles expanded output (which also expands tool visibility); unbound `Ctrl+Shift+O`
    // and `Ctrl+Z` must be no-ops and leave tool_visibility unchanged.
    assert_eq!(
        dispatch_terminal_key(&mut state, press(KeyCode::F(4))),
        KeyDispatchOutcome::None
    );
    assert!(state.chrome.expanded);
    let vis_before_unbound = state.chrome.tool_visibility;
    assert_eq!(vis_before_unbound, ToolOutputVisibility::Expanded);
    assert_eq!(
        dispatch_terminal_key(&mut state, ctrl_shift('O')),
        KeyDispatchOutcome::None
    );
    assert_eq!(state.chrome.tool_visibility, vis_before_unbound);
    assert_eq!(
        dispatch_terminal_key(&mut state, ctrl('z')),
        KeyDispatchOutcome::None
    );

    // `AppClear` rebound to `Ctrl+X`: `Ctrl+C` no longer clears draft, `Ctrl+X` does.
    state.composer.set_text("keep draft");
    assert_eq!(
        dispatch_terminal_key(&mut state, ctrl('c')),
        KeyDispatchOutcome::None
    );
    assert_eq!(state.composer.text(), "keep draft");
    assert_eq!(
        dispatch_terminal_key(&mut state, ctrl('x')),
        KeyDispatchOutcome::None
    );
    assert!(state.composer.is_empty());

    // `AppExit` rebound to `F10`: `Ctrl+D` on empty composer does NOT quit, `F10` quits.
    assert_eq!(
        dispatch_terminal_key(&mut state, ctrl('d')),
        KeyDispatchOutcome::None
    );
    assert_eq!(
        dispatch_terminal_key(&mut state, press(KeyCode::F(10))),
        KeyDispatchOutcome::Quit
    );

    // `AppInterrupt` rebound to `F9`: double-`Esc` no longer triggers rewind, double-`F9` does!
    state.chrome.now_ms = 1_000;
    assert_eq!(
        dispatch_terminal_key(&mut state, press(KeyCode::Esc)),
        KeyDispatchOutcome::None
    );
    state.chrome.now_ms = 1_100;
    assert_eq!(
        dispatch_terminal_key(&mut state, press(KeyCode::Esc)),
        KeyDispatchOutcome::None
    );
    assert!(state.overlay().is_none(), "old Esc must not trigger rewind");

    state.chrome.now_ms = 2_000;
    assert_eq!(
        dispatch_terminal_key(&mut state, press(KeyCode::F(9))),
        KeyDispatchOutcome::None
    );
    state.chrome.now_ms = 2_100;
    assert_eq!(
        dispatch_terminal_key(&mut state, press(KeyCode::F(9))),
        KeyDispatchOutcome::Action(TuiAction::TriggerRewind)
    );
    state.close_overlay();

    // `AppClipboardPasteTextRaw` rebound to `F7`: `Ctrl+Shift+V` does not arm, `F7` arms.
    dispatch_terminal_key(&mut state, ctrl_shift('V'));
    assert!(!state.composer.take_raw_paste_armed());
    dispatch_terminal_key(&mut state, press(KeyCode::F(7)));
    assert!(state.composer.take_raw_paste_armed());

    // `AppTranscriptPageUp`/`Down`/`Top`/`Bottom` honor rebound chords and disable old defaults.
    for idx in 0..40 {
        state.push_user_message(format!("transcript line {idx}"));
    }
    let _ = render_oh_my_soup_to_test_buffer(&state, 80, 16);
    assert_eq!(state.scroll_offset, 0);
    dispatch_terminal_key(&mut state, press(KeyCode::PageUp));
    assert_eq!(state.scroll_offset, 0, "old PageUp must be disabled");
    dispatch_terminal_key(&mut state, press(KeyCode::F(2)));
    assert!(state.scroll_offset > 0, "rebound F2 must scroll up");
    let after_up = state.scroll_offset;
    dispatch_terminal_key(&mut state, press(KeyCode::PageDown));
    assert_eq!(
        state.scroll_offset, after_up,
        "old PageDown must be disabled"
    );
    dispatch_terminal_key(&mut state, press(KeyCode::F(3)));
    assert_eq!(state.scroll_offset, 0, "rebound F3 must scroll down");

    dispatch_terminal_key(
        &mut state,
        KeyEvent::new(KeyCode::Home, KeyModifiers::CONTROL),
    );
    assert_eq!(state.scroll_offset, 0, "old Ctrl+Home must be disabled");
    dispatch_terminal_key(&mut state, KeyEvent::new(KeyCode::Home, KeyModifiers::ALT));
    assert!(state.scroll_offset > 0, "rebound Alt+Home must jump to top");
    dispatch_terminal_key(&mut state, KeyEvent::new(KeyCode::End, KeyModifiers::ALT));
    assert_eq!(
        state.scroll_offset, 0,
        "rebound Alt+End must jump to bottom"
    );

    // `TuiInputNewLine` = `Enter` and `TuiInputSubmit` = `Alt+S`; old `Ctrl+M` and `Ctrl+J` disabled.
    state.composer.set_text("line one");
    assert_eq!(
        dispatch_terminal_key(&mut state, press(KeyCode::Enter)),
        KeyDispatchOutcome::None
    );
    assert_eq!(state.composer.text(), "line one\n");
    dispatch_terminal_key(&mut state, ctrl('j'));
    assert_eq!(state.composer.text(), "line one\n");
    assert_eq!(
        dispatch_terminal_key(&mut state, ctrl('m')),
        KeyDispatchOutcome::None
    );
    assert_eq!(
        dispatch_terminal_key(&mut state, alt('s')),
        KeyDispatchOutcome::PromptSubmit("line one\n".to_owned())
    );

    // `AppBtwInject` rebound to `Ctrl+J`: `Alt+I` and plain `i` no longer inject, `Ctrl+J` injects.
    state.open_btw_panel("Question");
    state.append_btw_delta("Side answer");
    state.finish_btw_panel();
    assert_eq!(
        dispatch_terminal_key(&mut state, alt('i')),
        KeyDispatchOutcome::None
    );
    assert_eq!(
        dispatch_terminal_key(&mut state, press(KeyCode::Char('i'))),
        KeyDispatchOutcome::None
    );
    assert_eq!(
        dispatch_terminal_key(&mut state, ctrl('j')),
        KeyDispatchOutcome::Action(TuiAction::BtwInject {
            text: "Side answer".to_owned()
        })
    );
}

#[test]
fn keybindings_detects_cross_scope_conflicts_overlapping_with_global() {
    // `app.retry` is Global; `app.transcript.search` is Transcript; `app.message.steer` is Queue.
    let yaml = r#"
app.retry: "ctrl+f"
app.transcript.search: "ctrl+f"
app.thinking.toggle: "ctrl+enter"
"#;
    let map = KeybindingMap::from_yaml_str(yaml).expect("parse cross-scope conflicts");
    let conflicts = map.detect_conflicts();
    assert_eq!(
        conflicts.len(),
        2,
        "expected both Global cross-scope conflicts: {conflicts:?}"
    );

    let ctrl_f = conflicts
        .iter()
        .find(|conflict| conflict.chord == KeyChord::ctrl(KeyCode::Char('f')))
        .expect("missing ctrl+f cross-scope conflict");
    assert_eq!(ctrl_f.scope, KeybindingScope::Global);
    assert!(ctrl_f.actions.contains(&KeyActionId::AppRetry));
    assert!(ctrl_f.actions.contains(&KeyActionId::AppTranscriptSearch));

    let ctrl_enter = conflicts
        .iter()
        .find(|conflict| conflict.chord == KeyChord::ctrl(KeyCode::Enter))
        .expect("missing ctrl+enter cross-scope conflict");
    assert_eq!(ctrl_enter.scope, KeybindingScope::Global);
    assert!(ctrl_enter.actions.contains(&KeyActionId::AppThinkingToggle));
    assert!(ctrl_enter.actions.contains(&KeyActionId::AppMessageSteer));

    // Built-in defaults remain conflict-free.
    assert_eq!(KeybindingMap::defaults().detect_conflicts(), Vec::new());
}

// ============================================================================
// Vim Ctrl+R redo reachability and operator_count cleanup on gg/G
// ============================================================================

#[test]
fn vim_normal_ctrl_r_redoes_through_terminal_dispatch_and_gg_g_clear_operator_count() {
    let mut state = TuiAppState::oh_my_soup();
    state.set_vim_mode(true);
    state.composer.set_text("line1\nline2\nline3\nline4");

    // Delete word (`dw`), undo (`u`), then `Ctrl+R` through `dispatch_terminal_key` must redo
    // rather than opening HistorySearch! (`dw` on the last word of a line preserves `\n`.)
    type_keys(&mut state, "ggdwu");
    assert_eq!(state.composer.text(), "line1\nline2\nline3\nline4");
    assert_eq!(
        dispatch_terminal_key(&mut state, ctrl('r')),
        KeyDispatchOutcome::None
    );
    assert!(
        state.overlay().is_none(),
        "Ctrl+R in Vim Normal mode must not open HistorySearch"
    );
    assert_eq!(state.composer.text(), "\nline2\nline3\nline4");

    // In Insert mode, `Ctrl+R` still opens HistorySearch.
    type_keys(&mut state, "i");
    dispatch_terminal_key(&mut state, ctrl('r'));
    assert!(matches!(state.overlay(), Some(Overlay::HistorySearch(_))));
    state.close_overlay();
    dispatch_terminal_key(&mut state, press(KeyCode::Esc));

    // `2dgg` and `2dG` must clear `operator_count` so subsequent `x` deletes only 1 character.
    state.composer.set_text("aaaa\nbbbb\ncccc\ndddd");
    type_keys(&mut state, "G"); // line 4 ("dddd")
    type_keys(&mut state, "2dgg"); // delete lines 2..=4 -> leaves "aaaa"
    assert_eq!(state.composer.text(), "aaaa");
    assert_eq!(state.vim.pending_indicator(), "");
    type_keys(&mut state, "x");
    assert_eq!(
        state.composer.text(),
        "aaa",
        "leaked operator_count would delete 2 chars instead of 1"
    );

    state.composer.set_text("1111\n2222\n3333\n4444");
    type_keys(&mut state, "gg2dG"); // delete lines 1..=2 -> leaves "3333\n4444"
    assert_eq!(state.composer.text(), "3333\n4444");
    assert_eq!(state.vim.pending_indicator(), "");
    type_keys(&mut state, "x");
    assert_eq!(state.composer.text(), "333\n4444");
}

// ============================================================================
// Global Ctrl+Q exit across open overlays and HostUiRequest dialogs
// ============================================================================

#[test]
fn ctrl_q_exits_cleanly_while_any_overlay_or_host_ui_dialog_is_open() {
    let mut state = TuiAppState::oh_my_soup();

    state.open_settings();
    assert_eq!(
        dispatch_terminal_key(&mut state, ctrl('q')),
        KeyDispatchOutcome::Quit
    );
    state.close_overlay();

    state.open_btw_panel("side question");
    assert_eq!(
        dispatch_terminal_key(&mut state, ctrl('q')),
        KeyDispatchOutcome::Quit
    );
    state.close_overlay();

    state.open_setup_wizard();
    assert_eq!(
        dispatch_terminal_key(&mut state, ctrl('q')),
        KeyDispatchOutcome::Quit
    );
    state.close_overlay();

    state.dock.pending_host_ui = Some(HostUiRequest::PromptInput {
        request_id: "req-1".to_owned(),
        prompt: "Enter name".to_owned(),
        placeholder: None,
    });
    assert_eq!(
        dispatch_terminal_key(&mut state, ctrl('q')),
        KeyDispatchOutcome::Quit
    );
}

// ============================================================================
// Steering queue full / rejected input preserves composer draft
// ============================================================================

#[tokio::test]
async fn steering_and_followup_dispatch_preserve_draft_when_queue_is_full_or_rejects_text() {
    let (_approval_tx, approval_driver, _ui_handle) =
        TrustedTuiApprovalChannel::new_isolated(8, Duration::from_secs(2));
    let (_update_tx, update_rx) = mpsc::channel(16);
    let (prompt_tx, _prompt_rx) = mpsc::channel(16);
    let (worker_tx, mut worker_rx) = mpsc::channel(16);
    let mut session = InteractiveTuiSession::new(
        UiChromeConfig::default(),
        approval_driver,
        update_rx,
        prompt_tx,
    )
    .with_worker_request_tx(worker_tx);
    session.state.enable_oh_my_soup();
    session.state.apply_event(&EngineEvent::TurnStarted {
        session_id: SessionId::initial(),
        run_id: RunId::new(1),
        turn_id: TurnId::new(1),
    });

    for idx in 0..MAX_STEERING_QUEUE_ITEMS {
        assert!(
            session
                .state
                .enqueue_steering(SteeringKind::FollowUp, format!("queued {idx}"))
                .is_some()
        );
    }

    // Queue full: `Ctrl+Enter` (Steer) and `Ctrl+Q` (FollowUp) MUST keep the draft intact!
    session
        .state
        .composer
        .set_text("precious unsent steering draft");
    assert!(
        !session
            .handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL))
            .await
            .unwrap()
    );
    assert_eq!(
        session.state.composer.text(),
        "precious unsent steering draft"
    );
    assert!(worker_rx.try_recv().is_err());

    assert!(!session.handle_key_event(ctrl('q')).await.unwrap());
    assert_eq!(
        session.state.composer.text(),
        "precious unsent steering draft"
    );
    assert!(worker_rx.try_recv().is_err());

    // Whitespace-only draft rejected by queue also stays intact instead of being silently cleared.
    session.state.steering_queue.clear();
    session.state.composer.set_text("   ");
    assert!(
        !session
            .handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL))
            .await
            .unwrap()
    );
    assert_eq!(session.state.composer.text(), "   ");
    assert!(worker_rx.try_recv().is_err());
}

// ============================================================================
// StatusBar Approval badge undeletable & width-guaranteed + TokensCost NaN/neg
// ============================================================================

#[test]
fn approval_badge_is_undeletable_and_width_guaranteed_across_all_presets_and_vim_mode() {
    let theme = OmsTheme::dark();
    let mut registry = StatusSegmentRegistry::new();

    // Even when custom segments omit Approval or place long segments before it, Approval stays present!
    registry.set_custom_segments(vec![
        StatusSegmentId::Cwd,
        StatusSegmentId::GitBranch,
        StatusSegmentId::ModelEffort,
    ]);
    let custom_segs = registry.segments_for_preset(StatusBarPreset::Custom);
    assert!(custom_segs.contains(&StatusSegmentId::Approval));

    // Also verify when Approval is explicitly placed last after heavy segments.
    registry.set_custom_segments(vec![
        StatusSegmentId::Cwd,
        StatusSegmentId::GitBranch,
        StatusSegmentId::ModelEffort,
        StatusSegmentId::Approval,
    ]);

    let input = StatusBarInput {
        model_label: "a-very-long-model-identifier-name-for-narrow-width-stress",
        thinking_effort: ThinkingEffort::Xhigh,
        cwd_display: "/home/ada/projects/very/deep/workspace/directory",
        home_dir: Some("/home/ada"),
        git_branch: Some("feat/very-long-branch-name-that-fills-status-bar"),
        git_dirty: true,
        context_used_tokens: 64_000,
        context_window_tokens: 128_000,
        turn_running: true,
        awaiting_approval: false,
        approval: ApprovalIndicator::AutoApprove,
        elapsed_secs: 42,
        now_ms: 5_000,
        unused_gauge_color: theme.border,
    };
    let meta = StatusSegmentMetadata {
        vim_badge: Some("NORMAL".to_owned()),
        ..StatusSegmentMetadata::default()
    };

    for preset in StatusBarPreset::ALL {
        for width in [16usize, 24, 32, 40, 80, 160] {
            let rendered = render_status_bar_with_preset(
                &theme,
                &input,
                StatusAttachment::TopBorder,
                width,
                preset,
                &registry,
                &meta,
            );
            let text: String = rendered
                .spans
                .iter()
                .map(|sp| sp.content.as_ref())
                .collect();
            assert!(
                text.contains("AUTO-APPROVE"),
                "preset={preset:?} width={width} dropped AUTO-APPROVE: {text:?}"
            );
            assert!(
                rendered.width <= width,
                "preset={preset:?} width={width} overflowed to {}",
                rendered.width
            );
        }

        // Tiny bar width (`max_width = 3`, where `left_budget < 4`) still renders clipped badge!
        let tiny = render_status_bar_with_preset(
            &theme,
            &input,
            StatusAttachment::TopBorder,
            3,
            preset,
            &registry,
            &meta,
        );
        assert!(
            tiny.width > 0 && tiny.width <= 3,
            "preset={preset:?} dropped approval badge at max_width=3"
        );
    }

    // Full app render with Default preset + Vim mode enabled across all composer shapes at width 32.
    for shape in ComposerShapeId::ALL {
        let mut state = TuiAppState::oh_my_soup();
        state.chrome.show_welcome = false;
        state.chrome.composer_shape = shape;
        state.chrome.approval = ApprovalIndicator::Yolo;
        state.set_vim_mode(true);
        let snap = screen(&state, 32, 12);
        assert!(
            snap.contains("YOLO"),
            "{shape:?} with Vim at 32 cols:\n{snap}"
        );
    }

    // `TokensCost` returns `None` when total_toks == 0 and session_cost_usd is NaN or negative.
    for bad_cost in [f64::NAN, -0.01, f64::NEG_INFINITY, f64::INFINITY] {
        let bad_meta = StatusSegmentMetadata {
            input_tokens: 0,
            output_tokens: 0,
            session_cost_usd: Some(bad_cost),
            ..StatusSegmentMetadata::default()
        };
        assert!(
            registry
                .render_segment(StatusSegmentId::TokensCost, &theme, &input, &bad_meta)
                .is_none(),
            "TokensCost must omit non-finite or negative cost {bad_cost:?}"
        );
    }
}

// ============================================================================
// DockHud custom slot & ToolPresenter sanitization + ToolCard presenter usage
// ============================================================================

#[test]
fn custom_hud_slots_and_tool_presenters_sanitize_escapes_and_render_presenter_fields() {
    let mut state = TuiAppState::oh_my_soup();
    state.chrome.show_welcome = false;

    // Directly constructed `CustomWidgetSlot` bypassing `CustomWidgetSlot::new` is still sanitized
    // and capped to `MAX_CUSTOM_WIDGET_LINES`.
    let dirty_slot = CustomWidgetSlot {
        slot_id: "slot\x1b[31m-id".to_owned(),
        title: "Widget \x1b]52;c;ZXZpbA==\x07Title".to_owned(),
        lines: (0..20)
            .map(|idx| format!("row-{idx} \x1b[31mred\x1b[0m"))
            .collect(),
        priority: 5,
        visible: true,
    };
    assert!(state.dock_hud.upsert_custom_slot(dirty_slot));
    let stored = &state.dock_hud.custom_slots()[0];
    assert_eq!(stored.slot_id, "slot-id");
    assert_eq!(stored.title, "Widget Title");
    assert_eq!(stored.lines.len(), MAX_CUSTOM_WIDGET_LINES);
    assert!(stored.lines.iter().all(|line| !line.contains('\x1b')));

    // `ToolPresenterRegistry::present` sanitizes output, details, progress, artifacts, summary,
    // and shell/fetch badges using realistic structured tool detail fields.
    let reg = ToolPresenterRegistry::with_builtins();
    let theme = OmsTheme::dark();
    let shell_tool = ToolExecutionView {
        logical_call_id: LogicalCallId::new(11),
        tool_name: "shell".to_owned(),
        state: EffectLifecycleState::Completed,
        progress_messages: vec!["prog \x1b[31mmsg\x1b[0m\twith\ttabs".to_owned()],
        bytes_processed: Some(64),
        total_bytes: Some(128),
        output_text: vec![
            "\x1b[32mout\x1b[0m\tline1\nline2\nline3\nline4\nline5\nline6\nline7\nline8\nline9"
                .to_owned(),
        ],
        details_lines: vec![
            "cwd: /work/\x1b[31mrepo\x1b[0m".to_owned(),
            "exit_code: 0\x1b]52;c;ZXZpbA==\x07".to_owned(),
            "sandbox: workspace".to_owned(),
        ],
        artifacts: vec!["report\x1b[31m.txt".to_owned()],
        is_error: false,
        terminal_summary: Some("ok\x1b[31m!".to_owned()),
    };
    let card = reg.present(&shell_tool, &theme);
    assert!(!card.subtitle.contains('\x1b'));
    assert!(
        card.summary_badges
            .iter()
            .all(|badge| !badge.contains('\x1b'))
    );
    assert!(card.summary_badges.iter().any(|badge| badge == "exit 0"));
    assert!(
        card.body_lines
            .iter()
            .all(|line| !line.text.contains('\x1b'))
    );

    let fetch_tool = ToolExecutionView {
        logical_call_id: LogicalCallId::new(12),
        tool_name: "fetch".to_owned(),
        state: EffectLifecycleState::Completed,
        progress_messages: Vec::new(),
        bytes_processed: None,
        total_bytes: None,
        output_text: vec!["body".to_owned()],
        details_lines: vec![
            "url: https://example.com".to_owned(),
            "status: 200\x1b[31mOK".to_owned(),
        ],
        artifacts: Vec::new(),
        is_error: false,
        terminal_summary: Some("done\x1b[31m".to_owned()),
    };
    let fetch_card = reg.present(&fetch_tool, &theme);
    assert!(
        fetch_card
            .summary_badges
            .iter()
            .all(|badge| !badge.contains('\x1b'))
    );
    assert!(
        fetch_card
            .summary_badges
            .iter()
            .any(|badge| badge == "HTTP 200OK")
    );

    // Rendered tool card displays presenter icon, subtitle, summary_badges, and honors collapsed_limit
    // (shell collapsed_limit is 8, not hardcoded 6) and styles tab-expanded / progress-suffixed rows.
    state.transcript.push(TranscriptEntry::Tool(shell_tool));
    let buf = render_oh_my_soup_to_test_buffer(&state, 120, 30);
    let snap = buffer_to_string(&buf);
    assert!(!snap.contains('\x1b'), "escape leaked into screen:\n{snap}");
    assert!(
        snap.contains("/work/repo"),
        "missing presenter subtitle:\n{snap}"
    );
    assert!(snap.contains("exit 0"), "missing presenter badge:\n{snap}");
    assert!(snap.contains(" $ "), "missing presenter icon:\n{snap}");
    assert!(
        snap.contains("line7"),
        "shell collapsed_limit=8 should show 7th output line after 1 progress line:\n{snap}"
    );
    assert!(
        !snap.contains("line9"),
        "collapsed tool card should still hide rows beyond collapsed_limit:\n{snap}"
    );

    // Verify `Path` line kind styles tab-containing grep output without failing text equality.
    let mut grep_state = TuiAppState::oh_my_soup();
    grep_state.chrome.show_welcome = false;
    grep_state
        .transcript
        .push(TranscriptEntry::Tool(ToolExecutionView {
            logical_call_id: LogicalCallId::new(13),
            tool_name: "grep".to_owned(),
            state: EffectLifecycleState::Completed,
            progress_messages: Vec::new(),
            bytes_processed: None,
            total_bytes: None,
            output_text: vec!["src/lib.rs:10:\tfn main()".to_owned()],
            details_lines: vec!["pattern: main".to_owned()],
            artifacts: Vec::new(),
            is_error: false,
            terminal_summary: Some("completed".to_owned()),
        }));
    let grep_buf = render_oh_my_soup_to_test_buffer(&grep_state, 100, 16);
    let border_accent = theme.border_accent.to_ratatui();
    let has_path_styled_cell = grep_buf
        .content()
        .iter()
        .any(|cell| cell.symbol() == "s" && cell.fg == border_accent);
    assert!(
        has_path_styled_cell,
        "tab-containing grep output row must retain ToolLineKind::Path styling"
    );
    let TranscriptEntry::Tool(grep_view) = &grep_state.transcript[0] else {
        panic!("expected tool transcript entry");
    };
    assert_eq!(
        reg.present(grep_view, &theme).body_lines[0].kind,
        ToolLineKind::Path
    );
}

// ============================================================================
// Theme & keybinding loader security/DoS hardening
// ============================================================================

#[test]
fn theme_and_keybinding_loaders_reject_drive_prefixes_symlinks_and_deep_var_chains() {
    let dir = unique_temp_dir("sec");

    // 1. Windows drive-prefix / colon theme names are rejected on every OS.
    for bad_name in ["C:evil", "D:theme", "foo:bar", "../escape", "sub\\name"] {
        assert!(
            matches!(
                load_custom_theme_from_dir(&dir, bad_name),
                Err(ThemeError::InvalidName(_))
            ),
            "expected InvalidName for `{bad_name}`"
        );
    }

    // 2. Deeply chained `vars` (< 256 KiB, 20,000 vars) fail closed without stack overflow!
    let mut vars_entries = Vec::with_capacity(20_001);
    for idx in 0..20_000 {
        vars_entries.push(format!("\"v{idx}\":\"v{}\"", idx + 1));
    }
    vars_entries.push("\"v20000\":\"#ffffff\"".to_owned());
    let deep_json = format!(
        r#"{{"name":"deep","vars":{{{}}},"colors":{{"accent":"v0"}}}}"#,
        vars_entries.join(",")
    );
    let res = OmsTheme::from_json_str(&deep_json);
    assert!(
        matches!(res, Err(ThemeError::InvalidColor { .. })),
        "expected bounded depth error, got {res:?}"
    );

    // 3. Symlinks and directories fail closed on Unix for custom theme loader (keybinding loading
    //    accepts host-read text via `from_yaml_str` with zero ambient file I/O per `CS-19`).
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;

        let target_theme = dir.join("real.json");
        fs::write(&target_theme, r#"{"name":"real","colors":{}}"#).expect("write real");
        let link_theme = dir.join("linked.json");
        symlink(&target_theme, &link_theme).expect("create theme symlink");
        assert!(matches!(
            load_custom_theme_from_dir(&dir, "linked"),
            Err(ThemeError::Io(_))
        ));
    }

    // Directories are also rejected fail-closed.
    let sub_dir = dir.join("dir_theme.json");
    fs::create_dir(&sub_dir).expect("create dir");
    assert!(matches!(
        load_custom_theme_from_dir(&dir, "dir_theme"),
        Err(ThemeError::Io(_))
    ));

    fs::remove_dir_all(&dir).expect("clean up sec temp dir");
}

// ============================================================================
// Settings empty-state, overlay top-border geometry, and SetupWizard fixes
// ============================================================================

#[test]
fn settings_empty_filter_overlay_top_borders_and_setup_wizard_scene_transitions_are_exact() {
    // 1. Settings panel renders empty-state message when filter matches zero settings.
    let mut state = TuiAppState::oh_my_soup();
    state.open_settings_tab(SettingsTab::Appearance);
    type_keys(&mut state, "zzzz_no_such_setting_xyz");
    let settings_snap = screen(&state, 96, 24);
    assert!(
        settings_snap.contains("No setting matches the filter."),
        "empty filter must render empty-state message:\n{settings_snap}"
    );
    state.close_overlay();

    // Verify all Appearance settings still render when filter is empty.
    state.open_settings_tab(SettingsTab::Appearance);
    assert!(
        state
            .settings_rows()
            .iter()
            .any(|row| row.key == SettingKey::StatusPreset)
    );
    state.close_overlay();

    // 2. `/btw` and SetupWizard top borders match exact viewport width with zero deficit or overflow.
    state.open_btw_panel("How does exact border geometry behave at narrow and wide widths?");
    state.append_btw_delta("Every row fills the exact column width.");
    state.finish_btw_panel();
    for width in [20u16, 40, 80, 120] {
        let snap = screen(&state, width, 16);
        let top_line = snap
            .lines()
            .find(|line| line.starts_with("╭─"))
            .unwrap_or_else(|| panic!("missing btw top border at width {width}:\n{snap}"));
        assert!(
            top_line.ends_with("─╮"),
            "btw top border must reach right edge at width {width}: {top_line:?}"
        );
        assert_eq!(
            UnicodeWidthStr::width(top_line),
            usize::from(width),
            "btw top border width mismatch at {width}: {top_line:?}"
        );
    }
    state.close_overlay();

    state.open_setup_wizard();
    for width in [24u16, 48, 80, 120] {
        let snap = screen(&state, width, 18);
        let top_line = snap
            .lines()
            .find(|line| line.starts_with("╭─"))
            .unwrap_or_else(|| panic!("missing wizard top border at width {width}:\n{snap}"));
        assert!(
            top_line.ends_with('╮'),
            "wizard top border must reach right edge at width {width}: {top_line:?}"
        );
        assert_eq!(
            UnicodeWidthStr::width(top_line),
            usize::from(width),
            "wizard top border width mismatch at {width}: {top_line:?}"
        );
    }

    // 3. SetupWizard Scene 3 cycling Row 0 ("Default Model") does NOT mutate provider/auth_env_var,
    //    and Scene 6 `Left` navigates back to Scene 5 (`ThemeKeybindings`) matching its hint.
    dispatch_terminal_key(&mut state, press(KeyCode::Enter)); // -> Scene 2 (ProviderAuth)
    dispatch_terminal_key(&mut state, press(KeyCode::Right)); // -> openai / OPENAI_API_KEY / gpt-5
    dispatch_terminal_key(&mut state, press(KeyCode::Enter)); // -> Scene 3 (ModelEffort)
    dispatch_terminal_key(&mut state, press(KeyCode::Right)); // cycle Row 0 ("Default Model")
    if let Some(Overlay::SetupWizard(wizard)) = state.overlay() {
        assert_eq!(wizard.scene(), SetupWizardScene::ModelEffort);
        assert_eq!(wizard.selected_provider(), "openai");
        assert_eq!(wizard.selected_auth_env_var(), "OPENAI_API_KEY");
        assert_eq!(wizard.selected_model_id(), "gpt-5-mini");
    } else {
        panic!("expected SetupWizard on Scene 3");
    }

    // Advance to Scene 6 (`Confirm`), then press `Left` -> must return to Scene 5 (`ThemeKeybindings`).
    dispatch_terminal_key(&mut state, press(KeyCode::Enter)); // -> Scene 4
    dispatch_terminal_key(&mut state, press(KeyCode::Enter)); // -> Scene 5
    dispatch_terminal_key(&mut state, press(KeyCode::Enter)); // -> Scene 6 (Confirm)
    assert!(matches!(
        state.overlay(),
        Some(Overlay::SetupWizard(wizard)) if wizard.scene() == SetupWizardScene::Confirm
    ));
    dispatch_terminal_key(&mut state, press(KeyCode::Left));
    assert!(matches!(
        state.overlay(),
        Some(Overlay::SetupWizard(wizard)) if wizard.scene() == SetupWizardScene::ThemeKeybindings
    ));
}
