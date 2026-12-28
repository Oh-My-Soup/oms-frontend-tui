//! Behavior tests for user-editable `keybindings.yml`, conflict detection, binding-aware
//! `/hotkeys`, Vim modal composer editing, mid-turn steering / follow-up queues, composable
//! `DockHud`, and customizable `StatusBarPreset` segments.

#![forbid(unsafe_code)]

use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use oms_contracts::{
    ApprovalRequest, ApprovalSeverity, ArtifactDigest, AuthorizationBinding, BranchId,
    CapabilityEpoch, ContentDigest, EngineEvent, LeaseEpoch, LogicalCallId, PolicyEpoch,
    ResourceHandleId, RunId, SessionId, SpeculationClass, TurnId,
};
use oms_frontend_tui::{
    ApprovalChoice, ApprovalIndicator, CustomWidgetSlot, DockSlotKind, InteractiveTuiSession,
    JobLineEntry, JobStatus, KeyActionId, KeyChord, KeyDispatchOutcome, KeybindingLoadError,
    KeybindingMap, KeybindingScope, MAX_STEERING_QUEUE_ITEMS, Overlay, QueuedMessageOutcome,
    StatusAttachment, StatusBarInput, StatusBarPreset, StatusSegmentId, StatusSegmentMetadata,
    StatusSegmentRegistry, SteeringKind, SteeringQueue, SubagentHudEntry, SubagentStatus,
    ThinkingEffort, TodoStatus, TranscriptEntry, TrustedTuiApprovalChannel, TuiAction, TuiAppState,
    UiChromeConfig, VimMode, VimOperator, WorkerRequest, buffer_to_string, dispatch_terminal_key,
    render_oh_my_soup_to_test_buffer, render_status_bar_with_preset,
};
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

fn type_keys(state: &mut TuiAppState, keys: &str) {
    for ch in keys.chars() {
        dispatch_terminal_key(state, press(KeyCode::Char(ch)));
    }
}

fn screen(state: &TuiAppState, width: u16, height: u16) -> String {
    buffer_to_string(&render_oh_my_soup_to_test_buffer(state, width, height))
}

fn sample_approval(id: &str) -> ApprovalRequest {
    ApprovalRequest {
        approval_id: id.to_owned(),
        severity: ApprovalSeverity::High,
        summary: "Run privileged command".to_owned(),
        requested_capabilities: Vec::new(),
        binding: AuthorizationBinding {
            module_digest: ArtifactDigest::sha256_of(b"mod"),
            tool_id: "shell".to_owned(),
            finalized_op_digest: ContentDigest::sha256_of(b"op"),
            resolved_resource_ids: vec![ResourceHandleId::new("workspace").unwrap()],
            logical_call_id: LogicalCallId::new(1),
            session_id: SessionId::initial(),
            branch_id: BranchId::initial(),
            lease_epoch: LeaseEpoch::initial(),
            policy_epoch: PolicyEpoch::initial(),
            capability_epoch: CapabilityEpoch::initial(),
        },
        speculation_class: SpeculationClass::None,
    }
}

// ============================================================================
// Keybindings (`keybindings.yml`), conflict detection & binding-aware `/hotkeys`
// ============================================================================

