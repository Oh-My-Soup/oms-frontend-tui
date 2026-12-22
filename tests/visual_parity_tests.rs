use std::{sync::Arc, time::Duration};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use oms_contracts::{
    ApprovalDecision, ApprovalRequest, ApprovalSeverity, ArtifactDigest, AuthorizationBinding,
    BranchId, CapabilityEpoch, CapabilitySpec, ContentBlock, ContentDigest, EffectLifecycleState,
    EngineEvent, FsConstraints, LeaseEpoch, LogicalCallId, PolicyEpoch, ProviderFinishReason,
    ResourceHandleId, RunId, SessionId, SpeculationClass, ToolOutcome, ToolOutput, ToolResultBlock,
    TurnId,
};
use oms_frontend_tui::{
    ApprovalChannelError, ComposerShapeId, InteractiveRuntimeUpdate, InteractiveTuiSession,
    KeyDispatchOutcome, OmsTheme, RgbColor, SymbolPreset, ThinkingEffort,
    TrustedTuiApprovalChannel, TuiAppState, UiChromeConfig, UntrustedUiEvent, buffer_to_string,
    dispatch_terminal_key, render_to_test_buffer,
};
use oms_sdk::TrustedApprovalChannel;
use ratatui::{
    buffer::Buffer,
    style::{Color, Modifier},
};
use serde_json::json;
use tokio::sync::mpsc;

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ctrl_key(ch: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL)
}

fn buffer_has_fg(buf: &Buffer, expected: Color) -> bool {
    let area = buf.area;
    for y in 0..area.height {
        for x in 0..area.width {
            if let Some(cell) = buf.cell((x, y)) {
                if cell.fg == expected {
                    return true;
                }
            }
        }
    }
    false
}

fn buffer_has_bg(buf: &Buffer, expected: Color) -> bool {
    let area = buf.area;
    for y in 0..area.height {
        for x in 0..area.width {
            if let Some(cell) = buf.cell((x, y)) {
                if cell.bg == expected {
                    return true;
                }
            }
        }
    }
    false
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
            logical_call_id: LogicalCallId::new(11),
            session_id: SessionId::new(1),
            branch_id: BranchId::new(1),
            lease_epoch: LeaseEpoch::new(3),
            policy_epoch: PolicyEpoch::new(2),
            capability_epoch: CapabilityEpoch::new(4),
        },
        speculation_class: SpeculationClass::None,
    }
}

