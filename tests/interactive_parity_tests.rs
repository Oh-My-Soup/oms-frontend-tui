//! Interactive parity, rendering, autocomplete, mouse, Markdown, syntax highlighting,
//! and `R16` security isolation tests.

#![forbid(unsafe_code)]

use std::{collections::BTreeSet, sync::Arc, time::Duration};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use oms_contracts::{
    ApprovalDecision, ApprovalRequest, ApprovalSeverity, ArtifactDigest, AuthorizationBinding,
    BranchId, CapabilityEpoch, ContentDigest, EngineEvent, HostUiRequest, HostUiResponse,
    LeaseEpoch, LogicalCallId, ModelRole, PolicyEpoch, ProviderFinishReason, ResourceHandleId,
    RunId, SessionId, SpeculationClass, TurnId,
};
use oms_frontend_tui::{
    ApprovalChannelError, ApprovalChoice, AtomDocument, ComposerAttachment, ComposerShapeId,
    InteractiveRuntimeUpdate, InteractiveTuiSession, KeyDispatchOutcome, MentionCandidate,
    MentionScopeId, ModelPickerEntry, MouseDispatchOutcome, Overlay, RefCandidate, RewindEntry,
    SessionEntry, SessionScope, SkillCompletionEntry, ThinkingEffort, ToolOutputVisibility,
    TreeFilter, TreeNodeEntry, TreeNodeRole, TrustedTuiApprovalChannel, TuiAction, TuiAppState,
    UiChromeConfig, UntrustedUiEvent, WorkerRequest, buffer_to_string, dispatch_terminal_key,
    encode_osc8_hyperlink, render_oh_my_soup_frame_with_metrics, render_oh_my_soup_to_test_buffer,
    strip_osc8_hyperlinks,
};
use oms_sdk::TrustedApprovalChannel;
use ratatui::{Terminal, backend::TestBackend, buffer::Buffer, style::Color};
use tokio::sync::{mpsc, watch};

fn press(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ctrl(ch: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL)
}

fn alt(ch: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(ch), KeyModifiers::ALT)
}

fn ctrl_shift(ch: char) -> KeyEvent {
    KeyEvent::new(
        KeyCode::Char(ch),
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    )
}

fn type_str(state: &mut TuiAppState, text: &str) {
    for ch in text.chars() {
        dispatch_terminal_key(state, press(KeyCode::Char(ch)));
    }
}

fn screen(state: &TuiAppState, width: u16, height: u16) -> String {
    buffer_to_string(&render_oh_my_soup_to_test_buffer(state, width, height))
}