#[test]
fn keybindings_yaml_applies_overrides_migrates_legacy_names_and_falls_back_to_defaults() {
    let yaml = r#"
# Custom user overrides
app.transcript.search: "ctrl+f"
retry: ["f6", "alt+u"]
followUp:
  - ctrl+k
  - alt+q
app.suspend: []
unknown.custom.action: "alt+x"
"#;
    let map = KeybindingMap::from_yaml_str(yaml).expect("parse valid keybindings.yml");

    // Overridden binding works and original default no longer matches
    assert!(map.is_overridden(KeyActionId::AppTranscriptSearch));
    assert!(map.matches(KeyActionId::AppTranscriptSearch, ctrl('f')));
    assert!(!map.matches(KeyActionId::AppTranscriptSearch, alt('/')));

    // Legacy names migrated (`retry` -> `app.retry`, `followUp` -> `app.message.followUp`)
    assert!(map.matches(KeyActionId::AppRetry, press(KeyCode::F(6))));
    assert!(map.matches(KeyActionId::AppRetry, alt('u')));
    assert!(map.matches(KeyActionId::AppMessageFollowUp, ctrl('k')));
    assert!(map.matches(KeyActionId::AppMessageFollowUp, alt('q')));

    // Explicit empty sequence unbinds the action
    assert_eq!(map.bindings_for(KeyActionId::AppSuspend), []);
    assert!(!map.matches(KeyActionId::AppSuspend, ctrl('z')));

    // Unconfigured actions fall back cleanly to built-in defaults
    assert!(!map.is_overridden(KeyActionId::AppThinkingCycle));
    assert!(map.matches(KeyActionId::AppThinkingCycle, press(KeyCode::BackTab)));

    // Unknown action names are recorded for diagnostics without crashing
    assert_eq!(map.unknown_actions(), &["unknown.custom.action".to_owned()]);
}

#[test]
fn keybindings_detects_same_scope_conflicts_and_hotkeys_overlay_renders_active_bindings() {
    let yaml = r#"
app.retry: "ctrl+t"
app.thinking.toggle: "ctrl+t"
app.transcript.search: "ctrl+f"
"#;
    let mut state = TuiAppState::oh_my_soup();
    state
        .load_keybindings_yaml(yaml)
        .expect("load conflicting keybindings");

    let conflicts = state.keybindings.detect_conflicts();
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].scope, KeybindingScope::Global);
    assert_eq!(conflicts[0].chord, KeyChord::ctrl(KeyCode::Char('t')));
    assert!(conflicts[0].actions.contains(&KeyActionId::AppRetry));
    assert!(
        conflicts[0]
            .actions
            .contains(&KeyActionId::AppThinkingToggle)
    );

    // Overridden `ctrl+f` now opens transcript search directly through terminal dispatch
    assert_eq!(
        dispatch_terminal_key(&mut state, ctrl('f')),
        KeyDispatchOutcome::None
    );
    assert!(matches!(
        state.overlay(),
        Some(Overlay::TranscriptSearch(_))
    ));
    state.close_overlay();

    // `/hotkeys` opens the binding-aware overlay showing custom bindings & conflicts
    state.execute_slash_command("/hotkeys");
    assert!(matches!(state.overlay(), Some(Overlay::Hotkeys(_))));
    let snap = screen(&state, 120, 32);
    assert!(snap.contains("Keybindings (/hotkeys)"), "{snap}");
    assert!(snap.contains("[custom]"), "{snap}");
    assert!(snap.contains("[CONFLICT]"), "{snap}");
    assert!(snap.contains("Conflict (1 total)"), "{snap}");

    // Typing into the `/hotkeys` filter narrows directly to the overridden `Ctrl+F` binding
    type_keys(&mut state, "transcript.search");
    let filtered_snap = screen(&state, 120, 32);
    assert!(filtered_snap.contains("Ctrl+F"), "{filtered_snap}");
    assert!(filtered_snap.contains("[custom]"), "{filtered_snap}");
}