#[test]
fn visual_1_welcome_soup_bowl_wordmark_palette_and_intro_sweep() {
    let mut state = TuiAppState::oh_my_soup();
    state.chrome.version = "0.2.0".to_owned();
    state.chrome.tip_index = 5; // "You can /btw to ask a side question"

    let buf = render_to_test_buffer(&state, 120, 36);
    let snap = buffer_to_string(&buf);

    // Must NOT contain legacy Phase 2 outer ASCII boxes
    assert!(!snap.contains("OMS Transcript [Main]"), "{snap}");
    assert!(!snap.contains(" Dock "), "{snap}");

    // Exact 10-row half-block soup bowl + 4-space lockup beside `oms` wordmark & version
    assert!(snap.contains("▄▄▄▀▀▀▀▄▄▄"), "{snap}");
    assert!(snap.contains("▄▀▀▀▀▀▀▀▀▀▀▀▀▄"), "{snap}");
    assert!(snap.contains("▄▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▄"), "{snap}");
    assert!(
        snap.contains("▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀       ▄▀▀▄ █▀▄▀▄ ▄▀▀"),
        "expected exact 4-col lockup gap beside wordmark row 1:\n{snap}"
    );
    assert!(
        snap.contains("▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀      ▀▄▄▀ █ █ █ ▄▄▀"),
        "expected exact 4-col lockup gap beside wordmark row 2:\n{snap}"
    );
    assert!(
        snap.contains("▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀       v0.2.0"),
        "expected version aligned below wordmark:\n{snap}"
    );
    assert!(snap.contains("▀▀▀▀▀▀▀▀▀▀▀▀▀▀"), "{snap}");
    assert!(snap.contains("▀▀▀▀▀▀▀▀▀▀"), "{snap}");
    assert!(
        snap.contains("Tip: You can /btw to ask a side question"),
        "{snap}"
    );

    // Exact SOUP_LOGO_DEFAULTS RGB cells in rendered buffer:
    // B = #e9a83b (bowl), O = #23407c ("oh"), M = #c43a2c ("my"), Y = #f2adb0 ("myAlt"), R = #8c6a1f (rim)
    let bowl_rgb = Color::Rgb(0xe9, 0xa8, 0x3b);
    let oh_rgb = Color::Rgb(0x23, 0x40, 0x7c);
    let my_rgb = Color::Rgb(0xc4, 0x3a, 0x2c);
    let my_alt_rgb = Color::Rgb(0xf2, 0xad, 0xb0);
    let rim_rgb = Color::Rgb(0x8c, 0x6a, 0x1f);
    let tip_label_rgb = Color::Rgb(0xb2, 0x81, 0xd6);
    let term_bg_rgb = Color::Rgb(0x18, 0x18, 0x1e);

    assert!(buffer_has_fg(&buf, bowl_rgb), "missing #e9a83b bowl fg");
    assert!(
        buffer_has_fg(&buf, oh_rgb) || buffer_has_bg(&buf, oh_rgb),
        "missing #23407c 'oh' pixel color"
    );
    assert!(
        buffer_has_fg(&buf, my_rgb) || buffer_has_bg(&buf, my_rgb),
        "missing #c43a2c 'my' pixel color"
    );
    assert!(
        buffer_has_fg(&buf, my_alt_rgb) || buffer_has_bg(&buf, my_alt_rgb),
        "missing #f2adb0 'myAlt' pixel color"
    );
    assert!(buffer_has_fg(&buf, rim_rgb), "missing #8c6a1f rim fg");
    assert!(
        buffer_has_fg(&buf, tip_label_rgb),
        "missing #b281d6 Tip: label fg"
    );
    assert!(
        buffer_has_bg(&buf, term_bg_rgb),
        "missing #18181e terminal background"
    );

    // Diagonal shine sweep (`intro_started_at_ms = Some(0)`, `now_ms = 450`) brightens pixels toward white
    // and `[NEW]` prefix renders bold rainbow `NEW!` badge.
    state.chrome.intro_started_at_ms = Some(0);
    state.chrome.now_ms = 450;
    state.chrome.custom_tip = Some("[NEW] Press {key:shift+tab} to cycle effort".to_owned());
    let sweep_buf = render_to_test_buffer(&state, 120, 36);
    let sweep_snap = buffer_to_string(&sweep_buf);
    assert!(
        sweep_snap.contains("Tip: Press Shift+Tab to cycle effort NEW!"),
        "{sweep_snap}"
    );
    // At t=450ms at least one bowl cell is brightened above base bowl R=0xe9 (233)
    let has_shined_bowl_pixel = (0..10u16).any(|y| {
        (0..120u16).any(|x| {
            sweep_buf.cell((x, y)).is_some_and(|c| {
                c.symbol() == "▀"
                    && matches!(c.fg, Color::Rgb(r, g, b) if r > 0xe9 && g > 0xa8 && b > 0x3b)
            })
        })
    });
    assert!(
        has_shined_bowl_pixel,
        "diagonal intro shine sweep must brighten bowl half-blocks toward white"
    );
}

#[test]
fn visual_2_powerline_top_border_status_bar_and_context_gauge() {
    let mut state = TuiAppState::oh_my_soup();
    state.chrome.model_label = "Qwen3-32B FP8 (local-vllm)".to_owned();
    state.chrome.thinking_effort = ThinkingEffort::High;
    state.chrome.cwd_display = "/home/oms".to_owned();
    state.chrome.home_dir = Some("/home/oms".to_owned());
    state.chrome.git_branch = Some("main".to_owned());
    state.chrome.git_dirty = false;
    state.chrome.context_used_tokens = 0;
    state.chrome.context_window_tokens = 131_072;

    let buf = render_to_test_buffer(&state, 120, 36);
    let snap = buffer_to_string(&buf);

    assert!(snap.contains("╭──"), "{snap}");
    assert!(snap.contains("🍜"), "{snap}");
    assert!(snap.contains(" > "), "{snap}");
    assert!(snap.contains("◒ Qwen3-32B FP8 (local-vllm)"), "{snap}");
    assert!(snap.contains("📁 ~"), "{snap}");
    assert!(snap.contains("⎇ main"), "{snap}");
    assert!(snap.contains("▶"), "{snap}");
    assert!(snap.contains("╎"), "missing speculation tick ╎:\n{snap}");
    assert!(snap.contains("┃"), "missing compaction tick ┃:\n{snap}");
    assert!(snap.contains("131K"), "missing 131K window label:\n{snap}");
    assert!(
        snap.contains("╰─ "),
        "missing ╰─ merged bottom border:\n{snap}"
    );
    assert!(
        snap.contains(" ─╯"),
        "missing ─╯ merged bottom border:\n{snap}"
    );

    // Verify exact statusLine colors (#121212 bg, #d787af model, #00afaf path, #5faf5f git clean)
    assert!(buffer_has_bg(&buf, Color::Rgb(0x12, 0x12, 0x12)));
    assert!(buffer_has_fg(&buf, Color::Rgb(0xd7, 0x87, 0xaf)));
    assert!(buffer_has_fg(&buf, Color::Rgb(0x00, 0xaf, 0xaf)));
    assert!(buffer_has_fg(&buf, Color::Rgb(0x5f, 0xaf, 0x5f)));

    // `/tmp` scratch workspace switches icon to `🗑 /tmp` + embedded percentage when tokens_used > 0
    state.chrome.cwd_display = "/tmp".to_owned();
    state.chrome.git_dirty = true;
    state.chrome.context_used_tokens = 50_000;
    state.chrome.context_window_tokens = 200_000;
    let tmp_buf = render_to_test_buffer(&state, 120, 36);
    let tmp_snap = buffer_to_string(&tmp_buf);
    assert!(tmp_snap.contains("🗑 /tmp"), "{tmp_snap}");
    assert!(tmp_snap.contains("25%"), "{tmp_snap}");
    assert!(tmp_snap.contains("200K"), "{tmp_snap}");
    assert!(buffer_has_fg(&tmp_buf, Color::Rgb(0xd7, 0xaf, 0x5f))); // statusLineGitDirty
}

