//! The public interface of the crate: rendering, the surface protocol and trusted approvals.

use std::{sync::Arc, time::Duration};

use oms_contracts::{
    ApprovalDecision, ApprovalRequest, ApprovalSeverity, ArtifactDigest, AuthorizationBinding,
    BranchId, CapabilityEpoch, CapabilitySpec, ContentBlock, ContentDigest, ContractSlot,
    EffectLifecycleState, EngineEvent, ExecutionContextScope, FsConstraints, HostUiResponse,
    LeaseEpoch, LogicalCallId, ModuleManifest, PolicyEpoch, ProviderFinishReason, ResourceHandleId,
    RunId, SessionId, SpeculationClass, ToolOutcome, ToolOutput, ToolProgressUpdate,
    ToolResultBlock, TurnId,
};
use oms_frontend_tui::{
    ApprovalChannelError, ApprovalChoice, ApprovalIndicator, ComposerEditor, ComposerShapeId,
    CreditGate, InteractiveTuiSession, OmsTheme, RgbColor, StatusBarInput, SurfaceRegion,
    TSP_APC_PREFIX, TSP_ST_SUFFIX, ThinkingEffort, TrustedTuiApprovalChannel, TspError, TspFrame,
    TspFrameDecoder, TspVerb, TuiAppState, UiChromeConfig, UntrustedUiEvent, buffer_to_string,
    decode_tsp_frame, encode_tsp_frame, render_composer, render_oh_my_soup_to_test_buffer,
    render_to_test_buffer, sanitize_terminal_text,
};
use oms_sdk::TrustedApprovalChannel;
use serde_json::json;