#[test]
fn keybindings_yaml_loader_parses_yaml_and_json_returns_diagnostics_and_rejects_oversized_input() {
    // Empty document gracefully yields defaults with zero warnings
    let mut state = TuiAppState::oh_my_soup();
    let empty_report = state
        .load_keybindings_yaml("")
        .expect("empty input yields defaults");
    assert!(!empty_report.has_warnings());
    assert_eq!(state.keybindings, KeybindingMap::defaults());

    // Legacy JSON document parses cleanly with zero ambient file I/O
    let json_report = state
        .load_keybindings_yaml(r#"{"app.retry": "f9"}"#)
        .expect("load legacy json");
    assert!(!json_report.has_warnings());
    assert!(
        state
            .keybindings
            .matches(KeyActionId::AppRetry, press(KeyCode::F(9)))
    );

    // Structured diagnostics report both unknown actions and same-scope conflicts
    let diag_yaml = "app.retry: ctrl+t\napp.thinking.toggle: ctrl+t\nunknown.action: alt+x\n";
    let report = state
        .load_keybindings_yaml(diag_yaml)
        .expect("load yaml with diagnostics");
    assert!(report.has_warnings());
    assert_eq!(report.unknown_actions, vec!["unknown.action".to_owned()]);
    assert_eq!(report.conflicts.len(), 1);
    assert_eq!(report.warning_messages().len(), 2);

    // Syntax error fails closed and leaves previous active keybindings intact
    let prev = state.keybindings.clone();
    assert!(matches!(
        state.load_keybindings_yaml("not a valid line without colon\n"),
        Err(KeybindingLoadError::Syntax { line: 1, .. })
    ));
    assert_eq!(state.keybindings, prev);

    // Oversized input fails closed
    let huge = "a".repeat(oms_frontend_tui::MAX_KEYBINDINGS_FILE_BYTES + 16);
    assert_eq!(
        KeybindingMap::from_yaml_str(&huge),
        Err(KeybindingLoadError::FileTooLarge)
    );
}

// ============================================================================
// Vim modal composer editing (`Normal`/`Insert`/`Visual`/`CommandLine`)
// ============================================================================

#[test]
fn vim_normal_motions_counts_operators_register_paste_and_undo_work_accurately() {
    let mut state = TuiAppState::oh_my_soup();
    state.execute_slash_command("/settings vim on");
    assert!(state.chrome.vim_mode);
    assert!(state.vim.is_enabled());
    assert_eq!(state.vim.mode(), VimMode::Normal);

    state
        .composer
        .set_text("alpha beta gamma\nsecond line\nthird line");
    // `gg` jumps to line 1 col 0; `2w` jumps two words forward to "gamma"
    type_keys(&mut state, "gg");
    assert_eq!(state.composer.cursor_byte(), 0);
    type_keys(&mut state, "2w");
    assert_eq!(state.composer.cursor_byte(), "alpha beta ".len());

    // `b` steps back to "beta", `e` steps to end of "beta" ('a')
    type_keys(&mut state, "b");
    assert_eq!(state.composer.cursor_byte(), "alpha ".len());
    type_keys(&mut state, "e");
    assert_eq!(state.composer.cursor_byte(), "alpha bet".len());

    // `0` goes to line start, `$` goes to last char of line 1
    type_keys(&mut state, "0");
    assert_eq!(state.composer.cursor_byte(), 0);
    type_keys(&mut state, "$");
    assert_eq!(state.composer.cursor_byte(), "alpha beta gamm".len());

    // `G` jumps to last line ("third line"), `k` moves up to "second line", `j` back down
    type_keys(&mut state, "G");
    assert_eq!(
        state.composer.cursor_byte(),
        "alpha beta gamma\nsecond line\n".len()
    );
    type_keys(&mut state, "k");
    assert_eq!(state.composer.cursor_byte(), "alpha beta gamma\n".len());
    type_keys(&mut state, "j");
    assert_eq!(
        state.composer.cursor_byte(),
        "alpha beta gamma\nsecond line\n".len()
    );

    // Operator-pending state indicator (`2d` shows before motion completes)
    type_keys(&mut state, "gg");
    type_keys(&mut state, "2d");
    assert_eq!(state.vim.pending_operator(), Some(VimOperator::Delete));
    assert_eq!(state.vim.pending_indicator(), "2d");
    // Completing with `w` deletes 2 words ("alpha beta ") and stores in register
    type_keys(&mut state, "w");
    assert_eq!(state.composer.text(), "gamma\nsecond line\nthird line");
    assert_eq!(state.vim.register(), "alpha beta ");

    // `u` undoes the `2dw` deletion cleanly
    type_keys(&mut state, "u");
    assert_eq!(
        state.composer.text(),
        "alpha beta gamma\nsecond line\nthird line"
    );

    // `yy` yanks line 1 linewise, `j` moves to line 2, `p` pastes below line 2
    type_keys(&mut state, "ggyyjp");
    assert!(state.vim.is_register_linewise());
    assert_eq!(
        state.composer.text(),
        "alpha beta gamma\nsecond line\nalpha beta gamma\nthird line"
    );

    // `dd` deletes the pasted line, `x` deletes one char under cursor
    type_keys(&mut state, "ddggx");
    assert_eq!(
        state.composer.text(),
        "lpha beta gamma\nsecond line\nthird line"
    );
}

#[test]
fn vim_insert_append_open_line_visual_change_and_command_line_modes_work() {
    let mut state = TuiAppState::oh_my_soup();
    state.set_vim_mode(true);
    state.composer.set_text("hello world");
    type_keys(&mut state, "0");

    // `cw` deletes "hello" (preserving the trailing space, like Vim `ce`) and switches to Insert
    type_keys(&mut state, "cw");
    assert_eq!(state.vim.mode(), VimMode::Insert);
    type_keys(&mut state, "hi");
    dispatch_terminal_key(&mut state, press(KeyCode::Esc));
    assert_eq!(state.vim.mode(), VimMode::Normal);
    assert_eq!(state.composer.text(), "hi world");

    // `o` opens a new line below in Insert mode; `O` opens above
    type_keys(&mut state, "o");
    assert_eq!(state.vim.mode(), VimMode::Insert);
    type_keys(&mut state, "below");
    dispatch_terminal_key(&mut state, press(KeyCode::Esc));
    type_keys(&mut state, "O");
    type_keys(&mut state, "middle");
    dispatch_terminal_key(&mut state, press(KeyCode::Esc));
    assert_eq!(state.composer.text(), "hi world\nmiddle\nbelow");

    // Visual mode (`vllly`) yanks 4 characters and returns to Normal
    type_keys(&mut state, "gg0vly");
    assert_eq!(state.vim.mode(), VimMode::Normal);
    assert_eq!(state.vim.register(), "hi");

    // `a` appends after cursor
    type_keys(&mut state, "0a!");
    dispatch_terminal_key(&mut state, press(KeyCode::Esc));
    assert!(state.composer.text().starts_with("h!i world"));

    // Command-line mode `:q` quits, `:help` executes `/help`
    type_keys(&mut state, ":help");
    assert_eq!(state.vim.mode(), VimMode::CommandLine);
    assert_eq!(state.vim.command_line(), Some("help"));
    dispatch_terminal_key(&mut state, press(KeyCode::Enter));
    assert_eq!(state.vim.mode(), VimMode::Normal);
    assert_eq!(state.transcript.len(), 1);

    type_keys(&mut state, ":q");
    assert_eq!(
        dispatch_terminal_key(&mut state, press(KeyCode::Enter)),
        KeyDispatchOutcome::Quit
    );
}

#[test]
fn vim_delete_yank_and_paste_keep_the_content_of_a_collapsed_paste() {
    let paste = ["row"; 12].join("\n");
    for (keys, expected) in [
        // Without the chip, only its label would come back.
        ("ggddp", format!("after\n{paste} end")),
        ("ggyyjp", format!("{paste} end\nafter\n{paste} end")),
        ("ggyyP", format!("{paste} end\n{paste} end\nafter")),
        ("gg0x$p", format!(" end{paste}\nafter")),
        ("gg0vyj$p", format!("{paste} end\nafter{paste}")),
        ("ggdd2p", format!("after\n{paste} end\n{paste} end")),
    ] {
        let mut state = TuiAppState::oh_my_soup();
        assert!(state.composer.insert_pasted_text(&paste, false).is_some());
        state.composer.insert_str(" end\nafter");
        state.set_vim_mode(true);
        type_keys(&mut state, keys);
        assert_eq!(state.composer.expanded_text(), expected, "{keys}");
        assert!(state.composer.text().contains("[Paste #1"), "{keys}");
    }
}

// ============================================================================
// Mid-turn steering (`Ctrl+Enter`) & follow-up (`Ctrl+Q`) queue + `Alt+Up`
// ============================================================================

#[test]
fn a_queued_message_ends_up_in_exactly_one_place() {
    let mut state = TuiAppState::oh_my_soup();
    let queued: Vec<u64> = ["first", "second", "third"]
        .into_iter()
        .filter_map(|text| state.enqueue_steering(SteeringKind::Steer, text))
        .collect();
    let [first, second, third] = queued[..] else {
        panic!("{queued:?}");
    };

    let text = "first".to_owned();
    state.queued_message_left(first, QueuedMessageOutcome::Started { text });
    assert_eq!(
        state.transcript,
        [TranscriptEntry::User {
            text: "first".to_owned()
        }]
    );
    assert!(state.composer.is_empty());

    // The user has typed on while the host was asked. The cursor stays where they type.
    state.composer.set_text("a draft");
    state.composer.move_left();
    let text = "second".to_owned();
    state.queued_message_left(second, QueuedMessageOutcome::Returned { text });
    type_keys(&mut state, "f");
    assert_eq!(state.composer.text(), "second\na drafft");
    assert_eq!(state.transcript.len(), 1);

    state.queued_message_left(third, QueuedMessageOutcome::Dropped);
    assert!(state.steering_queue.is_empty());
    assert_eq!(state.composer.text(), "second\na drafft");
    assert_eq!(state.transcript.len(), 1);
}

#[tokio::test]
async fn steering_and_followup_queues_render_above_composer_and_dequeue_with_alt_up() {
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
    // Simulate active turn in flight
    session.state.apply_event(&EngineEvent::TurnStarted {
        session_id: SessionId::initial(),
        run_id: RunId::new(1),
        turn_id: TurnId::new(1),
    });

    // `Ctrl+Q` queues follow-up when a worker is connected, a turn is active, and draft is a prompt
    session
        .state
        .composer
        .set_text("write docs after turn finishes");
    assert!(!session.handle_key_event(ctrl('q')).await.unwrap());
    assert_eq!(
        worker_rx.try_recv().unwrap(),
        WorkerRequest::Action(TuiAction::EnqueueFollowUp {
            id: 1,
            text: "write docs after turn finishes".to_owned(),
        })
    );
    assert!(session.state.composer.is_empty());
    assert_eq!(session.state.steering_queue.follow_up_count(), 1);

    // `Ctrl+Enter` queues a steering message when a worker is connected
    session
        .state
        .composer
        .set_text("stop and focus on parser.rs");
    assert!(
        !session
            .handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL))
            .await
            .unwrap()
    );
    assert_eq!(
        worker_rx.try_recv().unwrap(),
        WorkerRequest::Action(TuiAction::SubmitSteering {
            id: 2,
            text: "stop and focus on parser.rs".to_owned(),
        })
    );
    assert_eq!(session.state.steering_queue.steer_count(), 1);
    assert_eq!(session.state.steering_queue.len(), 2);

    // Pending queue widget renders visibly above the composer
    let snap = screen(&session.state, 96, 28);
    assert!(snap.contains("Steering after this turn · 1"), "{snap}");
    assert!(snap.contains("stop and focus on parser.rs"), "{snap}");
    assert!(snap.contains("After yield · 1"), "{snap}");
    assert!(snap.contains("write docs after turn finishes"), "{snap}");
    assert!(snap.contains("to dequeue & edit"), "{snap}");

    // `Alt+Up` asks the host for the newest one. It can have started already, so until the answer
    // neither the queue nor the draft changes.
    session.state.composer.set_text("half a thought");
    assert!(
        !session
            .handle_key_event(KeyEvent::new(KeyCode::Up, KeyModifiers::ALT))
            .await
            .unwrap()
    );
    assert_eq!(
        worker_rx.try_recv().unwrap(),
        WorkerRequest::Action(TuiAction::DequeueToComposer { id: 2 })
    );
    assert_eq!(session.state.composer.text(), "half a thought");
    assert_eq!(session.state.steering_queue.len(), 2);

    // Queue respects bounded capacity and prioritizes Steer over FollowUp when popping ready
    let mut bounded = SteeringQueue::new();
    bounded.enqueue(SteeringKind::FollowUp, "later", 1);
    bounded.enqueue(SteeringKind::Steer, "urgent", 2);
    assert_eq!(
        bounded.pop_next_ready().map(|msg| msg.text),
        Some("urgent".to_owned())
    );
    assert_eq!(
        bounded.pop_next_ready().map(|msg| msg.text),
        Some("later".to_owned())
    );
    for idx in 0..MAX_STEERING_QUEUE_ITEMS {
        assert!(
            bounded
                .enqueue(SteeringKind::FollowUp, format!("msg {idx}"), idx as u64)
                .is_some()
        );
    }
    assert!(
        bounded
            .enqueue(SteeringKind::FollowUp, "overflow", 999)
            .is_none()
    );
}