#[test]
fn visual_3_all_eight_composer_shapes_and_dynamic_mode_border_colors() {
    let mut state = TuiAppState::oh_my_soup();
    state.chrome.show_welcome = false;
    state.composer.set_text("hello soup");

    for shape in ComposerShapeId::ALL {
        state.chrome.composer_shape = shape;
        let buf = render_to_test_buffer(&state, 120, 36);
        let snap = buffer_to_string(&buf);
        assert!(
            snap.contains("hello soup"),
            "shape {} failed to render draft text:\n{snap}",
            shape.as_str()
        );
        match shape {
            ComposerShapeId::Box => {
                assert!(
                    snap.contains("╭──") && snap.contains("╰─ hello soup"),
                    "{snap}"
                );
            }
            ComposerShapeId::Band => {
                assert!(
                    !snap.contains("╭──") && snap.contains("╰─ hello soup"),
                    "{snap}"
                );
            }
            ComposerShapeId::Claude => {
                assert!(
                    snap.contains("❯ hello soup") && snap.contains("131K"),
                    "{snap}"
                );
            }
            ComposerShapeId::Pi => {
                assert!(
                    snap.contains("\n hello soup\n") && snap.contains("────"),
                    "{snap}"
                );
            }
            ComposerShapeId::Borderless => {
                assert!(
                    snap.contains("❯ hello soup") && !snap.contains("╭──"),
                    "{snap}"
                );
            }
            ComposerShapeId::Rule => {
                assert!(
                    snap.contains("❯ hello soup") && snap.contains("131K"),
                    "{snap}"
                );
            }
            ComposerShapeId::Field => {
                assert!(
                    snap.contains("▐ hello soup") && snap.contains("▌"),
                    "{snap}"
                );
            }
            ComposerShapeId::Rail => {
                assert!(snap.contains("▎ hello soup"), "{snap}");
            }
        }
    }

    // Dynamic border colors in `Box` mode:
    state.chrome.composer_shape = ComposerShapeId::Box;
    state.chrome.thinking_effort = ThinkingEffort::High;

    // 1. Default High thinking effort -> #b281d6
    state.composer.set_text("normal prompt");
    let buf_normal = render_to_test_buffer(&state, 120, 36);
    assert_eq!(
        buf_normal.cell((0, 34)).unwrap().fg,
        Color::Rgb(0xb2, 0x81, 0xd6)
    );

    // 2. `!` prefix -> bashMode (#4ca1ff)
    state.composer.set_text("!cargo test");
    let buf_bash = render_to_test_buffer(&state, 120, 36);
    assert_eq!(
        buf_bash.cell((0, 34)).unwrap().fg,
        Color::Rgb(0x4c, 0xa1, 0xff)
    );

    // 3. `$` prefix -> pythonMode (#e1d22a)
    state.composer.set_text("$ 2 + 2");
    let buf_py = render_to_test_buffer(&state, 120, 36);
    assert_eq!(
        buf_py.cell((0, 34)).unwrap().fg,
        Color::Rgb(0xe1, 0xd2, 0x2a)
    );

    // 4. `/btw` prefix -> btwMode (#febc38)
    state.composer.set_text("/btw quick side check");
    let buf_btw = render_to_test_buffer(&state, 120, 36);
    assert_eq!(
        buf_btw.cell((0, 34)).unwrap().fg,
        Color::Rgb(0xfe, 0xbc, 0x38)
    );
}