fn sample_approval_request(approval_id: &str) -> ApprovalRequest {
    ApprovalRequest {
        approval_id: approval_id.to_owned(),
        severity: ApprovalSeverity::High,
        summary: "Write workspace file src/main.rs".to_owned(),
        requested_capabilities: vec![CapabilitySpec::FsRead {
            root_handle: ResourceHandleId::new("workspace-root").unwrap(),
            subpath: None,
            constraints: FsConstraints {
                max_read_bytes: Some(65_536),
                allow_list_dir: true,
                allow_subdirectories: true,
                allowed_extensions: vec![],
            },
        }],
        binding: AuthorizationBinding {
            module_digest: ArtifactDigest::sha256_of(b"oms-tool-files-v0.1.0"),
            tool_id: "fs_write".to_owned(),
            finalized_op_digest: ContentDigest::sha256_of(b"write:src/main.rs"),
            resolved_resource_ids: vec![ResourceHandleId::new("workspace-root").unwrap()],
            logical_call_id: LogicalCallId::new(7),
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
fn module_manifest_parses_and_validates() {
    let manifest = ModuleManifest::from_toml_str(include_str!("../oms-module.toml"))
        .expect("oms-module.toml must parse cleanly");
    assert_eq!(manifest.module_id.as_str(), "oms/frontend-tui");
    assert_eq!(manifest.module_package_version.to_string(), "0.1.0");
    assert_eq!(manifest.interfaces.len(), 1);
    assert_eq!(manifest.interfaces[0].slot, ContractSlot::Frontend);
}

#[test]
fn ratatui_test_backend_renders_streaming_transcript_structured_details_and_modal() {
    let mut state = TuiAppState::new();
    let sid = SessionId::initial();
    let bid = BranchId::initial();
    let rid = RunId::initial();
    let tid = TurnId::initial();
    let cid = LogicalCallId::new(42);

    state.push_user_message("Inspect Cargo.toml safely");
    state.apply_event(&EngineEvent::SessionReady {
        session_id: sid,
        branch_id: bid,
        lease_epoch: LeaseEpoch::new(2),
    });
    state.apply_event(&EngineEvent::TurnStarted {
        session_id: sid,
        run_id: rid,
        turn_id: tid,
    });
    state.apply_event(&EngineEvent::AssistantTextDelta {
        session_id: sid,
        turn_id: tid,
        delta: "Reading ".to_owned(),
    });
    state.apply_event(&EngineEvent::AssistantTextDelta {
        session_id: sid,
        turn_id: tid,
        delta: "workspace manifest...".to_owned(),
    });
    state.apply_event(&EngineEvent::ToolCallStatus {
        session_id: sid,
        turn_id: tid,
        logical_call_id: cid,
        tool_name: "read_file".to_owned(),
        state: EffectLifecycleState::Proposed,
    });
    state.apply_event(&EngineEvent::ToolProgress(ToolProgressUpdate {
        logical_call_id: cid,
        message: "streaming chunk".to_owned(),
        bytes_processed: Some(128),
        total_bytes: Some(256),
    }));
    // Adversarial tool attempts to inject raw ANSI CSI/OSC into details_json & text!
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
                        text: "\x1b[31m[package]\x1b[0m name = \"oms\"".to_owned(),
                    }],
                    details_json: json!({
                        "path": "Cargo.toml\x1b]52;c;ZXZpbA==\x07",
                        "lines": 18,
                        "truncated": false
                    }),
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
    state.apply_event(&EngineEvent::Error {
        code: "E_TEST".to_owned(),
        message: "non-fatal notice".to_owned(),
    });

    // Render base transcript + structured details + dock
    let buf = render_to_test_buffer(&state, 100, 26);
    let snapshot = buffer_to_string(&buf);
    assert!(snapshot.contains("OMS Transcript [Main]"), "{snapshot}");
    assert!(
        snapshot.contains("You: Inspect Cargo.toml safely"),
        "{snapshot}"
    );
    assert!(
        snapshot.contains("Assistant (turn:1): Reading workspace manifest..."),
        "{snapshot}"
    );
    assert!(
        snapshot.contains("[tool read_file #42] Completed - completed"),
        "{snapshot}"
    );
    assert!(
        snapshot.contains("progress: streaming chunk (128/256 bytes)"),
        "{snapshot}"
    );
    assert!(
        snapshot.contains("output: [package] name = \"oms\""),
        "{snapshot}"
    );
    assert!(snapshot.contains("path: Cargo.toml"), "{snapshot}");
    assert!(snapshot.contains("lines: 18"), "{snapshot}");
    assert!(snapshot.contains("truncated: false"), "{snapshot}");
    assert!(
        snapshot.contains("[ERROR E_TEST] non-fatal notice"),
        "{snapshot}"
    );
    assert!(
        snapshot.contains("session:1 | branch:1 | lease_epoch:2"),
        "{snapshot}"
    );
    // Crucial: zero raw ESC or injected clipboard bytes in rendered output!
    assert!(
        !snapshot.contains('\x1b'),
        "raw ESC leaked into render buffer!"
    );
    assert!(
        !snapshot.contains("ZXZpbA=="),
        "OSC payload leaked into render buffer!"
    );

    // Now render with Trusted Approval Modal active in Layer region
    state.show_approval_modal(sample_approval_request("appr-99"));
    let modal_buf = render_to_test_buffer(&state, 100, 26);
    let modal_snapshot = buffer_to_string(&modal_buf);
    assert!(
        modal_snapshot.contains("Trusted Approval Required [Layer]"),
        "{modal_snapshot}"
    );
    assert!(
        modal_snapshot.contains("Approval ID: appr-99"),
        "{modal_snapshot}"
    );
    assert!(
        modal_snapshot.contains("Tool: fs_write | Write workspace file src/main.rs"),
        "{modal_snapshot}"
    );
    assert!(
        modal_snapshot.contains("Epochs: lease=3 policy=2 cap=4"),
        "{modal_snapshot}"
    );
    assert!(
        modal_snapshot.contains("y: Approve Once"),
        "{modal_snapshot}"
    );

    // Project state to all 3 TSP surface regions (Main, Dock, Layer)
    let tsp_frames = state.project_tsp_frames("surf-1");
    assert_eq!(tsp_frames.len(), 3);
    assert_eq!(tsp_frames[0].region, Some(SurfaceRegion::Main));
    assert_eq!(tsp_frames[1].region, Some(SurfaceRegion::Dock));
    assert_eq!(tsp_frames[2].region, Some(SurfaceRegion::Layer));
}

#[test]
fn tsp_encode_decode_roundtrip_all_verbs_and_regions() {
    let verbs = [
        (TspVerb::Hello, None),
        (TspVerb::Frame, Some(SurfaceRegion::Main)),
        (TspVerb::Patch, Some(SurfaceRegion::Dock)),
        (TspVerb::Credits, None),
        (TspVerb::Focus, Some(SurfaceRegion::Layer)),
        (TspVerb::Input, Some(SurfaceRegion::Dock)),
        (TspVerb::Close, None),
    ];

    let mut wire_stream = String::new();
    for (idx, (verb, region)) in verbs.iter().enumerate() {
        let mut frame = match region {
            Some(surface) => {
                TspFrame::for_region(*verb, *surface, json!({ "idx": idx, "ok": true }))
            }
            None => TspFrame::new(*verb, json!({ "idx": idx, "ok": true })),
        };
        frame.seq = Some((idx + 1) as u64);

        let encoded = encode_tsp_frame(&frame).expect("encode must succeed");
        assert!(encoded.starts_with(TSP_APC_PREFIX));
        assert!(encoded.ends_with(TSP_ST_SUFFIX));
        let expected_prefix = format!("{}{};", TSP_APC_PREFIX, verb.as_wire());
        assert!(encoded.starts_with(&expected_prefix), "encoded={encoded}");

        let decoded = decode_tsp_frame(&encoded).expect("decode must succeed");
        assert_eq!(decoded, frame);
        wire_stream.push_str(&encoded);
    }

    // Streaming incremental decode split mid-APC prefix and mid-JSON
    let mut decoder = TspFrameDecoder::default();
    let mut collected = Vec::new();
    for chunk in wire_stream.as_bytes().chunks(13) {
        let piece = std::str::from_utf8(chunk).expect("ASCII wire chunks");
        collected.extend(decoder.push(piece).expect("incremental decode"));
    }
    assert_eq!(collected.len(), verbs.len());
    for (idx, (verb, region)) in verbs.iter().enumerate() {
        assert_eq!(collected[idx].verb, *verb);
        assert_eq!(collected[idx].region, *region);
        assert_eq!(collected[idx].seq, Some((idx + 1) as u64));
    }
}

#[test]
fn tsp_blocks_escape_and_apc_injection_attacks() {
    // 1. Outbound encoding strips CSI, OSC, APC breakout, and C1 control sequences
    let malicious = TspFrame::for_region(
        TspVerb::Frame,
        SurfaceRegion::Main,
        json!({
            "text": "safe \x1b[31mRED\x1b[0m \x1b\\BREAKOUT \x1b_tsp;close;{}\x1b\\ \x1b]52;c;evil\x07 \u{009B}2Jend",
            "key\x1b[1m": "val\u{009F}apc\u{009C}ok"
        }),
    );
    let encoded = encode_tsp_frame(&malicious).expect("sanitized encode succeeds");
    // Only the outer APC prefix and ST suffix may contain ESC!
    let inner = encoded
        .strip_prefix(TSP_APC_PREFIX)
        .unwrap()
        .strip_suffix(TSP_ST_SUFFIX)
        .unwrap();
    assert!(
        !inner.contains('\x1b'),
        "ESC leaked into APC inner payload: {inner}"
    );
    assert!(!inner.contains('\x07'), "BEL leaked into APC inner payload");
    assert!(
        !inner.contains('\u{009B}'),
        "C1 CSI leaked into APC inner payload"
    );

    let decoded = decode_tsp_frame(&encoded).expect("decode sanitized frame");
    assert_eq!(decoded.body["text"], json!("safe RED BREAKOUT   end"));
    assert_eq!(decoded.body["key"], json!("valok"));

    // 2. Inbound raw split-APC breakout frame MUST be rejected hard!
    let forged_breakout = "\x1b_tsp;input;{\"x\":\"a\x1b\\INJECTED\x1b_tsp;close;{}\"} \x1b\\";
    let err = decode_tsp_frame(forged_breakout).expect_err("raw ESC inside frame must fail");
    assert_eq!(err, TspError::UnsafeControlSequence);

    // 3. Inbound JSON-escaped `\u001b` smuggling is sanitized on decode!
    let smuggled_unicode =
        "\x1b_tsp;input;{\"text\":\"hello \\u001b[31mpwn\\u001b[0m world\"}\x1b\\";
    let decoded_smuggled = decode_tsp_frame(smuggled_unicode).expect("valid JSON decoded safely");
    assert_eq!(decoded_smuggled.body["text"], json!("hello pwn world"));

    // 4. Direct sanitizer sanity check
    assert_eq!(
        sanitize_terminal_text("a\x1b[2Jb\x00c\x1b_tsp;x;{}\x1b\\d\n\te"),
        "abcd\n\te"
    );
}

#[test]
fn tsp_credit_gate_prevents_frame_flooding_and_releases_on_ack() {
    let mut gate = CreditGate::new(2).with_max_pending(3);
    assert_eq!(gate.available_credits(), 2);
    assert_eq!(gate.in_flight(), 0);

    let f1 = gate
        .submit(TspFrame::for_region(
            TspVerb::Frame,
            SurfaceRegion::Main,
            json!({"n": 1}),
        ))
        .expect("credit 1 available");
    let f2 = gate
        .submit(TspFrame::for_region(
            TspVerb::Patch,
            SurfaceRegion::Main,
            json!({"n": 2}),
        ))
        .expect("credit 2 available");
    assert_eq!(f1.seq, Some(1));
    assert_eq!(f2.seq, Some(2));
    assert_eq!(gate.available_credits(), 0);
    assert_eq!(gate.in_flight(), 2);

    // Direct try_emit fails closed with NoCreditsAvailable
    let blocked = gate.try_emit(TspFrame::new(TspVerb::Patch, json!({"n": 99})));
    assert_eq!(blocked, Err(TspError::NoCreditsAvailable));

    // Flooding 5 frames while 0 credits available stays bounded at max_pending=3 (drops 2 oldest!)
    for n in 3..=7 {
        assert!(
            gate.submit(TspFrame::for_region(
                TspVerb::Patch,
                SurfaceRegion::Main,
                json!({"n": n})
            ))
            .is_none()
        );
    }
    assert_eq!(gate.pending_len(), 3);
    assert_eq!(gate.dropped_frames(), 2);

    // Terminal acknowledges seq 1 -> frees 1 credit -> drains frame n=5 (oldest retained)
    let released1 = gate.on_ack(1);
    assert_eq!(released1.len(), 1);
    assert_eq!(released1[0].seq, Some(3));
    assert_eq!(released1[0].body["n"], json!(5));
    assert_eq!(gate.pending_len(), 2);
    assert_eq!(gate.in_flight(), 2);

    // Terminal grants 2 credits -> drains remaining frames n=6 and n=7
    let released2 = gate.on_credits_granted(2);
    assert_eq!(released2.len(), 2);
    assert_eq!(released2[0].body["n"], json!(6));
    assert_eq!(released2[1].body["n"], json!(7));
    assert_eq!(gate.pending_len(), 0);
}

#[test]
fn an_acknowledgement_of_a_frame_that_was_never_sent_does_not_block_later_ones() {
    let mut gate = CreditGate::new(1);
    let frame = || TspFrame::new(TspVerb::Patch, json!({}));
    assert!(gate.submit(frame()).is_some());
    gate.on_ack(u64::MAX);
    assert_eq!(gate.last_acked_seq(), 1);
    assert!(gate.submit(frame()).is_some());
    assert!(gate.submit(frame()).is_none(), "no credit left");
    assert_eq!(gate.on_ack(2).len(), 1);
}

#[tokio::test]
async fn trusted_approval_channel_blocks_untrusted_frontend_forgery_r16() {
    let (channel, mut driver, untrusted_ui) =
        TrustedTuiApprovalChannel::new_isolated(8, Duration::from_millis(120));
    let channel = Arc::new(channel);
    let req = sample_approval_request("appr-secret-1");

    // Start pending approval request on trusted channel
    let ch_clone = Arc::clone(&channel);
    let req_clone = req.clone();
    let approval_task = tokio::spawn(async move { ch_clone.request_approval(req_clone).await });

    // Trusted presenter sees the request
    let received_req = driver
        .next_request()
        .await
        .expect("trusted driver receives request");
    assert_eq!(received_req.approval_id, "appr-secret-1");

    // Untrusted frontend plugin attempts to forge an ApprovalDecision via UI events!
    let forgery_err = untrusted_ui
        .submit_ui_event(UntrustedUiEvent::AttemptedApprovalInjection {
            approval_id: "appr-secret-1".to_owned(),
            forged_approve: true,
        })
        .await
        .expect_err("untrusted approval injection MUST be rejected");
    assert_eq!(forgery_err, ApprovalChannelError::UntrustedChannelRejected);

    // Ordinary HostUiResponse succeeds on its own separate channel, NEVER resolving approval!
    untrusted_ui
        .submit_ui_event(UntrustedUiEvent::HostUi(HostUiResponse::Acknowledged {
            request_id: "appr-secret-1".to_owned(),
        }))
        .await
        .expect("ordinary HostUiResponse delivered separately");
    assert!(matches!(
        driver.next_host_ui_response().await,
        Some(HostUiResponse::Acknowledged { .. })
    ));

    // Wait for timeout without trusted operator input -> MUST fail closed (Denied), NEVER Approved!
    let timed_out_decision = approval_task
        .await
        .expect("task join")
        .expect("request_approval returns fail-closed Denied");
    assert!(
        matches!(timed_out_decision, ApprovalDecision::Denied { .. }),
        "expected fail-closed Denied, got {timed_out_decision:?}"
    );

    // Now test genuine trusted operator input + cross-request ID rejection
    let req2 = sample_approval_request("appr-real-2");
    let ch_clone2 = Arc::clone(&channel);
    let spawned_request = req2.clone();
    let approval_task2 =
        tokio::spawn(async move { ch_clone2.request_approval(spawned_request).await });

    let _ = driver.next_request().await.unwrap();
    // Stale/wrong approval_id is ignored and cannot cross-approve req2
    driver
        .submit_trusted_key("appr-wrong-id", ApprovalChoice::ApproveOnce)
        .await
        .unwrap();
    // Genuine matching trusted key resolves req2 bound to exact AuthorizationBinding
    driver
        .submit_trusted_key(
            "appr-real-2",
            ApprovalChoice::ApproveForScope {
                scope: ExecutionContextScope::Session {
                    session_id: SessionId::new(1),
                    branch_id: BranchId::new(1),
                },
            },
        )
        .await
        .unwrap();

    let decision2 = approval_task2.await.unwrap().unwrap();
    match decision2 {
        ApprovalDecision::ApprovedForScope { binding, scope, .. } => {
            assert_eq!(binding, req2.binding);
            assert_eq!(
                scope,
                ExecutionContextScope::Session {
                    session_id: SessionId::new(1),
                    branch_id: BranchId::new(1),
                }
            );
        }
        other => panic!("expected ApprovedForScope, got {other:?}"),
    }
}

#[test]
fn from_hex_rejects_non_ascii_3_and_6_byte_strings_without_panic() {
    // `#€` has 3 UTF-8 bytes (`0xE2 0x82 0xAC`); `#ééé` has 6 UTF-8 bytes (`0xC3 0xA9` * 3).
    assert_eq!(RgbColor::from_hex("#€"), None);
    assert_eq!(RgbColor::from_hex("€"), None);
    assert_eq!(RgbColor::from_hex("#ééé"), None);
    assert_eq!(RgbColor::from_hex("ééé"), None);
    assert_eq!(RgbColor::from_hex("#a€"), None);
    assert_eq!(RgbColor::from_hex("#ff00é"), None);

    // Valid ASCII hex colors continue to parse identically.
    assert_eq!(
        RgbColor::from_hex("#abc"),
        Some(RgbColor::new(0xaa, 0xbb, 0xcc))
    );
    assert_eq!(
        RgbColor::from_hex("#1a2b3c"),
        Some(RgbColor::new(0x1a, 0x2b, 0x3c))
    );
}

#[test]
fn bidi_controls_and_chrome_osc52_tsp_escapes_are_stripped() {
    // 1. All Unicode Bidi override/isolate/control codepoints must be stripped.
    let bidi_payload = concat!(
        "safe",
        "\u{202A}\u{202B}\u{202C}\u{202D}\u{202E}",
        "\u{2066}\u{2067}\u{2068}\u{2069}",
        "\u{200E}\u{200F}\u{061C}",
        "text"
    );
    assert_eq!(sanitize_terminal_text(bidi_payload), "safetext");

    // 2. Approval dialog strips Bidi spoofing in summary, tool_id, and approval_id.
    let mut state = TuiAppState::oh_my_soup();
    let mut req = sample_approval_request("appr-\u{202E}1");
    req.binding.tool_id = "fs_\u{2066}write\u{2069}".to_owned();
    req.summary = "Write \u{202E}gpj.txt\u{202C} safely".to_owned();
    state.show_approval_modal(req);
    let modal_snap = buffer_to_string(&render_oh_my_soup_to_test_buffer(&state, 100, 24));
    assert!(
        !modal_snap.contains('\u{202E}'),
        "RLO leaked into approval dialog"
    );
    assert!(
        !modal_snap.contains('\u{2066}'),
        "LRI leaked into approval dialog"
    );
    assert!(
        !modal_snap.contains('\u{2069}'),
        "PDI leaked into approval dialog"
    );
    assert!(
        !modal_snap.contains('\u{202C}'),
        "PDF leaked into approval dialog"
    );
    assert!(
        modal_snap.contains("Approve fs_write (appr-1)"),
        "{modal_snap}"
    );

    // 3. Chrome fields (`cwd_display`, `git_branch`, `model_label`, `version`, `custom_tip`)
    //    and composer draft text must strip OSC 52 and TSP APC injection sequences.
    let mut state = TuiAppState::oh_my_soup();
    state.chrome.cwd_display = "/repo/\x1b]52;c;ZXZpbA==\x07dir".to_owned();
    state.chrome.git_branch = Some("main\x1b_tsp;close;{}\x1b\\\u{202E}".to_owned());
    state.chrome.model_label = "model\x1b[31m-x\x1b[0m".to_owned();
    state.chrome.version = "0.2.0\x1b]52;c;dmVy\x07".to_owned();
    state.chrome.custom_tip = Some("tip \x1b_tsp;frame;{}\x1b\\ clean".to_owned());
    state
        .composer
        .set_text("hello \x1b]52;c;Y29tcA==\x07\x1b_tsp;close;{}\x1b\\world");

    let snap = buffer_to_string(&render_oh_my_soup_to_test_buffer(&state, 120, 36));
    assert!(
        !snap.contains('\x1b'),
        "raw ESC leaked into rendered frame:\n{snap}"
    );
    assert!(
        !snap.contains('\x07'),
        "raw BEL leaked into rendered frame:\n{snap}"
    );
    assert!(
        !snap.contains('\u{202E}'),
        "RLO leaked into rendered frame:\n{snap}"
    );
    assert!(
        !snap.contains("ZXZpbA=="),
        "OSC 52 payload leaked from cwd_display:\n{snap}"
    );
    assert!(
        !snap.contains("dmVy"),
        "OSC 52 payload leaked from version:\n{snap}"
    );
    assert!(
        !snap.contains("Y29tcA=="),
        "OSC 52 payload leaked from composer:\n{snap}"
    );
    assert!(snap.contains("/repo/dir"), "{snap}");
    assert!(snap.contains("main"), "{snap}");
    assert!(snap.contains("model-x"), "{snap}");
    assert!(snap.contains("v0.2.0"), "{snap}");
    assert!(snap.contains("hello world"), "{snap}");
}

#[test]
fn tsp_decoder_enforces_pre_push_cap_and_resyncs_after_stray_prefix() {
    // 1. Pre-push cap rejects oversized chunk before mutating/growing internal buffer.
    let mut decoder = TspFrameDecoder::new(64);
    let cap = decoder.max_buffer_bytes();
    let oversized = "x".repeat(cap + 1);
    let err = decoder
        .push(&oversized)
        .expect_err("oversized chunk must fail closed before push_str");
    assert_eq!(
        err,
        TspError::PayloadTooLarge {
            size: cap + 1,
            limit: cap
        }
    );
    assert_eq!(decoder.buffered_len(), 0);

    // 2. Stray unclosed `TSP_APC_PREFIX` before a valid frame resyncs cleanly without losing the frame.
    let valid_frame = TspFrame::for_region(
        TspVerb::Frame,
        SurfaceRegion::Main,
        json!({ "recovered": true }),
    );
    let encoded_valid = encode_tsp_frame(&valid_frame).expect("encode valid frame");

    let mut decoder = TspFrameDecoder::new(512);
    let corrupted_stream = format!(
        "noise {TSP_APC_PREFIX}stray_unclosed_1 {TSP_APC_PREFIX}stray_unclosed_2 {encoded_valid}"
    );
    let resynced_frames = decoder
        .push(&corrupted_stream)
        .expect("decoder must resync to last TSP_APC_PREFIX before ST");
    assert_eq!(resynced_frames, vec![valid_frame.clone()]);

    // 3. Also verify resync works when the stray prefix arrives in an earlier chunk.
    let mut chunked_decoder = TspFrameDecoder::new(512);
    assert_eq!(
        chunked_decoder
            .push(&format!("{TSP_APC_PREFIX}abandoned_partial_body"))
            .unwrap(),
        [] as [TspFrame; 0]
    );
    let chunked_frames = chunked_decoder
        .push(&encoded_valid)
        .expect("resync across chunks must recover valid frame");
    assert_eq!(chunked_frames, vec![valid_frame]);
}

#[test]
fn tiny_terminal_4x4_keeps_r16_approval_dialog_visible() {
    let mut state = TuiAppState::oh_my_soup();
    state.chrome.composer_shape = ComposerShapeId::Claude;
    state.show_approval_modal(sample_approval_request("appr-tiny-1"));

    // 4×4 ultra-tiny terminal: approval prompt MUST remain visible, never blank.
    let buf_4x4 = render_oh_my_soup_to_test_buffer(&state, 4, 4);
    let snap_4x4 = buffer_to_string(&buf_4x4);
    assert!(
        snap_4x4.contains("APPR"),
        "4x4 terminal hid active R16 approval dialog:\n{snap_4x4}"
    );
    assert!(
        snap_4x4.contains("y/n?"),
        "4x4 terminal missing approval key hint:\n{snap_4x4}"
    );

    // 40×4 tiny height terminal with tall 4-row Claude composer: approval dialog MUST stay visible.
    let short_buf = render_oh_my_soup_to_test_buffer(&state, 40, 4);
    let short_snap = buffer_to_string(&short_buf);
    assert!(
        short_snap.contains("Approve fs_write"),
        "40x4 terminal hid active R16 approval dialog behind composer:\n{short_snap}"
    );
    assert!(
        short_snap.contains("Allow once"),
        "40x4 terminal missing selected approval choice:\n{short_snap}"
    );
}

#[test]
fn combining_marks_do_not_drift_composer_caret_column() {
    let theme = OmsTheme::dark();
    let mut editor = ComposerEditor::new();
    // "e" (width 1) + U+0301 combining acute accent (width 0) + "x" (width 1) => total display width 2.
    editor.set_text("e\u{0301}x");

    let status_input = StatusBarInput {
        model_label: "test",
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
    };

    let rendered = render_composer(&theme, ComposerShapeId::Box, &editor, &status_input, 40);
    // In `Box` shape, text_col_offset = 3 and first_text_row_index = 1.
    // Width of "e\u{0301}x" is 2, so caret must sit at col 3 + 2 = 5 (NOT 6!).
    assert_eq!(rendered.cursor_pos, Some((5, 1)));
}

#[tokio::test]
async fn event_loop_runs_async_select_and_drains_queued_keys_without_blocking_runtime() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::{Terminal, backend::TestBackend};
    use tokio::sync::mpsc;

    let (_ch, driver, _untrusted) =
        TrustedTuiApprovalChannel::new_isolated(4, Duration::from_secs(1));
    let (_update_tx, update_rx) = mpsc::channel(8);
    let (prompt_tx, mut prompt_rx) = mpsc::channel(8);
    let (key_tx, mut key_rx) = mpsc::channel(32);

    let mut session =
        InteractiveTuiSession::new(UiChromeConfig::default(), driver, update_rx, prompt_tx)
            .with_frame_interval(Duration::from_millis(16));

    // Spawn a concurrent task on the SAME single-threaded Tokio runtime to prove it is never starved.
    let feeder = tokio::spawn(async move {
        for ch in "hi".chars() {
            key_tx
                .send(Ok(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE)))
                .await
                .unwrap();
        }
        key_tx
            .send(Ok(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)))
            .await
            .unwrap();
        key_tx
            .send(Ok(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)))
            .await
            .unwrap();
    });

    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    tokio::time::timeout(
        Duration::from_secs(2),
        session.run_with_key_channel(&mut terminal, &mut key_rx),
    )
    .await
    .expect("event loop must not deadlock or starve single-threaded runtime")
    .expect("clean exit on Ctrl+C");

    feeder.await.unwrap();
    assert_eq!(prompt_rx.recv().await.as_deref(), Some("hi"));
}