// ============================================================================
// Composable multi-slot `DockHud` & `StatusBarPreset` / `StatusSegmentRegistry`
// ============================================================================

#[test]
fn composable_dock_hud_renders_all_five_slot_types_sanitized_and_yields_to_approval() {
    let mut state = TuiAppState::oh_my_soup();
    state
        .dock_hud
        .todos
        .upsert("t1", "Parse YAML", TodoStatus::Completed);
    state
        .dock_hud
        .todos
        .upsert("t2", "Build \x1b[31mHUD\x1b[0m", TodoStatus::InProgress);
    state.dock_hud.subagents.upsert(&SubagentHudEntry {
        agent_id: "sub-1".to_owned(),
        role: "Verifier".to_owned(),
        model: "sonnet-4".to_owned(),
        status: SubagentStatus::Running,
        tokens: 4_200,
        elapsed_secs: 12,
    });
    state.dock_hud.jobs.upsert(&JobLineEntry {
        job_id: "job-7".to_owned(),
        command: "cargo test".to_owned(),
        status: JobStatus::Running,
        progress: Some("42/50".to_owned()),
        elapsed_secs: 9,
    });
    state
        .dock_hud
        .tangents
        .upsert("btw-1", "What does CS-25 require?", "streaming");
    state.dock_hud.upsert_custom_slot(CustomWidgetSlot::new(
        "gpu",
        "GPU Telemetry",
        vec!["VRAM 18.2 / 24.0 GB".to_owned()],
        10,
    ));

    let snap = screen(&state, 100, 32);
    assert!(snap.contains("Tasks 1/2"), "{snap}");
    assert!(snap.contains("Build HUD"), "{snap}");
    assert!(!snap.contains("\x1b["), "escape sequence leaked:\n{snap}");
    assert!(snap.contains("subagent Verifier (sonnet-4)"), "{snap}");
    assert!(snap.contains("job [job-7] cargo test"), "{snap}");
    assert!(
        snap.contains("/btw [streaming] What does CS-25 require?"),
        "{snap}"
    );
    assert!(snap.contains("GPU Telemetry"), "{snap}");
    assert!(snap.contains("VRAM 18.2 / 24.0 GB"), "{snap}");

    // Custom slot ordering is respected
    state
        .dock_hud
        .set_slot_order(vec![DockSlotKind::Jobs, DockSlotKind::Todo]);
    assert_eq!(state.dock_hud.slot_order().len(), 2);

    // Trusted approval dialog strictly supersedes all HUD slots and overlays
    state.open_hotkeys_overlay();
    state.show_approval_modal(sample_approval("appr-hud-1"));
    let appr_snap = screen(&state, 100, 32);
    assert!(appr_snap.contains("Run privileged command"), "{appr_snap}");
    assert!(!appr_snap.contains("GPU Telemetry"), "{appr_snap}");
    assert_eq!(
        dispatch_terminal_key(&mut state, press(KeyCode::Char('y'))),
        KeyDispatchOutcome::TrustedApproval {
            approval_id: "appr-hud-1".to_owned(),
            choice: ApprovalChoice::ApproveOnce,
        }
    );
}