#[test]
fn visual_4_slash_command_popup_filtering_and_keyboard_navigation() {
    let mut state = TuiAppState::oh_my_soup();
    state.push_user_message("Temporary message before /clear");

    // Type `/` -> opens completion popup underneath the composer
    assert_eq!(
        dispatch_terminal_key(&mut state, key(KeyCode::Char('/'))),
        KeyDispatchOutcome::None
    );
    assert!(state.composer.is_slash_popup_open());

    let buf = render_to_test_buffer(&state, 120, 36);
    let snap = buffer_to_string(&buf);
    assert!(
        snap.contains("❯ 🎛  /model") || snap.contains("❯ 🎛 /model"),
        "{snap}"
    );
    assert!(snap.contains("Switch model or reasoning effort"), "{snap}");
    assert!(snap.contains("/shape"), "{snap}");
    assert!(snap.contains("/theme"), "{snap}");

    // Navigate Down twice (`/model` -> `/shape` -> `/theme`), press Tab to open theme sub-options,
    // navigate Down 3 times (`dark` -> `light` -> `alabaster` -> `amethyst`), press Enter!
    dispatch_terminal_key(&mut state, key(KeyCode::Down));
    dispatch_terminal_key(&mut state, key(KeyCode::Down));
    dispatch_terminal_key(&mut state, key(KeyCode::Tab));
    assert_eq!(state.composer.text(), "/theme ");
    dispatch_terminal_key(&mut state, key(KeyCode::Down));
    dispatch_terminal_key(&mut state, key(KeyCode::Down));
    dispatch_terminal_key(&mut state, key(KeyCode::Down));
    dispatch_terminal_key(&mut state, key(KeyCode::Enter));
    assert_eq!(state.chrome.theme_name, "amethyst");
    assert!(state.composer.is_empty());

    // Now select `/shape claude` via `/` + `s` + `h` + Tab + Down + Down + Enter
    for ch in ['/', 's', 'h'] {
        dispatch_terminal_key(&mut state, key(KeyCode::Char(ch)));
    }
    dispatch_terminal_key(&mut state, key(KeyCode::Tab));
    assert_eq!(state.composer.text(), "/shape ");
    dispatch_terminal_key(&mut state, key(KeyCode::Down)); // band
    dispatch_terminal_key(&mut state, key(KeyCode::Down)); // claude
    dispatch_terminal_key(&mut state, key(KeyCode::Enter));
    assert_eq!(state.chrome.composer_shape, ComposerShapeId::Claude);

    // Now filter `/cl` + Up/Down + Enter to execute `/clear`
    for ch in ['/', 'c', 'l'] {
        dispatch_terminal_key(&mut state, key(KeyCode::Char(ch)));
    }
    dispatch_terminal_key(&mut state, key(KeyCode::Up));
    dispatch_terminal_key(&mut state, key(KeyCode::Down));
    dispatch_terminal_key(&mut state, key(KeyCode::Enter));
    assert!(
        state.transcript.is_empty(),
        "/clear should empty transcript"
    );
}