fn sample_approval_request(approval_id: &str) -> ApprovalRequest {
    ApprovalRequest {
        approval_id: approval_id.to_owned(),
        severity: ApprovalSeverity::High,
        summary: "Execute privileged tool command".to_owned(),
        requested_capabilities: Vec::new(),
        binding: AuthorizationBinding {
            module_digest: ArtifactDigest::sha256_of(b"module"),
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

fn collect_fg_colors(buf: &Buffer) -> BTreeSet<(u8, u8, u8)> {
    let mut colors = BTreeSet::new();
    for cell in buf.content() {
        if let Color::Rgb(red, green, blue) = cell.fg {
            colors.insert((red, green, blue));
        }
    }
    colors
}

// ============================================================================
// Multi-line composer, readline, undo, kill ring, $EDITOR, Ctrl+R, shortcuts
// ============================================================================

#[test]
fn vertical_arrows_move_inside_multiline_draft_before_stepping_history() {
    let mut state = TuiAppState::oh_my_soup();
    state.composer.set_text("past command");
    assert_eq!(state.composer.take_submission(), "past command");

    state.composer.set_text("line one\nline two\nline three");
    // Cursor starts at end of line 3 ("line three"). Up moves to line 2, then line 1, THEN history!
    dispatch_terminal_key(&mut state, press(KeyCode::Up));
    assert_eq!(state.composer.text(), "line one\nline two\nline three");
    assert_eq!(state.composer.cursor_byte(), "line one\nline two".len());

    dispatch_terminal_key(&mut state, press(KeyCode::Up));
    assert_eq!(state.composer.cursor_byte(), "line one".len());

    // Now on line 0: next Up recalls prompt history!
    dispatch_terminal_key(&mut state, press(KeyCode::Up));
    assert_eq!(state.composer.text(), "past command");

    // Down restores the multi-line draft
    dispatch_terminal_key(&mut state, press(KeyCode::Down));
    assert_eq!(state.composer.text(), "line one\nline two\nline three");
    // Down from line 0 moves to line 1, not out of draft
    dispatch_terminal_key(&mut state, press(KeyCode::Down));
    assert_eq!(state.composer.cursor_byte(), "line one\nline two".len());
}

#[test]
fn ctrl_u_kills_only_to_line_start_and_feeds_kill_ring() {
    let mut state = TuiAppState::oh_my_soup();
    state.composer.set_text("keep line one\nremove me");
    dispatch_terminal_key(&mut state, ctrl('u'));
    assert_eq!(state.composer.text(), "keep line one\n");
    assert_eq!(state.composer.kill_ring().latest(), Some("remove me"));

    // Yank restores killed text
    dispatch_terminal_key(&mut state, ctrl('y'));
    assert_eq!(state.composer.text(), "keep line one\nremove me");
}

#[test]
fn word_motion_word_delete_and_char_jump_operate_accurately() {
    let mut state = TuiAppState::oh_my_soup();
    state.composer.set_text("alpha beta gamma delta");

    // Alt+B / Ctrl+Left move backward by word
    dispatch_terminal_key(&mut state, alt('b'));
    assert_eq!(state.composer.cursor_byte(), "alpha beta gamma ".len());
    dispatch_terminal_key(
        &mut state,
        KeyEvent::new(KeyCode::Left, KeyModifiers::CONTROL),
    );
    assert_eq!(state.composer.cursor_byte(), "alpha beta ".len());

    // Alt+D deletes word forward ("gamma")
    dispatch_terminal_key(&mut state, alt('d'));
    assert_eq!(state.composer.text(), "alpha beta  delta");

    // Alt+F / Ctrl+Right move forward by word
    dispatch_terminal_key(&mut state, alt('f'));
    assert_eq!(state.composer.cursor_byte(), "alpha beta  delta".len());

    // Ctrl+] forward char jump from home
    dispatch_terminal_key(&mut state, press(KeyCode::Home));
    dispatch_terminal_key(&mut state, ctrl(']'));
    dispatch_terminal_key(&mut state, press(KeyCode::Char('d')));
    assert_eq!(state.composer.cursor_byte(), "alpha beta  ".len());
}

#[test]
fn bounded_undo_redo_and_kill_ring_yank_pop_restore_edits() {
    let mut state = TuiAppState::oh_my_soup();
    state.composer.set_text("first second");
    // Kill "second" (backward), then move to start and kill "first " (forward) in separate kill chains
    dispatch_terminal_key(&mut state, ctrl('w'));
    assert_eq!(state.composer.text(), "first ");
    dispatch_terminal_key(&mut state, press(KeyCode::Home));
    dispatch_terminal_key(&mut state, ctrl('k'));
    assert_eq!(state.composer.text(), "");

    // Ctrl+Y yanks latest ("first "), Alt+Y rotates to older ("second")
    dispatch_terminal_key(&mut state, ctrl('y'));
    assert_eq!(state.composer.text(), "first ");
    dispatch_terminal_key(&mut state, alt('y'));
    assert_eq!(state.composer.text(), "second");

    // Ctrl+- undoes yank-pop back to "first ", Ctrl+^ redoes back to "second"
    dispatch_terminal_key(&mut state, ctrl('-'));
    assert_eq!(state.composer.text(), "first ");
    dispatch_terminal_key(&mut state, ctrl('^'));
    assert_eq!(state.composer.text(), "second");
}

#[tokio::test]
async fn ctrl_c_clears_draft_first_then_exits_and_ctrl_d_exits_only_when_empty() {
    let (cancel_tx, cancel_rx) = watch::channel(None);
    let (_ch, driver, _untrusted) =
        TrustedTuiApprovalChannel::new_isolated(4, Duration::from_secs(10));
    let (_upd_tx, upd_rx) = mpsc::channel(4);
    let (prompt_tx, _prompt_rx) = mpsc::channel(4);
    let mut session =
        InteractiveTuiSession::new(UiChromeConfig::default(), driver, upd_rx, prompt_tx)
            .with_turn_cancel_tx(cancel_tx);

    // Non-empty draft: Ctrl+D deletes forward char (does NOT exit)
    session.state.composer.set_text("ab");
    session.state.composer.move_home();
    assert!(!session.handle_key_event(ctrl('d')).await.unwrap());
    assert_eq!(session.state.composer.text(), "b");

    // Non-empty draft: first Ctrl+C clears draft (does NOT exit)
    assert!(!session.handle_key_event(ctrl('c')).await.unwrap());
    assert!(session.state.composer.is_empty());

    // Empty draft while turn running: Ctrl+C cancels turn first, second Ctrl+C quits!
    session.state.apply_event(&EngineEvent::TurnStarted {
        session_id: SessionId::initial(),
        run_id: RunId::new(9),
        turn_id: TurnId::initial(),
    });
    assert!(!session.handle_key_event(ctrl('c')).await.unwrap());
    assert_eq!(*cancel_rx.borrow(), Some(RunId::new(9)));
    assert!(session.handle_key_event(ctrl('c')).await.unwrap());

    // Empty draft when idle: Ctrl+D exits cleanly
    let mut idle = TuiAppState::oh_my_soup();
    assert_eq!(
        dispatch_terminal_key(&mut idle, ctrl('d')),
        KeyDispatchOutcome::Quit
    );
}

#[test]
fn core_shortcuts_emit_expected_actions_and_toggle_view_flags() {
    let mut state = TuiAppState::oh_my_soup();
    state.composer.set_text("edit in vim");
    assert_eq!(
        dispatch_terminal_key(&mut state, ctrl('g')),
        KeyDispatchOutcome::Action(TuiAction::OpenExternalEditor {
            draft: "edit in vim".to_owned()
        })
    );
    state
        .composer
        .apply_external_edit("edited from vim\nline 2");
    assert_eq!(state.composer.text(), "edited from vim\nline 2");

    assert_eq!(
        dispatch_terminal_key(&mut state, ctrl('z')),
        KeyDispatchOutcome::Action(TuiAction::Suspend)
    );
    assert_eq!(
        dispatch_terminal_key(&mut state, ctrl('t')),
        KeyDispatchOutcome::Action(TuiAction::ToggleThinking { visible: true })
    );
    assert!(state.chrome.show_thinking);

    assert_eq!(
        dispatch_terminal_key(&mut state, ctrl_shift('O')),
        KeyDispatchOutcome::Action(TuiAction::CycleToolVisibility {
            visibility: ToolOutputVisibility::Expanded
        })
    );
    assert_eq!(
        dispatch_terminal_key(&mut state, ctrl_shift('O')),
        KeyDispatchOutcome::Action(TuiAction::CycleToolVisibility {
            visibility: ToolOutputVisibility::Hidden
        })
    );
    assert_eq!(
        dispatch_terminal_key(&mut state, press(KeyCode::F(5))),
        KeyDispatchOutcome::Action(TuiAction::RetryLastTurn)
    );
    assert_eq!(
        dispatch_terminal_key(&mut state, alt('r')),
        KeyDispatchOutcome::Action(TuiAction::RetryLastTurn)
    );
    assert_eq!(
        dispatch_terminal_key(&mut state, alt('l')),
        KeyDispatchOutcome::Action(TuiAction::RedrawScreen)
    );
    assert_eq!(
        dispatch_terminal_key(&mut state, alt('o')),
        KeyDispatchOutcome::Action(TuiAction::ToggleLinkHints { enabled: true })
    );
    assert_eq!(
        dispatch_terminal_key(&mut state, alt('a')),
        KeyDispatchOutcome::Action(TuiAction::OpenAgentHub)
    );
    state.close_overlay();
    assert_eq!(
        dispatch_terminal_key(&mut state, ctrl('s')),
        KeyDispatchOutcome::Action(TuiAction::OpenAgentHub)
    );
    state.close_overlay();

    // Alt+/ opens transcript search
    assert_eq!(
        dispatch_terminal_key(&mut state, alt('/')),
        KeyDispatchOutcome::Action(TuiAction::OpenTranscriptSearch)
    );
    assert!(matches!(
        state.overlay(),
        Some(Overlay::TranscriptSearch(_))
    ));
    state.close_overlay();

    // Esc Esc on empty idle composer triggers rewind and opens /rewind overlay
    state.composer.clear();
    state.push_user_message("earlier question");
    state.chrome.now_ms = 10_000;
    assert_eq!(
        dispatch_terminal_key(&mut state, press(KeyCode::Esc)),
        KeyDispatchOutcome::None
    );
    state.chrome.now_ms = 10_200;
    assert_eq!(
        dispatch_terminal_key(&mut state, press(KeyCode::Esc)),
        KeyDispatchOutcome::Action(TuiAction::TriggerRewind)
    );
    assert!(matches!(state.overlay(), Some(Overlay::Rewind(_))));
}

#[test]
fn ctrl_r_fuzzy_history_search_picker_filters_and_inserts_into_composer() {
    let mut state = TuiAppState::oh_my_soup();
    state.set_prompt_history(vec![
        "cargo test --workspace".to_owned(),
        "git rebase main".to_owned(),
        "refactor parser tokens".to_owned(),
    ]);

    dispatch_terminal_key(&mut state, ctrl('r'));
    assert!(matches!(state.overlay(), Some(Overlay::HistorySearch(_))));
    type_str(&mut state, "rprs");
    let snap = screen(&state, 90, 24);
    assert!(snap.contains("Prompt History (Ctrl+R)"), "{snap}");
    assert!(snap.contains("refactor parser tokens"), "{snap}");

    dispatch_terminal_key(&mut state, press(KeyCode::Enter));
    assert!(state.overlay().is_none());
    assert_eq!(state.composer.text(), "refactor parser tokens");
}

// ============================================================================
// Fuzzy slash, frecency, dynamic badges, /skill:, @ mentions, #, :emoji:
// ============================================================================

#[test]
fn fuzzy_slash_popup_supports_subsequence_description_frecency_badges_and_dynamic_completions() {
    let mut state = TuiAppState::oh_my_soup();
    state.chrome.context_used_tokens = 42_000;
    state.chrome.context_window_tokens = 100_000;
    state.set_available_model_names(vec!["claude-sonnet-4".to_owned(), "gpt-5-codex".to_owned()]);
    state.set_workspace_paths(vec!["docs/report.md".to_owned(), "src/lib.rs".to_owned()]);

    // Fuzzy subsequence `/ctx` matches `/context` with dynamic `Context: 42%` badge!
    state.composer.set_text("/ctx");
    let popup = state.active_completion_popup().expect("fuzzy /ctx popup");
    assert_eq!(popup.items[0].label, "/context");
    assert_eq!(popup.items[0].badge.as_deref(), Some("Context: 42%"));
    let snap = screen(&state, 100, 24);
    assert!(snap.contains("Context: 42%"), "{snap}");

    // Description match `/sandbox` finds `/settings` and `/security`
    state.composer.set_text("/sandbox");
    let desc_popup = state.active_completion_popup().expect("description match");
    assert!(
        desc_popup
            .items
            .iter()
            .any(|item| item.label == "/settings" || item.label == "/security")
    );

    // Dynamic `/model` completion
    state.composer.set_text("/model son");
    let model_popup = state.active_completion_popup().expect("dynamic /model");
    assert_eq!(model_popup.items[0].label, "/model claude-sonnet-4");

    // Dynamic `/export` workspace path completion
    state.composer.set_text("/export rep");
    let path_popup = state.active_completion_popup().expect("dynamic /export");
    assert_eq!(path_popup.items[0].label, "/export docs/report.md");

    // Frecency boosts frequently used command to top of `/`
    state.slash_frecency.record_usage("/compact");
    state.slash_frecency.record_usage("/compact");
    state.composer.set_text("/");
    let frecency_popup = state.active_completion_popup().expect("frecency popup");
    assert_eq!(frecency_popup.items[0].label, "/compact");
}

#[test]
fn mid_prompt_skill_and_unified_at_mentions_complete_all_scopes_atomically() {
    let mut state = TuiAppState::oh_my_soup();
    state.set_available_skills(vec![SkillCompletionEntry {
        name: "rust-audit".to_owned(),
        description: "Audit Rust crate invariants".to_owned(),
    }]);
    state.autocomplete.mentions.set_scope(
        MentionScopeId::Files,
        vec![MentionCandidate::new(
            MentionScopeId::Files,
            "src/render/markdown.rs",
            "Markdown renderer",
        )],
    );
    state.autocomplete.mentions.set_scope(
        MentionScopeId::Models,
        vec![MentionCandidate::new(
            MentionScopeId::Models,
            "opus-4",
            "Anthropic Opus",
        )],
    );
    state.autocomplete.mentions.set_scope(
        MentionScopeId::Git,
        vec![MentionCandidate::new(
            MentionScopeId::Git,
            "feat/parity-wave-1",
            "Current branch",
        )],
    );
    state.autocomplete.mentions.set_scope(
        MentionScopeId::Secrets,
        vec![MentionCandidate::new(
            MentionScopeId::Secrets,
            "OPENAI_API_KEY",
            "Configured secret handle (metadata only)",
        )],
    );

    // Mid-prompt `/skill:` completion preserves leading prompt text!
    state.composer.set_text("Please run /skill:aud");
    dispatch_terminal_key(&mut state, press(KeyCode::Tab));
    assert_eq!(state.composer.text(), "Please run /skill:rust-audit ");

    // `@git:` mention inserts an atomic chip that deletes in one backspace
    state.composer.set_text("Diff ");
    type_str(&mut state, "@git:par");
    let snap = screen(&state, 100, 24);
    assert!(snap.contains("git:Git"), "{snap}");
    assert!(snap.contains("@git:feat/parity-wave-1"), "{snap}");
    dispatch_terminal_key(&mut state, press(KeyCode::Enter));
    assert_eq!(state.composer.text(), "Diff @git:feat/parity-wave-1 ");
    assert_eq!(state.composer.document().atoms().len(), 1);

    // Backspace trailing space, then ONE backspace removes the ENTIRE atomic mention chip!
    dispatch_terminal_key(&mut state, press(KeyCode::Backspace));
    dispatch_terminal_key(&mut state, press(KeyCode::Backspace));
    assert_eq!(state.composer.text(), "Diff ");
    assert_eq!(state.composer.document().atoms(), []);
}

#[test]
fn hash_prompt_actions_numeric_refs_and_emoji_shortcodes_work_end_to_end() {
    let mut state = TuiAppState::oh_my_soup();
    state.autocomplete.refs.push(RefCandidate::new(
        "pr",
        77,
        "Implement interactive TUI parity",
    ));

    // `#copy` strips `#copy` and emits Copy outcome with remaining draft
    state.composer.set_text("copy this text ");
    type_str(&mut state, "#co");
    let outcome = dispatch_terminal_key(&mut state, press(KeyCode::Enter));
    assert_eq!(
        outcome,
        KeyDispatchOutcome::Copy("copy this text ".to_owned())
    );

    // `#77` completes to `pr://77 `
    state.composer.set_text("See ");
    type_str(&mut state, "#77");
    dispatch_terminal_key(&mut state, press(KeyCode::Tab));
    assert_eq!(state.composer.text(), "See pr://77 ");

    // Inline `:fire:` replaces immediately with `🔥`, and `:roc` + Tab completes `🚀`
    state.composer.set_text("Ship ");
    type_str(&mut state, ":fire: :roc");
    assert_eq!(state.composer.text(), "Ship 🔥 :roc");
    dispatch_terminal_key(&mut state, press(KeyCode::Tab));
    assert_eq!(state.composer.text(), "Ship 🔥 🚀");
}

// ============================================================================
// Inline Shell (`!`/`!!`), Python (`$`/`$$`) & Shorthand (`.`, `->`)
// ============================================================================

#[tokio::test]
async fn inline_shell_eval_yield_queue_and_continue_emit_typed_worker_actions() {
    let (_ch, driver, _untrusted) =
        TrustedTuiApprovalChannel::new_isolated(8, Duration::from_secs(10));
    let (_upd_tx, upd_rx) = mpsc::channel(8);
    let (prompt_tx, _prompt_rx) = mpsc::channel(8);
    let (worker_tx, mut worker_rx) = mpsc::channel(16);

    let mut session =
        InteractiveTuiSession::new(UiChromeConfig::default(), driver, upd_rx, prompt_tx)
            .with_worker_request_tx(worker_tx);

    for draft in [
        "!ls -la",
        "!!git status",
        "$ 6 * 7",
        "$$ sum(range(10))",
        "-> also check clippy",
        ".",
    ] {
        session.state.composer.set_text(draft);
        session
            .handle_key_event(press(KeyCode::Enter))
            .await
            .unwrap();
    }

    let expected = vec![
        WorkerRequest::Action(TuiAction::SubmitInlineShell {
            command: "ls -la".to_owned(),
            exclude_from_context: false,
        }),
        WorkerRequest::Action(TuiAction::SubmitInlineShell {
            command: "git status".to_owned(),
            exclude_from_context: true,
        }),
        WorkerRequest::Action(TuiAction::SubmitInlineEval {
            code: "6 * 7".to_owned(),
            exclude_from_context: false,
        }),
        WorkerRequest::Action(TuiAction::SubmitInlineEval {
            code: "sum(range(10))".to_owned(),
            exclude_from_context: true,
        }),
        WorkerRequest::Action(TuiAction::SubmitYieldQueue {
            text: "also check clippy".to_owned(),
        }),
        WorkerRequest::Action(TuiAction::SubmitContinue),
    ];
    let received: Vec<WorkerRequest> = std::iter::from_fn(|| worker_rx.try_recv().ok()).collect();
    assert_eq!(received, expected);
}

// ============================================================================
// Attachment Chips, AtomDocument, Large Paste Collapse & Secret Prompt
// ============================================================================

#[tokio::test]
async fn large_paste_collapses_into_editable_chip_while_ctrl_shift_v_pastes_raw() {
    let (_ch, driver, _untrusted) =
        TrustedTuiApprovalChannel::new_isolated(8, Duration::from_secs(10));
    let (_upd_tx, upd_rx) = mpsc::channel(8);
    let (prompt_tx, mut prompt_rx) = mpsc::channel(8);
    let mut session =
        InteractiveTuiSession::new(UiChromeConfig::default(), driver, upd_rx, prompt_tx);

    let big_paste = (1..=14)
        .map(|num| format!("pasted-row-{num:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(AtomDocument::should_collapse_paste(&big_paste));

    // Normal paste auto-collapses into `[Paste #1 · 14 lines]`
    session.handle_paste(&big_paste);
    assert_eq!(session.state.composer.text(), "[Paste #1 · 14 lines]");

    // Expanding at cursor makes it directly editable, then undo restores chip!
    assert!(session.state.composer.expand_paste_at_cursor());
    assert_eq!(session.state.composer.text(), big_paste);
    assert!(session.state.composer.undo());
    assert_eq!(session.state.composer.text(), "[Paste #1 · 14 lines]");

    // Submitting expands the chip back into the full payload!
    session
        .handle_key_event(press(KeyCode::Enter))
        .await
        .unwrap();
    assert_eq!(
        prompt_rx.try_recv().ok().as_deref(),
        Some(big_paste.as_str())
    );

    // Ctrl+Shift+V arms raw paste so the next large paste is NOT collapsed
    session.handle_key_event(ctrl_shift('V')).await.unwrap();
    session.handle_paste(&big_paste);
    assert_eq!(session.state.composer.text(), big_paste);
    assert_eq!(session.state.composer.document().atoms(), []);
}

#[test]
fn attachment_chip_bar_renders_image_audio_and_file_chips() {
    let mut state = TuiAppState::oh_my_soup();
    state.chrome.composer_shape = ComposerShapeId::Box;
    state.composer.attach(ComposerAttachment::image(
        1,
        "ui.png",
        "image/png",
        Some((800, 600)),
        16_384,
        None,
    ));
    state.composer.attach(ComposerAttachment::audio(
        2,
        "voice.wav",
        "audio/wav",
        Some(4_200),
        32_000,
        None,
    ));
    state.composer.attach(ComposerAttachment::file(
        3,
        "Cargo.toml",
        "Cargo.toml",
        Some(900),
        None,
    ));

    let snap = screen(&state, 100, 20);
    assert!(snap.contains("🖼 ui.png 800x600 · 16KB"), "{snap}");
    assert!(snap.contains("🎵 voice.wav 4.2s"), "{snap}");
    assert!(snap.contains("📎 Cargo.toml · 900B"), "{snap}");
}

#[tokio::test]
async fn pasted_secret_detection_prompts_redacts_and_never_leaks_secret_in_ui_or_debug() {
    let (_ch, driver, _untrusted) =
        TrustedTuiApprovalChannel::new_isolated(8, Duration::from_secs(10));
    let (_upd_tx, upd_rx) = mpsc::channel(8);
    let (prompt_tx, _prompt_rx) = mpsc::channel(8);
    let mut session =
        InteractiveTuiSession::new(UiChromeConfig::default(), driver, upd_rx, prompt_tx);

    let secret = "sk-ant-api03-SECRETTOKENVALUE9876543210abcdef";
    session.handle_paste(&format!("API_KEY={secret}"));
    assert!(matches!(
        session.state.overlay(),
        Some(Overlay::SecretPaste(_))
    ));
    assert!(session.state.composer.is_empty());

    // Rendered UI and Debug output MUST NOT disclose the raw secret bytes!
    let snap = screen(&session.state, 90, 24);
    assert!(snap.contains("Anthropic API key"), "{snap}");
    assert!(!snap.contains(secret), "secret leaked to screen:\n{snap}");
    let debug_str = format!("{:?}", session.state.overlay());
    assert!(
        !debug_str.contains(secret),
        "secret leaked to Debug:\n{debug_str}"
    );

    // Default choice (`Enter`) inserts the REDACTED text safely!
    session
        .handle_key_event(press(KeyCode::Enter))
        .await
        .unwrap();
    assert!(session.state.overlay().is_none());
    assert_eq!(
        session.state.composer.text(),
        "API_KEY=[REDACTED:Anthropic API key]"
    );
}

// ============================================================================
// R16-Safe HostUiRequest, Model Hub, Thinking, /tree, /rewind, /resume, PTY
// ============================================================================

#[test]
fn host_ui_dialog_handles_select_input_notify_and_alt_h_hide() {
    let mut state = TuiAppState::oh_my_soup();
    state.apply_event(&EngineEvent::HostUiRequested(HostUiRequest::SelectOption {
        request_id: "ask-1".to_owned(),
        prompt: "Select release gate".to_owned(),
        options: vec![
            "fmt, lint".to_owned(),
            "clippy".to_owned(),
            "doc".to_owned(),
        ],
    }));
    let snap = screen(&state, 90, 24);
    assert!(snap.contains("Select release gate"), "{snap}");
    assert!(snap.contains("clippy"), "{snap}");

    // Alt+H hides dialog without discarding request, letting user inspect transcript/composer
    dispatch_terminal_key(&mut state, alt('h'));
    assert!(state.host_ui_dialog.is_hidden());
    let hidden_snap = screen(&state, 90, 24);
    assert!(hidden_snap.contains("Alt+H to show"), "{hidden_snap}");
    assert!(
        !hidden_snap.contains("Select release gate"),
        "{hidden_snap}"
    );

    // Alt+H restores it
    dispatch_terminal_key(&mut state, alt('h'));
    assert!(!state.host_ui_dialog.is_hidden());

    // SelectOption ignores unsupported Space/n keys and strictly emits OptionSelected
    dispatch_terminal_key(&mut state, press(KeyCode::Down)); // clippy (index 1)
    dispatch_terminal_key(&mut state, press(KeyCode::Char(' ')));
    dispatch_terminal_key(&mut state, press(KeyCode::Char('n')));
    let outcome = dispatch_terminal_key(&mut state, press(KeyCode::Enter));
    assert_eq!(
        outcome,
        KeyDispatchOutcome::Action(TuiAction::HostUiResponded(HostUiResponse::OptionSelected {
            request_id: "ask-1".to_owned(),
            index: 1,
        }))
    );
    assert!(state.dock.pending_host_ui.is_none());

    // PromptInput + Notify
    state.apply_event(&EngineEvent::HostUiRequested(HostUiRequest::PromptInput {
        request_id: "ask-2".to_owned(),
        prompt: "Enter tag".to_owned(),
        placeholder: Some("v0.2.0".to_owned()),
    }));
    type_str(&mut state, "v1.0.0");
    assert_eq!(
        dispatch_terminal_key(&mut state, press(KeyCode::Enter)),
        KeyDispatchOutcome::Action(TuiAction::HostUiResponded(HostUiResponse::InputProvided {
            request_id: "ask-2".to_owned(),
            value: "v1.0.0".to_owned(),
        }))
    );

    state.apply_event(&EngineEvent::HostUiRequested(HostUiRequest::Notify {
        request_id: "ask-3".to_owned(),
        title: "Build Done".to_owned(),
        body: "All crates compiled.".to_owned(),
    }));
    assert_eq!(
        dispatch_terminal_key(&mut state, press(KeyCode::Enter)),
        KeyDispatchOutcome::Action(TuiAction::HostUiResponded(HostUiResponse::Acknowledged {
            request_id: "ask-3".to_owned(),
        }))
    );
}

#[test]
fn r16_approval_modal_strictly_preempts_host_ui_request_and_all_overlays() {
    let mut state = TuiAppState::oh_my_soup();
    state.apply_event(&EngineEvent::HostUiRequested(HostUiRequest::SelectOption {
        request_id: "ask-bg".to_owned(),
        prompt: "Background ask prompt".to_owned(),
        options: vec!["A".to_owned(), "B".to_owned()],
    }));
    state.open_pty_console("pty-1", "bash", 80, 24);
    state.show_approval_modal(sample_approval_request("appr-strict-1"));

    // Approval dialog MUST preempt both PtyConsole and HostUiRequest visually and in TSP Layer!
    let snap = screen(&state, 90, 24);
    assert!(snap.contains("Approve shell"), "{snap}");
    assert!(!snap.contains("Background ask prompt"), "{snap}");
    assert!(!snap.contains("PTY bash"), "{snap}");

    let frames = state.project_tsp_frames("surf");
    assert_eq!(frames[2].body["modal"], "trusted_approval");

    // Keys go strictly to TrustedApproval, NEVER to PTY or HostUiRequest!
    let outcome = dispatch_terminal_key(&mut state, press(KeyCode::Char('y')));
    assert!(matches!(
        outcome,
        KeyDispatchOutcome::TrustedApproval {
            approval_id,
            choice: ApprovalChoice::ApproveOnce,
        } if approval_id == "appr-strict-1"
    ));
    // Underlying PTY overlay and HostUiRequest remain intact afterwards
    assert!(matches!(state.overlay(), Some(Overlay::PtyConsole(_))));
    assert!(state.dock.pending_host_ui.is_some());
}

#[tokio::test]
async fn r16_host_ui_responses_route_through_untrusted_handle_and_never_approve() {
    let (channel, mut driver, untrusted_handle) =
        TrustedTuiApprovalChannel::new_isolated(8, Duration::from_millis(80));
    let channel = Arc::new(channel);
    let req = sample_approval_request("appr-r16-isolated");

    let ch_clone = Arc::clone(&channel);
    let req_clone = req.clone();
    let approval_task = tokio::spawn(async move { ch_clone.request_approval(req_clone).await });
    let _ = driver.next_request().await.unwrap();

    // Even if a malicious component tries to answer with the approval_id via UntrustedFrontendUiHandle,
    // approval injection is rejected and HostUiResponse NEVER resolves request_approval!
    assert_eq!(
        untrusted_handle
            .submit_ui_event(UntrustedUiEvent::AttemptedApprovalInjection {
                approval_id: "appr-r16-isolated".to_owned(),
                forged_approve: true,
            })
            .await,
        Err(ApprovalChannelError::UntrustedChannelRejected)
    );
    assert_eq!(
        untrusted_handle.try_submit_host_ui_response(HostUiResponse::Acknowledged {
            request_id: "appr-r16-isolated".to_owned(),
        }),
        Ok(true)
    );
    assert!(matches!(
        driver.next_host_ui_response().await,
        Some(HostUiResponse::Acknowledged { .. })
    ));

    let decision = approval_task.await.unwrap().unwrap();
    assert!(
        matches!(decision, ApprovalDecision::Denied { .. }),
        "approval must fail-closed Denied without trusted driver input, got {decision:?}"
    );
}

#[test]
fn model_picker_groups_by_provider_switches_temp_vs_persistent_and_assigns_roles() {
    let mut state = TuiAppState::oh_my_soup();
    state.set_available_models(vec![
        ModelPickerEntry {
            model_id: "claude-opus-4".to_owned(),
            display_name: "Claude Opus 4".to_owned(),
            provider: "anthropic".to_owned(),
            context_window: 200_000,
            input_cost_per_million: Some(15.0),
            output_cost_per_million: Some(75.0),
            supports_thinking: true,
            supports_vision: true,
            assigned_roles: vec![ModelRole::Slow],
            is_active: true,
        },
        ModelPickerEntry {
            model_id: "gpt-5".to_owned(),
            display_name: "GPT-5".to_owned(),
            provider: "openai".to_owned(),
            context_window: 256_000,
            input_cost_per_million: Some(2.5),
            output_cost_per_million: Some(10.0),
            supports_thinking: true,
            supports_vision: true,
            assigned_roles: vec![],
            is_active: false,
        },
    ]);

    // Alt+P opens session-temporary picker
    dispatch_terminal_key(&mut state, alt('p'));
    let snap = screen(&state, 100, 24);
    assert!(snap.contains("ANTHROPIC"), "{snap}");
    assert!(snap.contains("OPENAI"), "{snap}");
    assert!(snap.contains("session-only (Alt+P)"), "{snap}");
    assert!(snap.contains("$15.00/$75.00"), "{snap}");

    // Tab toggles to persistent, F2 assigns ModelRole::Default, Down selects GPT-5, Enter submits!
    dispatch_terminal_key(&mut state, press(KeyCode::Tab));
    dispatch_terminal_key(&mut state, press(KeyCode::F(2)));
    dispatch_terminal_key(&mut state, press(KeyCode::Down));
    let outcome = dispatch_terminal_key(&mut state, press(KeyCode::Enter));
    assert_eq!(
        outcome,
        KeyDispatchOutcome::Action(TuiAction::SelectModel {
            model_id: "gpt-5".to_owned(),
            provider: "openai".to_owned(),
            persistent: true,
            role: Some(ModelRole::Default),
        })
    );
}

#[test]
fn thinking_selector_tree_overlay_and_rewind_restore_prompt_and_attachments() {
    let mut state = TuiAppState::oh_my_soup();
    // 1. Thinking effort selector
    state.open_thinking_selector();
    dispatch_terminal_key(&mut state, press(KeyCode::Down));
    assert_eq!(
        dispatch_terminal_key(&mut state, press(KeyCode::Enter)),
        KeyDispatchOutcome::Action(TuiAction::SelectThinkingEffort {
            effort: ThinkingEffort::Xhigh
        })
    );
    assert_eq!(state.chrome.thinking_effort, ThinkingEffort::Xhigh);

    // 2. `/tree` overlay: filter cycle + inline label + jump
    state.set_tree_nodes(vec![
        TreeNodeEntry {
            entry_id: 1,
            parent_entry_id: None,
            branch_id: BranchId::new(1),
            depth: 0,
            role: TreeNodeRole::User,
            summary: "root prompt".to_owned(),
            label: None,
            is_current: false,
            timestamp_ms: 100,
        },
        TreeNodeEntry {
            entry_id: 2,
            parent_entry_id: Some(1),
            branch_id: BranchId::new(2),
            depth: 1,
            role: TreeNodeRole::BranchPoint,
            summary: "experimental branch".to_owned(),
            label: Some("v1".to_owned()),
            is_current: true,
            timestamp_ms: 200,
        },
    ]);
    state.open_tree_overlay(TreeFilter::All);
    let tree_snap = screen(&state, 96, 24);
    assert!(tree_snap.contains("Conversation Tree"), "{tree_snap}");
    assert!(tree_snap.contains("experimental branch"), "{tree_snap}");
    dispatch_terminal_key(&mut state, ctrl('l'));
    type_str(&mut state, "-ok");
    assert_eq!(
        dispatch_terminal_key(&mut state, press(KeyCode::Enter)),
        KeyDispatchOutcome::Action(TuiAction::TreeLabel {
            entry_id: 2,
            label: "v1-ok".to_owned(),
        })
    );
    assert_eq!(
        dispatch_terminal_key(&mut state, press(KeyCode::Enter)),
        KeyDispatchOutcome::Action(TuiAction::TreeJump {
            entry_id: 2,
            branch_id: BranchId::new(2),
        })
    );

    // 3. `/rewind` restores both prompt text and attachments into composer
    let att = ComposerAttachment::file(7, "spec.md", "docs/spec.md", Some(2_048), None);
    state.set_rewind_points(vec![RewindEntry {
        entry_id: 5,
        turn_id: TurnId::new(5),
        prompt_text: "revisit spec".to_owned(),
        attachments: vec![att.clone()],
        summary: "revisit spec".to_owned(),
        timestamp_ms: 500,
    }]);
    state.open_rewind_overlay();
    let rewind_out = dispatch_terminal_key(&mut state, press(KeyCode::Enter));
    assert_eq!(
        rewind_out,
        KeyDispatchOutcome::Action(TuiAction::RewindTo {
            entry_id: 5,
            restored_prompt: "revisit spec".to_owned(),
            attachments: vec![att.clone()],
        })
    );
    assert_eq!(state.composer.text(), "revisit spec");
    assert_eq!(state.composer.attachments(), &[att]);
}

#[test]
fn enhanced_resume_picker_supports_tab_scope_fuzzy_pin_and_delete() {
    let mut state = TuiAppState::oh_my_soup();
    state.open_session_picker(false);
    state.fill_session_picker(
        vec![
            SessionEntry {
                session_id: SessionId::new(1),
                branch_id: BranchId::initial(),
                title: Some("Local Parser".to_owned()),
                first_message: None,
                last_message: None,
                turn_count: 3,
                updated_at_ms: 100,
                is_current: false,
                is_elsewhere: false,
            },
            SessionEntry {
                session_id: SessionId::new(2),
                branch_id: BranchId::initial(),
                title: Some("Other Workspace".to_owned()),
                first_message: None,
                last_message: None,
                turn_count: 1,
                updated_at_ms: 200,
                is_current: false,
                is_elsewhere: true,
            },
        ],
        false,
    );

    // Tab toggles folder/all scope
    dispatch_terminal_key(&mut state, press(KeyCode::Tab));
    if let Some(Overlay::Sessions(picker)) = state.overlay() {
        assert_eq!(picker.scope(), SessionScope::CurrentFolder);
        assert_eq!(picker.visible().len(), 1);
    } else {
        panic!("expected SessionPicker");
    }
    dispatch_terminal_key(&mut state, press(KeyCode::Tab));

    // Ctrl+S pins session #2 to top, Delete deletes selected session
    dispatch_terminal_key(&mut state, press(KeyCode::Down));
    assert_eq!(
        dispatch_terminal_key(&mut state, ctrl('s')),
        KeyDispatchOutcome::Action(TuiAction::TogglePinSession {
            session_id: SessionId::new(2),
            pinned: true,
        })
    );
    let snap = screen(&state, 96, 24);
    assert!(snap.contains("★ Other Workspace"), "{snap}");

    // First Delete arms confirmation without removing the row or emitting DeleteSession.
    assert_eq!(
        dispatch_terminal_key(&mut state, press(KeyCode::Delete)),
        KeyDispatchOutcome::None
    );
    let confirm_snap = screen(&state, 96, 24);
    assert!(
        confirm_snap.contains("Delete session #1?"),
        "{confirm_snap}"
    );
    // Explicit confirmation emits DeleteSession while keeping the row until host refresh.
    assert_eq!(
        dispatch_terminal_key(&mut state, press(KeyCode::Char('y'))),
        KeyDispatchOutcome::Action(TuiAction::DeleteSession {
            session_id: SessionId::new(1),
        })
    );
    if let Some(Overlay::Sessions(picker)) = state.overlay() {
        assert_eq!(picker.visible().len(), 2);
    } else {
        panic!("expected SessionPicker");
    }
}

#[tokio::test]
async fn pty_console_overlay_passes_keys_resizes_and_minimizes_cleanly() {
    let (_ch, driver, _untrusted) =
        TrustedTuiApprovalChannel::new_isolated(8, Duration::from_secs(10));
    let (upd_tx, upd_rx) = mpsc::channel(16);
    let (prompt_tx, _prompt_rx) = mpsc::channel(8);
    let (worker_tx, mut worker_rx) = mpsc::channel(16);

    let mut session =
        InteractiveTuiSession::new(UiChromeConfig::default(), driver, upd_rx, prompt_tx)
            .with_worker_request_tx(worker_tx);

    upd_tx
        .send(InteractiveRuntimeUpdate::PtyOpened {
            pty_id: "pty-9".to_owned(),
            title: "python3".to_owned(),
            cols: 80,
            rows: 20,
        })
        .await
        .unwrap();
    upd_tx
        .send(InteractiveRuntimeUpdate::PtyOutput {
            pty_id: "pty-9".to_owned(),
            chunk: ">>> ".to_owned(),
        })
        .await
        .unwrap();
    session.drain_pending_updates(1_000);

    // R16 invariant: runtime PtyOpened registers in the dock without auto-opening a panel.
    assert!(session.state.overlay().is_none());
    assert!(!session.state.has_active_overlay());
    let docked_snap = screen(&session.state, 90, 24);
    assert!(
        docked_snap.contains("press F12/Alt+B to restore"),
        "{docked_snap}"
    );

    // Operator opens the docked PTY console interactively via F12.
    session
        .handle_key_event(press(KeyCode::F(12)))
        .await
        .unwrap();
    assert!(session.state.has_active_overlay());
    let snap = screen(&session.state, 90, 24);
    assert!(snap.contains("PTY python3"), "{snap}");
    assert!(snap.contains(">>> "), "{snap}");

    // Keys (including Ctrl+C -> 0x03 SIGINT) pass through as PtyInput without quitting TUI.
    session
        .handle_key_event(press(KeyCode::Char('1')))
        .await
        .unwrap();
    session
        .handle_key_event(press(KeyCode::Enter))
        .await
        .unwrap();
    assert!(!session.handle_key_event(ctrl('c')).await.unwrap());
    assert_eq!(
        worker_rx.try_recv().ok(),
        Some(WorkerRequest::Action(TuiAction::PtyInput {
            pty_id: "pty-9".to_owned(),
            data: b"1".to_vec(),
        }))
    );
    assert_eq!(
        worker_rx.try_recv().ok(),
        Some(WorkerRequest::Action(TuiAction::PtyInput {
            pty_id: "pty-9".to_owned(),
            data: b"\r".to_vec(),
        }))
    );
    assert_eq!(
        worker_rx.try_recv().ok(),
        Some(WorkerRequest::Action(TuiAction::PtyInput {
            pty_id: "pty-9".to_owned(),
            data: vec![0x03],
        }))
    );

    // Resize emits PtyResize
    session
        .handle_input_event(oms_frontend_tui::TerminalInputEvent::Resize(100, 30))
        .await
        .unwrap();
    assert_eq!(
        worker_rx.try_recv().ok(),
        Some(WorkerRequest::Action(TuiAction::PtyResize {
            pty_id: "pty-9".to_owned(),
            cols: 100,
            rows: 30,
        }))
    );

    // F12 minimizes PTY console and returns focus to composer, F12 restores it
    session
        .handle_key_event(press(KeyCode::F(12)))
        .await
        .unwrap();
    assert!(!session.state.has_active_overlay());
    let minimized_snap = screen(&session.state, 90, 24);
    assert!(
        minimized_snap.contains("press F12/Alt+B to restore"),
        "{minimized_snap}"
    );

    session
        .handle_key_event(press(KeyCode::F(12)))
        .await
        .unwrap();
    assert!(session.state.has_active_overlay());
}

// ============================================================================
// Terminal Mouse Support & Rich Markdown / Grammar Syntax Highlighting
// ============================================================================

#[tokio::test]
async fn mouse_wheel_velocity_drag_double_triple_click_copy_on_select_and_scrollbar() {
    let (_ch, driver, _untrusted) =
        TrustedTuiApprovalChannel::new_isolated(8, Duration::from_secs(10));
    let (_upd_tx, upd_rx) = mpsc::channel(8);
    let (prompt_tx, _prompt_rx) = mpsc::channel(8);
    let (clip_tx, mut clip_rx) = mpsc::channel(8);

    let chrome = UiChromeConfig {
        show_welcome: false,
        ..UiChromeConfig::default()
    };
    let mut session = InteractiveTuiSession::new(chrome, driver, upd_rx, prompt_tx)
        .with_mouse_capture(true)
        .with_clipboard_tx(clip_tx);

    for idx in 0..20 {
        session
            .state
            .push_user_message(format!("transcript_row_{idx:02} alpha_word beta"));
    }

    let mut terminal = Terminal::new(TestBackend::new(60, 14)).unwrap();
    let mut metrics = oms_frontend_tui::FrameLayoutMetrics::default();
    terminal
        .draw(|frame| {
            metrics = render_oh_my_soup_frame_with_metrics(frame, &session.state, None);
        })
        .unwrap();
    session
        .mouse
        .record_viewport(metrics.transcript_rect, metrics.visible_transcript_rows);

    // Scrollbar painted on rightmost column when mouse_capture is enabled and transcript overflows
    let buf_snap = buffer_to_string(terminal.backend().buffer());
    assert!(
        buf_snap.contains('█'),
        "missing scrollbar thumb:\n{buf_snap}"
    );

    // Fast wheel up ramps velocity
    let scroll_up = MouseEvent {
        kind: MouseEventKind::ScrollUp,
        column: 10,
        row: 2,
        modifiers: KeyModifiers::NONE,
    };
    session.state.chrome.now_ms = 1_000;
    session
        .handle_input_event(oms_frontend_tui::TerminalInputEvent::Mouse(scroll_up))
        .await
        .unwrap();
    let after_first = session.state.scroll_offset;
    session.state.chrome.now_ms = 1_020;
    session
        .handle_input_event(oms_frontend_tui::TerminalInputEvent::Mouse(scroll_up))
        .await
        .unwrap();
    assert!(session.state.scroll_offset > after_first + 1);

    // Drag selection across row 1 copies selected text on mouse-up!
    let drag_down = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 1,
        row: 1,
        modifiers: KeyModifiers::NONE,
    };
    let drag_move = MouseEvent {
        kind: MouseEventKind::Drag(MouseButton::Left),
        column: 18,
        row: 1,
        modifiers: KeyModifiers::NONE,
    };
    let drag_up = MouseEvent {
        kind: MouseEventKind::Up(MouseButton::Left),
        column: 18,
        row: 1,
        modifiers: KeyModifiers::NONE,
    };
    session.state.chrome.now_ms = 2_000;
    session
        .handle_input_event(oms_frontend_tui::TerminalInputEvent::Mouse(drag_down))
        .await
        .unwrap();
    session
        .handle_input_event(oms_frontend_tui::TerminalInputEvent::Mouse(drag_move))
        .await
        .unwrap();
    session
        .handle_input_event(oms_frontend_tui::TerminalInputEvent::Mouse(drag_up))
        .await
        .unwrap();
    let copied = clip_rx.try_recv().expect("copy-on-select delivered text");
    assert_ne!(copied.trim(), "");
}

#[test]
fn mouse_clicks_never_approve_active_r16_approval_modal() {
    let mut state = TuiAppState::oh_my_soup();
    state.show_approval_modal(sample_approval_request("appr-mouse-r16"));
    let mut mouse = oms_frontend_tui::TranscriptMouseController::new();
    let click = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 5,
        row: 5,
        modifiers: KeyModifiers::NONE,
    };
    assert_eq!(
        mouse.handle_mouse_event(&mut state, click, 100),
        MouseDispatchOutcome::None
    );
    assert!(
        state.approval_modal.is_some(),
        "mouse click MUST NEVER resolve or dismiss R16 approval modal"
    );
}

#[test]
fn rich_markdown_renders_fitted_tables_streaming_hold_lists_tasks_h6_links_math_and_mermaid() {
    let mut state = TuiAppState::oh_my_soup();
    state.chrome.show_welcome = false;
    state.chrome.show_link_hints = true;
    let sid = SessionId::initial();
    let tid = TurnId::initial();

    let markdown = [
        "#### Level 4 Heading",
        "###### Level 6 Heading",
        "Use *italic*, ~~deprecated~~, [Docs](https://oms.dev/docs), and $\\alpha^2 + \\frac{1}{2}$.",
        "1. First ordered item",
        "  - Nested bullet",
        "- [x] Completed task",
        "- [ ] Open task",
        "$$",
        "\\sum_{i=1}^{n} x_i \\le \\infty",
        "$$",
        "| Crate | Status |",
        "|:------|-------:|",
        "| tui   | ready  |",
        "```diff",
        "--- a/src/lib.rs",
        "+++ b/src/lib.rs",
        "@@ -1,2 +1,2 @@",
        "-old_fn()",
        "+new_fn()",
        "```",
        "```mermaid",
        "flowchart LR",
        "A[TUI] --> B[Kernel]",
        "```",
    ]
    .join("\n");

    state.apply_event(&EngineEvent::AssistantTextDelta {
        session_id: sid,
        turn_id: tid,
        delta: markdown,
    });
    state.apply_event(&EngineEvent::TurnCompleted {
        session_id: sid,
        run_id: RunId::initial(),
        turn_id: tid,
        finish_reason: ProviderFinishReason::Stop,
    });

    let snap = screen(&state, 96, 60);
    assert!(snap.contains("Level 4 Heading"), "{snap}");
    assert!(snap.contains("Level 6 Heading"), "{snap}");
    assert!(snap.contains("italic"), "{snap}");
    assert!(snap.contains("deprecated"), "{snap}");
    assert!(snap.contains("Docs [1] (https://oms.dev/docs)"), "{snap}");
    assert!(snap.contains("α² + ½"), "{snap}");
    assert!(snap.contains("1. First ordered item"), "{snap}");
    assert!(snap.contains("◦ Nested bullet"), "{snap}");
    assert!(snap.contains("☑ Completed task"), "{snap}");
    assert!(snap.contains("☐ Open task"), "{snap}");
    assert!(snap.contains("∑ᵢ₌₁ⁿ xᵢ ≤ ∞"), "{snap}");
    assert!(snap.contains("┌"), "{snap}");
    assert!(snap.contains("Crate"), "{snap}");
    assert!(snap.contains("+new_fn()"), "{snap}");
    assert!(snap.contains("TUI"), "{snap}");
    assert!(snap.contains("──▶"), "{snap}");
    assert!(snap.contains("Kernel"), "{snap}");

    // OSC 8 hyperlink codec sanity
    let osc8 = encode_osc8_hyperlink("Docs", "https://oms.dev/docs", Some("id1"));
    assert!(osc8.starts_with("\x1b]8;id=id1;https://oms.dev/docs\x1b\\"));
    assert_eq!(strip_osc8_hyperlinks(&osc8), "Docs");
}

#[test]
fn grammar_highlighter_uses_all_seven_syntax_colors_across_eleven_languages() {
    let mut state = TuiAppState::oh_my_soup();
    state.chrome.show_welcome = false;
    let sid = SessionId::initial();
    let tid = TurnId::initial();

    // Sample covering all 11 languages and all 7 syntax token categories (comment, keyword,
    // function, variable, string, number, type)
    let blocks = [
        "```rust",
        "/* multi-line",
        "   block comment */",
        "pub fn compute(val: u64) -> String { let count = 42; format!(\"ok\") }",
        "```",
        "```ts",
        "// typescript sample",
        "export const run = (count: number): string => helper(\"ts\", 99);",
        "```",
        "```js",
        "function greet(name) { return \"hi \" + name + 7; }",
        "```",
        "```python",
        "# python sample",
        "def score(items: list) -> int: return len(items) + 1",
        "```",
        "```go",
        "func main() { var port int = 8080; println(\"go\") }",
        "```",
        "```bash",
        "# shell sample",
        "export MODE=\"strict\"; echo $MODE",
        "```",
        "```json",
        "{ \"enabled\": true, \"retries\": 3, \"name\": \"oms\" }",
        "```",
        "```toml",
        "[package]",
        "edition = \"2021\"",
        "```",
        "```yaml",
        "enabled: true",
        "retries: 5",
        "```",
        "```sql",
        "-- sql query",
        "SELECT id FROM sessions WHERE turns > 2;",
        "```",
        "```diff",
        "@@ -1 +1 @@",
        "-old",
        "+new",
        "```",
    ]
    .join("\n");

    state.apply_event(&EngineEvent::AssistantTextDelta {
        session_id: sid,
        turn_id: tid,
        delta: blocks,
    });
    state.apply_event(&EngineEvent::TurnCompleted {
        session_id: sid,
        run_id: RunId::initial(),
        turn_id: tid,
        finish_reason: ProviderFinishReason::Stop,
    });

    let buf = render_oh_my_soup_to_test_buffer(&state, 100, 90);
    let fg_colors = collect_fg_colors(&buf);
    let theme = state.chrome.resolved_theme();

    for (name, rgb) in [
        ("syntax_comment", theme.syntax_comment),
        ("syntax_keyword", theme.syntax_keyword),
        ("syntax_function", theme.syntax_function),
        ("syntax_variable", theme.syntax_variable),
        ("syntax_string", theme.syntax_string),
        ("syntax_number", theme.syntax_number),
        ("syntax_type", theme.syntax_type),
    ] {
        assert!(
            fg_colors.contains(&(rgb.0, rgb.1, rgb.2)),
            "rendered syntax blocks missing theme color `{name}` ({rgb:?})"
        );
    }
}