#[test]
fn status_bar_presets_and_segment_registry_render_telemetry_and_preserve_approval_badge() {
    let theme = oms_frontend_tui::OmsTheme::dark();
    let input = StatusBarInput {
        model_label: "claude-sonnet-4",
        thinking_effort: ThinkingEffort::High,
        cwd_display: "/home/ada/oms",
        home_dir: Some("/home/ada"),
        git_branch: Some("feat/status-presets"),
        git_dirty: true,
        context_used_tokens: 64_000,
        context_window_tokens: 128_000,
        turn_running: false,
        awaiting_approval: false,
        approval: ApprovalIndicator::Yolo,
        elapsed_secs: 0,
        now_ms: 1_000,
        unused_gauge_color: theme.border,
    };
    let meta = StatusSegmentMetadata {
        input_tokens: 12_000,
        output_tokens: 3_500,
        session_cost_usd: Some(0.0825),
        service_tier: Some("priority".to_owned()),
        daemon_status: Some("ok".to_owned()),
        mesh_peers: 3,
        vim_badge: Some("NORMAL".to_owned()),
        active_subagents: 2,
        active_jobs: 1,
        tok_per_sec: Some(48.5),
    };
    let mut registry = StatusSegmentRegistry::new();

    let detailed = render_status_bar_with_preset(
        &theme,
        &input,
        StatusAttachment::TopBorder,
        160,
        StatusBarPreset::Detailed,
        &registry,
        &meta,
    );
    let detailed_text: String = detailed
        .spans
        .iter()
        .map(|sp| sp.content.as_ref())
        .collect();
    assert!(detailed_text.contains("YOLO"), "{detailed_text}");
    assert!(detailed_text.contains("[NORMAL]"), "{detailed_text}");
    assert!(
        detailed_text.contains("feat/status-presets*"),
        "{detailed_text}"
    );
    assert!(detailed_text.contains("$0.0825"), "{detailed_text}");
    assert!(detailed_text.contains("ctx 50%/128K"), "{detailed_text}");
    assert!(detailed_text.contains("tier:priority"), "{detailed_text}");
    assert!(
        detailed_text.contains("daemon:ok mesh:3"),
        "{detailed_text}"
    );

    // Disabling Approval segment is ignored for safety
    registry.disable(StatusSegmentId::Approval);
    registry.disable(StatusSegmentId::GitBranch);
    let custom_segments = registry.segments_for_preset(StatusBarPreset::Detailed);
    assert!(custom_segments.contains(&StatusSegmentId::Approval));
    assert!(!custom_segments.contains(&StatusSegmentId::GitBranch));

    // Compact preset includes model + context % without cwd/git
    let compact = render_status_bar_with_preset(
        &theme,
        &input,
        StatusAttachment::TopBorder,
        100,
        StatusBarPreset::Compact,
        &registry,
        &meta,
    );
    let compact_text: String = compact.spans.iter().map(|sp| sp.content.as_ref()).collect();
    assert!(compact_text.contains("claude-sonnet-4"), "{compact_text}");
    assert!(compact_text.contains("ctx 50%/128K"), "{compact_text}");
}