#[test]
fn visual_5_transcript_user_bubble_thinking_markdown_tool_cards_and_ctrl_o_expand() {
    let mut state = TuiAppState::oh_my_soup();
    state.chrome.show_welcome = false;
    state.chrome.tok_per_sec = Some(72.4);
    state.chrome.now_ms = 0; // frame 0 -> `✻` pulse glyph

    let sid = SessionId::initial();
    let rid = RunId::initial();
    let tid = TurnId::initial();
    let cid = LogicalCallId::new(1);

    // 1. `#221d1a`-filled user prompt bubble
    state.push_user_message("Refactor parser and show unified diff");

    // 2. Assistant thinking trace + Markdown headings, inline code, fenced Rust block, bullets & quote
    state.push_assistant_thinking(
        tid,
        "Checking borrow lifetimes across token slices before emitting diff.",
        1_500,
    );
    state.apply_event(&EngineEvent::AssistantTextDelta {
        session_id: sid,
        turn_id: tid,
        delta: [
            "## Parser Upgrade",
            "> Zero-copy slice borrowing verified",
            "- Updated `parse_token` implementation",
            "```rust",
            "// safe parser entrypoint",
            "pub fn parse_token() -> &'static str { \"ok\" }",
            "```",
        ]
        .join("\n"),
    });

    // 3. Tool card with > 6 lines (including `+`/`-` unified diff lines) so collapsed view shows `⟦ctrl+o: Expand⟧`
    state.apply_event(&EngineEvent::ToolCallFinished {
        session_id: sid,
        turn_id: tid,
        result: ToolResultBlock {
            logical_call_id: cid,
            provider_call_id: None,
            provider_item_id: None,
            tool_name: "read_file".to_owned(),
            outcome: ToolOutcome::Completed {
                output: ToolOutput {
                    content_blocks: vec![ContentBlock::Text {
                        text: [
                            "@@ -1,4 +1,5 @@",
                            "-let legacy = true;",
                            "+let modern = true;",
                            " context line 1",
                            " context line 2",
                            " context line 3",
                            " hidden line 7",
                            " hidden line 8",
                        ]
                        .join("\n"),
                    }],
                    details_json: json!({}),
                    is_error: false,
                    artifacts: vec![],
                },
            },
        },
    });
    state.apply_event(&EngineEvent::TurnCompleted {
        session_id: sid,
        run_id: rid,
        turn_id: tid,
        finish_reason: ProviderFinishReason::Stop,
    });

    let collapsed_buf = render_to_test_buffer(&state, 120, 36);
    let collapsed_snap = buffer_to_string(&collapsed_buf);

    // User bubble background `#221d1a`
    assert!(
        buffer_has_bg(&collapsed_buf, Color::Rgb(0x22, 0x1d, 0x1a)),
        "missing #221d1a userMessageBg"
    );
    // Collapsed thinking pulse row
    assert!(
        collapsed_snap.contains("✻ Thinking · 1.5K · 72.4 toks/s"),
        "{collapsed_snap}"
    );
    assert!(
        !collapsed_snap.contains("Checking borrow lifetimes"),
        "thinking text must stay hidden while collapsed"
    );
    // Markdown heading, blockquote, bullet, language badge, and code colors
    assert!(
        collapsed_snap.contains("Parser Upgrade"),
        "{collapsed_snap}"
    );
    assert!(
        collapsed_snap.contains("▏ Zero-copy slice borrowing verified"),
        "{collapsed_snap}"
    );
    assert!(
        collapsed_snap.contains("• Updated parse_token implementation"),
        "{collapsed_snap}"
    );
    assert!(collapsed_snap.contains("🦀 rust"), "{collapsed_snap}");
    assert!(buffer_has_fg(&collapsed_buf, Color::Rgb(0xfe, 0xbc, 0x38))); // mdHeading / bullet
    assert!(buffer_has_fg(&collapsed_buf, Color::Rgb(0xe0, 0xb7, 0xff))); // mdCode
    assert!(buffer_has_fg(&collapsed_buf, Color::Rgb(0x56, 0x9c, 0xd6))); // syntaxKeyword (`pub`, `fn`)
    assert!(buffer_has_fg(&collapsed_buf, Color::Rgb(0xe5, 0x94, 0x6f))); // syntaxString (`"ok"`)
    assert!(buffer_has_fg(&collapsed_buf, Color::Rgb(0x71, 0xa0, 0x5c))); // syntaxComment

    // Rounded tool card on `#161a1f` (`toolSuccessBg`), diff `+` green `#89d281` & `-` red `#ff5c61`, collapsed hint
    assert!(
        collapsed_snap.contains("╭─── ✔ read_file completed"),
        "{collapsed_snap}"
    );
    assert!(
        collapsed_snap.contains("… 2 more lines ⟦ctrl+o: Expand⟧"),
        "{collapsed_snap}"
    );
    assert!(
        !collapsed_snap.contains("hidden line 8"),
        "{collapsed_snap}"
    );
    assert!(buffer_has_bg(&collapsed_buf, Color::Rgb(0x16, 0x1a, 0x1f))); // toolSuccessBg
    assert!(buffer_has_fg(&collapsed_buf, Color::Rgb(0x89, 0xd2, 0x81))); // + diff green
    assert!(buffer_has_fg(&collapsed_buf, Color::Rgb(0xff, 0x5c, 0x61))); // - diff red

    // Also verify failed tool card uses `#291d1d` (`toolErrorBg`) and `✘`
    let err_cid = LogicalCallId::new(2);
    state.apply_event(&EngineEvent::ToolCallFinished {
        session_id: sid,
        turn_id: tid,
        result: ToolResultBlock {
            logical_call_id: err_cid,
            provider_call_id: None,
            provider_item_id: None,
            tool_name: "apply_patch".to_owned(),
            outcome: ToolOutcome::Failed {
                error_code: "E_CONFLICT".to_owned(),
                message: "hunk mismatch".to_owned(),
                retryable: false,
            },
        },
    });
    let err_buf = render_to_test_buffer(&state, 120, 36);
    let err_snap = buffer_to_string(&err_buf);
    assert!(err_snap.contains("✘ apply_patch"), "{err_snap}");
    assert!(buffer_has_bg(&err_buf, Color::Rgb(0x29, 0x1d, 0x1d))); // toolErrorBg

    // Verify running/pending tool card uses `#1d2129` (`toolPendingBg`)
    let pending_cid = LogicalCallId::new(3);
    state.apply_event(&EngineEvent::ToolCallStatus {
        session_id: sid,
        turn_id: tid,
        logical_call_id: pending_cid,
        tool_name: "bash".to_owned(),
        state: EffectLifecycleState::Dispatched,
    });
    let pending_buf = render_to_test_buffer(&state, 120, 36);
    assert!(buffer_has_bg(&pending_buf, Color::Rgb(0x1d, 0x21, 0x29))); // toolPendingBg

    // Press `Ctrl+O` -> expands both thinking trace and all hidden tool lines!
    dispatch_terminal_key(&mut state, ctrl_key('o'));
    assert!(state.chrome.expanded);
    let expanded_buf = render_to_test_buffer(&state, 120, 36);
    let expanded_snap = buffer_to_string(&expanded_buf);
    assert!(
        expanded_snap.contains("Checking borrow lifetimes across token slices"),
        "{expanded_snap}"
    );
    assert!(expanded_snap.contains("hidden line 8"), "{expanded_snap}");
}

#[tokio::test]
async fn visual_6_working_shimmer_and_dock_approval_dialog_r16_keyboard_resolution() {
    let (trusted_channel, trusted_driver, untrusted_ui) =
        TrustedTuiApprovalChannel::new_isolated(8, Duration::from_secs(3));
    let trusted_channel = Arc::new(trusted_channel);
    let (update_tx, update_rx) = mpsc::channel(32);
    let (prompt_tx, mut prompt_rx) = mpsc::channel(8);

    let mut chrome = UiChromeConfig::default();
    chrome.show_welcome = false;
    chrome.tok_per_sec = Some(94.6);

    let mut session = InteractiveTuiSession::new(chrome, trusted_driver, update_rx, prompt_tx);

    // 1. User types a prompt and hits Enter -> dispatches `PromptSubmit` over `prompt_tx`
    for ch in "update lib".chars() {
        session
            .handle_key_event(key(KeyCode::Char(ch)))
            .await
            .unwrap();
    }
    session.handle_key_event(key(KeyCode::Enter)).await.unwrap();
    assert_eq!(prompt_rx.recv().await.as_deref(), Some("update lib"));

    // 2. Stream `TurnStarted` -> dock shows `⎋ esc` + 3-tier shimmering `Working…` + right-docked `⚡ 94.6 tok/s`
    update_tx
        .send(InteractiveRuntimeUpdate::Engine(EngineEvent::TurnStarted {
            session_id: SessionId::new(1),
            run_id: RunId::new(1),
            turn_id: TurnId::new(1),
        }))
        .await
        .unwrap();
    session.drain_pending_updates(3_270);

    let working_buf = render_to_test_buffer(&session.state, 120, 36);
    let working_snap = buffer_to_string(&working_buf);
    assert!(working_snap.contains("⎋ esc"), "{working_snap}");
    assert!(working_snap.contains("Working…"), "{working_snap}");
    assert!(working_snap.contains("⚡ 94.6 tok/s"), "{working_snap}");

    // Verify all 3 shimmer tiers (dim #8f97a5, accent #febc38, bold accent #febc38) appear on the working row
    let working_y = (0..36u16)
        .find(|&y| {
            (0..120u16)
                .filter_map(|x| working_buf.cell((x, y)))
                .map(|c| c.symbol())
                .collect::<String>()
                .contains("Working")
        })
        .expect("locate Working… row");
    let has_dim_tier = (0..120u16).any(|x| {
        working_buf
            .cell((x, working_y))
            .is_some_and(|c| c.fg == Color::Rgb(0x8f, 0x97, 0xa5))
    });
    let has_mid_tier = (0..120u16).any(|x| {
        working_buf.cell((x, working_y)).is_some_and(|c| {
            c.fg == Color::Rgb(0xfe, 0xbc, 0x38) && !c.modifier.contains(Modifier::BOLD)
        })
    });
    let has_high_tier = (0..120u16).any(|x| {
        working_buf.cell((x, working_y)).is_some_and(|c| {
            c.fg == Color::Rgb(0xfe, 0xbc, 0x38) && c.modifier.contains(Modifier::BOLD)
        })
    });
    assert!(
        has_dim_tier && has_mid_tier && has_high_tier,
        "expected all 3 shimmer tiers on Working… row"
    );

    // 3. Dispatch real R16 `request_approval` -> Dock `ApprovalDialog` renders rounded box with `❯` & `├────┤`
    let req = sample_approval_request("appr-dock-1");
    let ch_clone = Arc::clone(&trusted_channel);
    let req_clone = req.clone();
    let approval_task = tokio::spawn(async move { ch_clone.request_approval(req_clone).await });

    // Give spawned task a tick to enqueue prompt
    tokio::time::sleep(Duration::from_millis(15)).await;
    session.drain_pending_updates(3_300);
    assert!(session.state.approval_modal.is_some());

    let dialog_buf = render_to_test_buffer(&session.state, 120, 36);
    let dialog_snap = buffer_to_string(&dialog_buf);
    assert!(
        dialog_snap.contains("╭─── 🛡 Approve fs_write (appr-dock-1)"),
        "{dialog_snap}"
    );
    assert!(dialog_snap.contains("❯ Allow once"), "{dialog_snap}");
    assert!(dialog_snap.contains("  Allow for session"), "{dialog_snap}");
    assert!(dialog_snap.contains("  Deny"), "{dialog_snap}");
    assert!(dialog_snap.contains("├────────"), "{dialog_snap}");
    assert!(
        dialog_snap.contains("↑/↓ choose · enter select · y approve · esc deny"),
        "{dialog_snap}"
    );
    // Top status bar brand switches to `? <elapsed>s` while awaiting approval!
    assert!(dialog_snap.contains("? 0s >"), "{dialog_snap}");

    // Untrusted frontend injection is strictly rejected (R16)
    let forge_res = untrusted_ui
        .submit_ui_event(UntrustedUiEvent::AttemptedApprovalInjection {
            approval_id: "appr-dock-1".to_owned(),
            forged_approve: true,
        })
        .await;
    assert_eq!(
        forge_res,
        Err(ApprovalChannelError::UntrustedChannelRejected)
    );

    // Physical keyboard Enter on `❯ Allow once` mints `TrustedInputToken` inside `TrustedApprovalDriver`!
    session.handle_key_event(key(KeyCode::Enter)).await.unwrap();
    let decision = approval_task.await.unwrap().unwrap();
    assert!(
        matches!(decision, ApprovalDecision::ApprovedOnce { ref binding, .. } if *binding == req.binding),
        "expected R16 ApprovedOnce bound to exact AuthorizationBinding, got {decision:?}"
    );
}

#[test]
fn visual_7_builtin_themes_custom_json_theme_and_symbol_presets() {
    let mut state = TuiAppState::oh_my_soup();
    state.chrome.git_branch = Some("feat/tui".to_owned());

    // 1. All 4 built-in themes (`dark`, `light`, `alabaster`, `amethyst`) paint exact terminal backgrounds
    let expected_bgs = [
        ("dark", Color::Rgb(0x18, 0x18, 0x1e)),
        ("light", Color::Rgb(0xf8, 0xf8, 0xf8)),
        ("alabaster", Color::Rgb(0xfd, 0xfc, 0xfb)),
        ("amethyst", Color::Rgb(0x14, 0x0f, 0x18)),
    ];
    for (theme_name, expected_bg) in expected_bgs {
        state.chrome.theme_name = theme_name.to_owned();
        let buf = render_to_test_buffer(&state, 120, 36);
        assert_eq!(
            buf.cell((0, 0)).unwrap().bg,
            expected_bg,
            "theme `{theme_name}` painted wrong terminal.background"
        );
    }

    // 2. Custom `OmsTheme::from_json_str` with `vars`, hex tokens, xterm-256 integer token, and `symbols.preset`
    let custom_json = r##"{
        "name": "cyber-soup",
        "vars": {
            "neon": "#00ffcc",
            "void": "#07090f",
            "ink": "#e6f1ff",
            "slate": "#445566"
        },
        "colors": {
            "accent": "neon",
            "border": "neon",
            "borderAccent": "neon",
            "borderMuted": "slate",
            "success": "#50fa7b",
            "error": "#ff5555",
            "warning": "#f1fa8c",
            "muted": "slate",
            "dim": "slate",
            "text": "",
            "thinkingText": "slate",
            "selectedBg": "#111622",
            "userMessageBg": "#101820",
            "userMessageText": "",
            "customMessageBg": "#121a24",
            "customMessageLabel": "neon",
            "toolPendingBg": "#0f1520",
            "toolSuccessBg": "#0d1a14",
            "toolErrorBg": "#201015",
            "toolTitle": "",
            "toolOutput": "slate",
            "mdHeading": "neon",
            "mdLink": "neon",
            "mdLinkUrl": "slate",
            "mdCode": "neon",
            "mdCodeBlock": "ink",
            "mdCodeBlockBorder": "slate",
            "mdQuote": "slate",
            "mdQuoteBorder": "slate",
            "mdHr": "slate",
            "mdListBullet": "neon",
            "toolDiffAdded": "#50fa7b",
            "toolDiffRemoved": "#ff5555",
            "toolDiffContext": "slate",
            "syntaxComment": "slate",
            "syntaxKeyword": "neon",
            "syntaxFunction": "ink",
            "syntaxVariable": "ink",
            "syntaxString": "#f1fa8c",
            "syntaxNumber": "#50fa7b",
            "syntaxType": "neon",
            "syntaxOperator": "ink",
            "syntaxPunctuation": "ink",
            "thinkingOff": "slate",
            "thinkingMinimal": "slate",
            "thinkingLow": "neon",
            "thinkingMedium": "neon",
            "thinkingHigh": "neon",
            "thinkingXhigh": "neon",
            "bashMode": "neon",
            "pythonMode": "#f1fa8c",
            "statusLineBg": "#05070c",
            "statusLineSep": 244,
            "statusLineModel": "neon",
            "statusLinePath": "ink",
            "statusLineGitClean": "#50fa7b",
            "statusLineGitDirty": "#f1fa8c",
            "statusLineContext": "neon",
            "statusLineSpend": "neon",
            "statusLineStaged": 70,
            "statusLineDirty": 178,
            "statusLineUntracked": 39,
            "statusLineOutput": 205,
            "statusLineCost": 205,
            "statusLineSubagents": "neon"
        },
        "terminal": {
            "background": "void",
            "foreground": "ink"
        }
    }"##;
    let parsed_theme = OmsTheme::from_json_str(custom_json).expect("parse custom theme JSON");
    assert_eq!(parsed_theme.name, "cyber-soup");
    assert_eq!(parsed_theme.accent, RgbColor::new(0x00, 0xff, 0xcc));
    assert_eq!(
        parsed_theme.status_line_sep,
        RgbColor::new(0x80, 0x80, 0x80)
    ); // xterm 244
    assert_eq!(parsed_theme.logo.bowl, RgbColor::new(0xe9, 0xa8, 0x3b)); // SOUP_LOGO_DEFAULTS fallback

    state.chrome.custom_theme = Some(parsed_theme);
    let custom_buf = render_to_test_buffer(&state, 120, 36);
    assert_eq!(
        custom_buf.cell((0, 0)).unwrap().bg,
        Color::Rgb(0x07, 0x09, 0x0f)
    );
    state.chrome.custom_theme = None;
    state.chrome.theme_name = "dark".to_owned();

    // 3. Symbol presets (`unicode`, `nerd`, `ascii`)
    state.chrome.symbol_preset = SymbolPreset::Unicode;
    let uni_snap = buffer_to_string(&render_to_test_buffer(&state, 120, 36));
    assert!(uni_snap.contains("🍜") && uni_snap.contains("📁 ~") && uni_snap.contains("▶"));

    state.chrome.symbol_preset = SymbolPreset::Nerd;
    let nerd_snap = buffer_to_string(&render_to_test_buffer(&state, 120, 36));
    assert!(
        nerd_snap.contains("\u{f115} ~") && nerd_snap.contains("\u{e0b0}"),
        "expected Nerd Font folder & powerline glyphs:\n{nerd_snap}"
    );

    state.chrome.symbol_preset = SymbolPreset::Ascii;
    let ascii_snap = buffer_to_string(&render_to_test_buffer(&state, 120, 36));
    assert!(
        ascii_snap.contains("+--")
            && ascii_snap.contains("pi > [high]")
            && ascii_snap.contains("[D] ~")
            && ascii_snap.contains("git: feat/tui"),
        "expected pure ASCII symbol preset glyphs:\n{ascii_snap}"
    );
}
