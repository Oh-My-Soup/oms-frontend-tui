//! Integration tests for live Tern Surface Protocol (`tsp::live`): handshake negotiation,
//! incremental tree patch reconciliation, chunked SHA-256-verified blob transfers with hard
//! caps (`CS-37`), and strict `R16` trusted approval isolation.

#![cfg(feature = "tui-tsp-live")]

use std::{fmt::Write as _, time::Duration};

use oms_contracts::{
    ApprovalDecision, ApprovalRequest, ApprovalSeverity, ArtifactDigest, AuthorizationBinding,
    BranchId, CapabilityEpoch, ContentDigest, LeaseEpoch, LogicalCallId, PolicyEpoch, SessionId,
    SpeculationClass,
};
use oms_frontend_tui::{
    ApprovalChannelError, ApprovalChoice, HelloHandshakeState, MAX_CHUNKS_PER_BLOB, SurfaceRegion,
    TrustedTuiApprovalChannel, TspBlobChunk, TspBlobTransfer, TspFrame, TspHelloHandshake,
    TspLiveBackend, TspLiveError, TspLiveInputEvent, TspLiveLimits, TspNode, TspPatchOp,
    TspPatchReconciler, TspVerb, decode_tsp_frame_with_limit, encode_tsp_frame,
};
use oms_sdk::TrustedApprovalChannel as _;
use serde_json::json;

#[test]
fn hello_handshake_negotiates_clamps_limits_sanitizes_strings_and_rejects_bad_version() {
    let limits = TspLiveLimits {
        max_apc_body_bytes: 8_192,
        ..TspLiveLimits::default()
    };
    let mut handshake = TspHelloHandshake::new(
        "oms\x1b[31m",
        Some("1.0\x07"),
        vec!["blobs".to_owned(), "edit\x1b]0;bad\x07".to_owned()],
        limits,
    );
    assert_eq!(handshake.state(), HelloHandshakeState::Idle);

    let query_apc = handshake.encode_query_apc().expect("encodes hello query");
    assert_eq!(handshake.state(), HelloHandshakeState::QuerySent);
    assert!(query_apc.starts_with("\x1b_tsp;hello;"));
    assert!(!query_apc.contains("\x1b[31m"));

    // Peer claims huge apc/credits and embeds escape sequences in terminal name.
    let reply = TspFrame::new(
        TspVerb::Hello,
        json!({
            "r": "hello",
            "v": 1,
            "term": "tern\x1b[2J-gui",
            "kinds": ["box", "markdown"],
            "features": ["blobs", "edit"],
            "apc": 999_999,
            "credits": 500,
            "cols": 120,
            "dark": true,
            "reduceMotion": true,
        }),
    );
    let caps = handshake
        .apply_reply_frame(&reply)
        .expect("confirms valid v1 hello");
    assert_eq!(handshake.state(), HelloHandshakeState::Confirmed);
    assert_eq!(caps.terminal_name, "tern-gui");
    assert_eq!(caps.apc_limit, 8_192);
    assert_eq!(caps.credits, 32);
    assert!(caps.reduce_motion);
    assert!(handshake.supports_feature("blobs"));

    // Unsupported version fails closed and transitions to Unsupported.
    let bad_reply = TspFrame::new(
        TspVerb::Hello,
        json!({ "r": "hello", "v": 99, "term": "future" }),
    );
    assert_eq!(
        handshake.apply_reply_frame(&bad_reply),
        Err(TspLiveError::UnsupportedProtocolVersion {
            peer_version: 99,
            expected: 1,
        })
    );
    assert_eq!(handshake.state(), HelloHandshakeState::Unsupported);
}

#[test]
fn patch_reconciler_emits_minimal_incremental_ops_and_enforces_tree_caps() {
    let mut reconciler = TspPatchReconciler::new(TspLiveLimits::default());
    let blob_id = TspBlobTransfer::content_address(b"hello-image");

    let initial = vec![
        TspNode::new("msg-1", "markdown")
            .with_text("Hello")
            .with_prop("role", json!("assistant"))
            .with_prop("blob", json!(blob_id)),
        TspNode::new("msg-2", "text").with_text("Second"),
    ];
    let first_batch = reconciler
        .reconcile(SurfaceRegion::Main, &initial)
        .expect("initial reconcile");
    assert_eq!(first_batch.ops.len(), 2);
    assert_eq!(first_batch.referenced_blobs, vec![blob_id.clone()]);

    // Reconciling the exact same tree produces zero ops.
    let noop = reconciler
        .reconcile(SurfaceRegion::Main, &initial)
        .expect("noop reconcile");
    assert_eq!(noop.ops.len(), 0);

    // Extending text emits TextAppend; changing/removing props emits minimal SetProps; reordering emits Move.
    let updated = vec![
        TspNode::new("msg-2", "text").with_text("Replaced"),
        TspNode::new("msg-1", "markdown")
            .with_text("Hello world!")
            .with_prop("blob", json!(blob_id))
            .with_prop("streaming", json!(false)),
    ];
    let second_batch = reconciler
        .reconcile(SurfaceRegion::Main, &updated)
        .expect("incremental reconcile");
    assert!(second_batch.ops.iter().any(|op| matches!(
        op,
        TspPatchOp::TextAppend { node_id, suffix } if node_id == "msg-1" && suffix == " world!"
    )));
    assert!(second_batch.ops.iter().any(|op| matches!(
        op,
        TspPatchOp::TextReplace { node_id, text: Some(txt) } if node_id == "msg-2" && txt == "Replaced"
    )));
    assert!(second_batch.ops.iter().any(|op| matches!(
        op,
        TspPatchOp::SetProps { node_id, props }
            if node_id == "msg-1"
                && props.get("role") == Some(&serde_json::Value::Null)
                && props.get("streaming") == Some(&json!(false))
    )));
    assert!(
        second_batch
            .ops
            .iter()
            .any(|op| matches!(op, TspPatchOp::Move { .. }))
    );

    // Tight caps reject deep nesting and excessive node counts before committing.
    let tight = TspLiveLimits {
        max_tree_depth: 2,
        max_tree_nodes: 2,
        ..TspLiveLimits::default()
    };
    let mut bounded = TspPatchReconciler::new(tight);
    let deep = vec![
        TspNode::new("a", "box")
            .with_child(TspNode::new("b", "box").with_child(TspNode::new("c", "text"))),
    ];
    assert!(matches!(
        bounded.reconcile(SurfaceRegion::Main, &deep),
        Err(TspLiveError::NodeDepthExceeded { depth: 3, limit: 2 })
    ));
    assert_eq!(bounded.snapshot(SurfaceRegion::Main).len(), 0);
}

#[test]
fn blob_transfer_verifies_nist_sha256_chunks_roundtrips_and_enforces_hard_caps() {
    // NIST FIPS 180-4 SHA-256 test vectors.
    assert_eq!(
        TspBlobTransfer::content_address(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        TspBlobTransfer::content_address(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        TspBlobTransfer::content_address(
            b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
        ),
        "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
    );

    let limits = TspLiveLimits {
        max_blob_bytes: 512,
        max_blob_chunk_bytes: 128,
        max_in_flight_blobs: 2,
        max_stored_blobs: 4,
        ..TspLiveLimits::default()
    };
    let mut sender = TspBlobTransfer::new(limits);
    let mut receiver = TspBlobTransfer::new(limits);

    let payload: Vec<u8> = (0..300_u16)
        .map(|num| u8::try_from(num % 251).expect("remainder fits in u8"))
        .collect();
    let blob_id = sender
        .register_blob("image/png\x1b[31m;evil", payload.clone())
        .expect("registers bounded blob");
    assert_eq!(
        sender.get_blob(&blob_id).expect("stored").mime,
        "image/pngevil"
    );

    let chunks = sender
        .encode_blob_chunks(&blob_id)
        .expect("splits blob into bounded base64 chunks");
    assert!(chunks.len() > 2);
    for chunk in &chunks {
        assert!(chunk.payload_base64.len() <= 128);
    }

    let mut assembled = None;
    for chunk in &chunks {
        assembled = receiver.receive_chunk(chunk).expect("receives chunk");
    }
    let completed = assembled.expect("final chunk completes blob");
    assert_eq!(completed.blob_id, blob_id);
    assert_eq!(completed.bytes, payload);
    assert_eq!(receiver.in_flight_count(), 0);

    // Oversized blob rejected immediately.
    assert!(matches!(
        sender.register_blob("image/png", vec![0_u8; 513]),
        Err(TspLiveError::BlobTooLarge {
            size: 513,
            limit: 512
        })
    ));

    // Corrupted payload of identical byte length fails SHA-256 check and cleans up in-flight state.
    let mut tampered = chunks;
    let first_b64_len = tampered[0].payload_base64.len();
    tampered[0].payload_base64 = "AAAA".repeat(first_b64_len / 4);
    let mut verifier = TspBlobTransfer::new(limits);
    let mut err = None;
    for chunk in &tampered {
        match verifier.receive_chunk(chunk) {
            Ok(_) => {}
            Err(failure) => {
                err = Some(failure);
                break;
            }
        }
    }
    assert!(matches!(err, Some(TspLiveError::BlobHashMismatch { .. })));
    assert_eq!(verifier.in_flight_count(), 0);

    // Oversized declared total_bytes rejected prior to any allocation.
    let oversized_chunk = TspBlobChunk {
        blob_id,
        mime: "image/png".to_owned(),
        chunk_index: 0,
        total_chunks: 1,
        total_bytes: 999_999,
        payload_base64: "AA==".to_owned(),
        is_final: true,
    };
    assert!(matches!(
        verifier.receive_chunk(&oversized_chunk),
        Err(TspLiveError::BlobTooLarge {
            size: 999_999,
            limit: 512
        })
    ));
}

#[test]
fn live_backend_roundtrips_chunked_apc_and_respects_credit_flow_control() {
    let limits = TspLiveLimits {
        max_apc_body_bytes: 320,
        max_frame_bytes: 16_384,
        ..TspLiveLimits::default()
    };
    let mut server = TspLiveBackend::new("surface-main", limits);
    let mut peer = TspLiveBackend::new("surface-main", limits);

    let _hello_apc = server.start_handshake().expect("hello query");
    let reply = encode_tsp_frame(&TspFrame::new(
        TspVerb::Hello,
        json!({ "r": "hello", "v": 1, "term": "tern", "apc": 320, "credits": 2 }),
    ))
    .expect("encode reply");
    let events = server.ingest_apc_chunk(&reply).expect("apply reply");
    assert!(matches!(
        events.as_slice(),
        [TspLiveInputEvent::HelloConfirmed(_)]
    ));

    // Large text node forces multi-chunk APC framing within 320-byte chunks, round-tripped cleanly.
    let large_node = TspNode::new("doc", "markdown").with_text("A".repeat(700));
    let apc_chunks = server
        .commit_region(SurfaceRegion::Main, &[large_node])
        .expect("commit region");
    assert!(apc_chunks.len() > 2);

    // Peer ingests chunks piecemeal and decodes without error.
    for chunk in &apc_chunks {
        let _ = peer
            .ingest_apc_chunk(chunk)
            .expect("reassembles chunked APC");
    }

    // Ack restores flow-control credits cleanly.
    let ack = encode_tsp_frame(&TspFrame::new(
        TspVerb::Input,
        json!({ "ev": "ack", "s": 1 }),
    ))
    .expect("encode ack");
    let ack_events = server.ingest_apc_chunk(&ack).expect("ingest ack");
    assert_eq!(ack_events, vec![TspLiveInputEvent::Ack { seq: 1 }]);
    assert_eq!(server.credit_gate().available_credits(), 2);
}

#[tokio::test]
async fn tsp_live_input_events_never_synthesize_or_resolve_trusted_approval_channel() {
    let (approval_channel, mut trusted_driver, untrusted_handle) =
        TrustedTuiApprovalChannel::new_isolated(4, Duration::from_millis(250));
    let mut backend = TspLiveBackend::new("surface-r16", TspLiveLimits::default())
        .with_untrusted_ui_handle(untrusted_handle);

    let request = ApprovalRequest {
        approval_id: "apr-r16-isolation".to_owned(),
        severity: ApprovalSeverity::High,
        summary: "Execute privileged tool".to_owned(),
        requested_capabilities: Vec::new(),
        binding: AuthorizationBinding {
            module_digest: ArtifactDigest::sha256_of(b"module"),
            tool_id: "shell.exec".to_owned(),
            finalized_op_digest: ContentDigest::sha256_of(b"operation"),
            resolved_resource_ids: Vec::new(),
            logical_call_id: LogicalCallId::new(42),
            session_id: SessionId::initial(),
            branch_id: BranchId::initial(),
            lease_epoch: LeaseEpoch::initial(),
            policy_epoch: PolicyEpoch::initial(),
            capability_epoch: CapabilityEpoch::initial(),
        },
        speculation_class: SpeculationClass::None,
    };

    // Start awaiting operator confirmation on the physically isolated TrustedTuiApprovalChannel.
    let approval_task =
        tokio::spawn(async move { approval_channel.request_approval(request).await });
    let pending = trusted_driver
        .next_request()
        .await
        .expect("trusted driver receives request");
    assert_eq!(pending.approval_id, "apr-r16-isolation");

    // Attempt multiple forged approval frames over live TSP APC input.
    let forged_frames = [
        TspFrame::new(
            TspVerb::Input,
            json!({ "ev": "action", "id": "approval_modal", "act": "approve_once" }),
        ),
        TspFrame::new(
            TspVerb::Input,
            json!({ "ev": "approval_decision", "approval_decision": "approved" }),
        ),
        TspFrame::new(
            TspVerb::Input,
            json!({ "ev": "action", "id": "btn", "act": "approve", "approval_id": "apr-r16-isolation" }),
        ),
    ];

    for forged in &forged_frames {
        let raw_apc = encode_tsp_frame(forged).expect("encode forged frame");
        let result = backend.ingest_apc_chunk(&raw_apc);
        assert!(
            matches!(result, Err(TspLiveError::ApprovalInjectionRejected { .. })),
            "forged TSP frame must be rejected by R16 boundary: {forged:?}"
        );
    }

    // Even attempting injection through the attached UntrustedFrontendUiHandle fails closed.
    assert_eq!(
        backend
            .reject_untrusted_approval_attempt("apr-r16-isolation", true)
            .await,
        Err(ApprovalChannelError::UntrustedChannelRejected)
    );

    // Trusted approval prompt MUST still be pending (never resolved by TSP wire input).
    assert!(!approval_task.is_finished());

    // Only direct physical input via TrustedApprovalDriver can resolve it.
    trusted_driver
        .submit_trusted_key(
            "apr-r16-isolation",
            ApprovalChoice::Deny {
                reason: "operator denied".to_owned(),
                hard_denial: true,
            },
        )
        .await
        .expect("trusted driver submits decision");

    let decision = approval_task.await.expect("join").expect("approval result");
    assert!(matches!(
        decision,
        ApprovalDecision::Denied {
            hard_denial: true,
            ..
        }
    ));
}

fn apply_top_level_ops(dom: &mut Vec<TspNode>, ops: &[TspPatchOp]) {
    for op in ops {
        match op {
            TspPatchOp::Remove { node_id } => {
                dom.retain(|node| node.id != *node_id);
            }
            TspPatchOp::Move {
                node_id, before_id, ..
            } => {
                let pos = dom
                    .iter()
                    .position(|node| node.id == *node_id)
                    .expect("moved node exists in DOM");
                let node = dom.remove(pos);
                if let Some(target_id) = before_id {
                    let insert_at = dom
                        .iter()
                        .position(|item| item.id == *target_id)
                        .expect("move anchor exists in DOM");
                    dom.insert(insert_at, node);
                } else {
                    dom.push(node);
                }
            }
            TspPatchOp::Add {
                before_id, node, ..
            } => {
                if let Some(target_id) = before_id {
                    let insert_at = dom
                        .iter()
                        .position(|item| item.id == *target_id)
                        .expect("add anchor exists in DOM");
                    dom.insert(insert_at, node.clone());
                } else {
                    dom.push(node.clone());
                }
            }
            TspPatchOp::SetProps { .. }
            | TspPatchOp::TextAppend { .. }
            | TspPatchOp::TextReplace { .. } => {}
        }
    }
}

#[test]
fn patch_reconciler_simultaneous_reorder_and_insert_yields_exact_dom_order_and_atomic_rollback() {
    let mut reconciler = TspPatchReconciler::new(TspLiveLimits::default());

    let start = vec![TspNode::new("A", "text"), TspNode::new("B", "text")];
    let _ = reconciler
        .reconcile(SurfaceRegion::Main, &start)
        .expect("initial");

    // Reorder + insert: [A, B] -> [B, X, A]
    let step1 = vec![
        TspNode::new("B", "text"),
        TspNode::new("X", "text"),
        TspNode::new("A", "text"),
    ];
    let batch1 = reconciler
        .reconcile(SurfaceRegion::Main, &step1)
        .expect("reconcile [B, X, A]");
    let mut dom = start;
    apply_top_level_ops(&mut dom, &batch1.ops);
    let ids1: Vec<&str> = dom.iter().map(|node| node.id.as_str()).collect();
    assert_eq!(ids1, vec!["B", "X", "A"]);

    // Simultaneous remove + reorder + multiple inserts: [B, X, A] -> [P, A, Q, B, R]
    let step2 = vec![
        TspNode::new("P", "text"),
        TspNode::new("A", "text"),
        TspNode::new("Q", "text"),
        TspNode::new("B", "text"),
        TspNode::new("R", "text"),
    ];
    let batch2 = reconciler
        .reconcile(SurfaceRegion::Main, &step2)
        .expect("reconcile [P, A, Q, B, R]");
    apply_top_level_ops(&mut dom, &batch2.ops);
    let ids2: Vec<&str> = dom.iter().map(|node| node.id.as_str()).collect();
    assert_eq!(ids2, vec!["P", "A", "Q", "B", "R"]);

    // Atomic rollback on FrameLimitExceeded in TspLiveBackend::commit_region.
    let tiny_limits = TspLiveLimits {
        max_apc_body_bytes: 256,
        max_frame_bytes: 300,
        ..TspLiveLimits::default()
    };
    let mut backend = TspLiveBackend::new("atomic-surface", tiny_limits);
    let small = vec![TspNode::new("keep", "text").with_text("ok")];
    let _ = backend
        .commit_region(SurfaceRegion::Main, &small)
        .expect("small commit succeeds");
    let oversized = vec![TspNode::new("huge", "text").with_text("Z".repeat(500))];
    assert!(matches!(
        backend.commit_region(SurfaceRegion::Main, &oversized),
        Err(TspLiveError::FrameLimitExceeded { .. })
    ));
    let retained: Vec<&str> = backend
        .reconciler()
        .snapshot(SurfaceRegion::Main)
        .iter()
        .map(|node| node.id.as_str())
        .collect();
    assert_eq!(retained, vec!["keep"]);
}

#[test]
fn credit_gated_frames_drain_after_ack_and_credits_and_hello_preserves_trailing_partial_frame() {
    let mut backend = TspLiveBackend::new("flow-surface", TspLiveLimits::default());

    // Combine hello reply + FIRST HALF of a resize frame in a single stream chunk.
    let hello_apc = encode_tsp_frame(&TspFrame::new(
        TspVerb::Hello,
        json!({ "r": "hello", "v": 1, "term": "tern", "apc": 4_096, "credits": 1 }),
    ))
    .expect("encode hello");
    let resize_apc = encode_tsp_frame(&TspFrame::new(
        TspVerb::Input,
        json!({ "ev": "resize", "cols": 132 }),
    ))
    .expect("encode resize");
    let split_at = resize_apc.len() / 2;
    let (resize_head, resize_tail) = resize_apc.split_at(split_at);
    let combined_first = format!("{hello_apc}{resize_head}");

    let first_events = backend
        .ingest_apc_chunk(&combined_first)
        .expect("hello parses without dropping trailing partial resize");
    assert!(matches!(
        first_events.as_slice(),
        [TspLiveInputEvent::HelloConfirmed(_)]
    ));
    let second_events = backend
        .ingest_apc_chunk(resize_tail)
        .expect("trailing partial resize completes intact");
    assert_eq!(
        second_events,
        vec![TspLiveInputEvent::Resize {
            cols: 132,
            dark: None,
            reduce_motion: None,
        }]
    );

    // With credits = 1, commit 3 updates: 1st sends immediately, 2nd & 3rd queue in CreditGate.
    let sent1 = backend
        .commit_region(
            SurfaceRegion::Main,
            &[TspNode::new("n1", "text").with_text("one")],
        )
        .expect("commit 1");
    assert_eq!(sent1.len(), 1);
    let sent2 = backend
        .commit_region(
            SurfaceRegion::Main,
            &[TspNode::new("n1", "text").with_text("one two")],
        )
        .expect("commit 2 queued");
    assert_eq!(sent2.len(), 0);
    let sent3 = backend
        .commit_region(
            SurfaceRegion::Main,
            &[TspNode::new("n1", "text").with_text("one two three")],
        )
        .expect("commit 3 queued");
    assert_eq!(sent3.len(), 0);
    assert_eq!(backend.credit_gate().pending_len(), 2);

    // Ack seq 1 releases frame 2 into ready_to_send; drain_ready_apc() MUST deliver it!
    let ack1 = encode_tsp_frame(&TspFrame::new(
        TspVerb::Input,
        json!({ "ev": "ack", "s": 1 }),
    ))
    .expect("encode ack 1");
    let _ = backend.ingest_apc_chunk(&ack1).expect("ingest ack 1");
    let drained2 = backend.drain_ready_apc().expect("drain frame 2");
    assert_eq!(drained2.len(), 1);
    assert!(drained2[0].contains(" two"));

    // Explicit Credits grant releases frame 3 into ready_to_send; drain_ready_apc() delivers it!
    let grant = encode_tsp_frame(&TspFrame::new(TspVerb::Credits, json!({ "grant": 1 })))
        .expect("encode credits");
    let _ = backend.ingest_apc_chunk(&grant).expect("ingest credits");
    let drained3 = backend.drain_ready_apc().expect("drain frame 3");
    assert_eq!(drained3.len(), 1);
    assert!(drained3[0].contains(" three"));
    assert_eq!(backend.credit_gate().pending_len(), 0);
}

#[test]
fn chunked_apc_verb_mismatch_approval_id_key_and_invalid_blob_chunks_are_rejected() {
    let mut backend = TspLiveBackend::new("strict-surface", TspLiveLimits::default());

    // 1. Unknown verb on chunked APC fails immediately.
    let unknown_chunk = "\x1b_tsp;bogus;c=9;m=1;{\"x\":1}\x1b\\";
    assert!(matches!(
        backend.ingest_apc_chunk(unknown_chunk),
        Err(TspLiveError::Codec(_))
    ));

    // 2. Verb mismatch across chunks for the same group ID fails closed.
    let chunk_a = "\x1b_tsp;patch;c=42;m=1;{\"payload\":\x1b\\";
    let chunk_b = "\x1b_tsp;frame;c=42;{\"ok\":true}}\x1b\\";
    assert_eq!(
        backend
            .ingest_apc_chunk(chunk_a)
            .expect("first chunk")
            .len(),
        0
    );
    assert!(matches!(
        backend.ingest_apc_chunk(chunk_b),
        Err(TspLiveError::Codec(_))
    ));

    // 3. R16 rejects any `approval_id` / `*approval*` key even when `act` is `"allow"`.
    let sneaky_approval = encode_tsp_frame(&TspFrame::new(
        TspVerb::Input,
        json!({ "ev": "action", "id": "btn", "act": "allow", "approval_id": "apr-1" }),
    ))
    .expect("encode sneaky approval");
    assert!(matches!(
        backend.ingest_apc_chunk(&sneaky_approval),
        Err(TspLiveError::ApprovalInjectionRejected { .. })
    ));

    // 4. Blob transfer rejects unbounded total_chunks, empty non-final chunks, and missing is_final.
    let mut blobs = TspBlobTransfer::new(TspLiveLimits::default());
    let valid_hash = TspBlobTransfer::content_address(b"hello");

    let unbounded_chunks = TspBlobChunk {
        blob_id: valid_hash.clone(),
        mime: "application/octet-stream".to_owned(),
        chunk_index: 0,
        total_chunks: u32::MAX,
        total_bytes: 5,
        payload_base64: String::new(),
        is_final: false,
    };
    assert!(matches!(
        blobs.receive_chunk(&unbounded_chunks),
        Err(TspLiveError::DuplicateOrOutOfOrderChunk { .. })
    ));

    let empty_non_final = TspBlobChunk {
        blob_id: valid_hash.clone(),
        mime: "application/octet-stream".to_owned(),
        chunk_index: 0,
        total_chunks: 2,
        total_bytes: 5,
        payload_base64: String::new(),
        is_final: false,
    };
    assert!(matches!(
        blobs.receive_chunk(&empty_non_final),
        Err(TspLiveError::InvalidBlobPayload(_))
    ));

    let missing_is_final = TspBlobChunk {
        blob_id: valid_hash,
        mime: "application/octet-stream".to_owned(),
        chunk_index: 0,
        total_chunks: 1,
        total_bytes: 5,
        payload_base64: "aGVsbG8=".to_owned(),
        is_final: false,
    };
    assert!(matches!(
        blobs.receive_chunk(&missing_is_final),
        Err(TspLiveError::InvalidBlobPayload(_))
    ));
}

#[test]
fn ordered_updates_and_large_blob_deliver_without_eviction_and_reject_queue_overflow_atomically() {
    // 1. 80 sequential dependent incremental updates with credits=1 never evict early frames.
    let mut server = TspLiveBackend::new("ordered-updates", TspLiveLimits::default());
    let hello = encode_tsp_frame(&TspFrame::new(
        TspVerb::Hello,
        json!({ "r": "hello", "v": 1, "term": "tern", "apc": 65_536, "credits": 1 }),
    ))
    .expect("encode hello");
    let _ = server.ingest_apc_chunk(&hello).expect("apply hello");

    let mut expected_text = String::from("v0");
    let emitted_apc = server
        .commit_region(
            SurfaceRegion::Main,
            &[TspNode::new("log", "text").with_text(expected_text.clone())],
        )
        .expect("initial commit");
    assert_eq!(emitted_apc.len(), 1);

    for step in 1..80_u32 {
        write!(expected_text, ";{step}").expect("format step");
        let queued = server
            .commit_region(
                SurfaceRegion::Main,
                &[TspNode::new("log", "text").with_text(expected_text.clone())],
            )
            .expect("ordered update queues without eviction");
        assert_eq!(queued.len(), 0);
    }
    assert_eq!(server.credit_gate().pending_len(), 79);
    assert_eq!(server.credit_gate().dropped_frames(), 0);

    // Drain every frame in sequence via acks and replay ops onto a reconstructed peer text node.
    let mut reconstructed = String::new();
    let mut expected_seq = 1_u64;
    let mut batch = emitted_apc;
    while !batch.is_empty() {
        for raw_apc in &batch {
            let frame = decode_tsp_frame_with_limit(raw_apc, 65_536).expect("decode emitted patch");
            assert_eq!(frame.seq, Some(expected_seq));
            let ops: Vec<TspPatchOp> =
                serde_json::from_value(frame.body["ops"].clone()).expect("deserialize patch ops");
            for op in ops {
                match op {
                    TspPatchOp::Add { node, .. } => {
                        reconstructed = node.text.unwrap_or_default();
                    }
                    TspPatchOp::TextAppend { suffix, .. } => {
                        reconstructed.push_str(&suffix);
                    }
                    TspPatchOp::TextReplace { text, .. } => {
                        reconstructed = text.unwrap_or_default();
                    }
                    _ => {}
                }
            }
            let ack = encode_tsp_frame(&TspFrame::new(
                TspVerb::Input,
                json!({ "ev": "ack", "s": expected_seq }),
            ))
            .expect("encode ack");
            let _ = server.ingest_apc_chunk(&ack).expect("ingest ack");
            expected_seq = expected_seq.saturating_add(1);
        }
        batch = server.drain_ready_apc().expect("drain next frame");
    }
    assert_eq!(expected_seq, 81);
    assert_eq!(reconstructed, expected_text);
    assert_eq!(server.credit_gate().pending_len(), 0);
    assert_eq!(server.credit_gate().dropped_frames(), 0);

    // 2. Valid ~1.6 MiB blob (>64 chunks) transfers completely with zero evicted chunks.
    let mut blob_server = TspLiveBackend::new("large-blob", TspLiveLimits::default());
    let mut blob_peer = TspLiveBackend::new("large-blob", TspLiveLimits::default());
    let blob_payload: Vec<u8> = (0..1_650_000_usize)
        .map(|idx| u8::try_from((idx * 31 + 7) % 251).expect("fits u8"))
        .collect();
    let blob_id = blob_server
        .blobs_mut()
        .register_blob("application/octet-stream", blob_payload.clone())
        .expect("register ~1.6 MiB blob");
    let blob_node = TspNode::new("img-large", "image").with_prop("blob", json!(blob_id));
    let mut wire_batch = blob_server
        .commit_region(SurfaceRegion::Main, &[blob_node])
        .expect("commit ~1.6 MiB blob succeeds without eviction");
    // 1,650,000 / 24,576 = 68 blob chunks + 1 patch = 69 total frames (2 immediate + 67 pending).
    assert_eq!(wire_batch.len(), 2);
    assert_eq!(blob_server.credit_gate().pending_len(), 67);
    assert_eq!(blob_server.credit_gate().dropped_frames(), 0);

    let mut blob_received_event = None;
    let mut delivered_frames = 0_u64;
    let mut patch_seen_after_blob = false;
    while !wire_batch.is_empty() {
        for raw_apc in &wire_batch {
            let decoded = decode_tsp_frame_with_limit(raw_apc, 65_536).expect("decode wire frame");
            delivered_frames = delivered_frames.saturating_add(1);
            assert_eq!(decoded.seq, Some(delivered_frames));
            if decoded.verb == TspVerb::Patch {
                assert!(
                    blob_received_event.is_some(),
                    "patch referencing blob must arrive only after all blob chunks complete"
                );
                patch_seen_after_blob = true;
            }
            let events = blob_peer
                .ingest_apc_chunk(raw_apc)
                .expect("peer ingests ordered frame");
            for event in events {
                if matches!(event, TspLiveInputEvent::BlobReceived { .. }) {
                    blob_received_event = Some(event);
                }
            }
            let ack = encode_tsp_frame(&TspFrame::new(
                TspVerb::Input,
                json!({ "ev": "ack", "s": delivered_frames }),
            ))
            .expect("encode ack");
            let _ = blob_server.ingest_apc_chunk(&ack).expect("server ack");
        }
        wire_batch = blob_server.drain_ready_apc().expect("drain blob frames");
    }
    assert_eq!(delivered_frames, 69);
    assert!(patch_seen_after_blob);
    assert_eq!(
        blob_received_event,
        Some(TspLiveInputEvent::BlobReceived {
            blob_id: blob_id.clone(),
            byte_len: 1_650_000,
        })
    );
    assert_eq!(
        blob_peer
            .blobs()
            .get_blob(&blob_id)
            .expect("peer stored verified blob")
            .bytes,
        blob_payload
    );
    assert_eq!(blob_server.credit_gate().dropped_frames(), 0);

    // 3. Queue overflow fails closed atomically with OutboundQueueFull (zero eviction, clean retry).
    let mut bounded =
        TspLiveBackend::new("bounded-queue", TspLiveLimits::default()).with_max_pending_frames(3);
    let _ = bounded.ingest_apc_chunk(&hello).expect("credits=1 hello");

    let first = bounded
        .commit_region(
            SurfaceRegion::Main,
            &[TspNode::new("n", "text").with_text("1")],
        )
        .expect("frame 1 immediate");
    assert_eq!(first.len(), 1);
    for label in ["12", "123", "1234"] {
        let res = bounded
            .commit_region(
                SurfaceRegion::Main,
                &[TspNode::new("n", "text").with_text(label)],
            )
            .expect("frames 2..=4 queue");
        assert_eq!(res.len(), 0);
    }
    assert_eq!(bounded.credit_gate().pending_len(), 3);
    assert_eq!(bounded.credit_gate().dropped_frames(), 0);

    let extra_blob = bounded
        .blobs_mut()
        .register_blob("text/plain", b"overflow-blob".to_vec())
        .expect("register small blob");
    let commit_5 = vec![
        TspNode::new("n", "text")
            .with_text("12345")
            .with_prop("blob", json!(extra_blob)),
    ];
    let overflow_err = bounded
        .commit_region(SurfaceRegion::Main, &commit_5)
        .expect_err("overflow commit must fail closed");
    assert_eq!(
        overflow_err,
        TspLiveError::OutboundQueueFull {
            queued: 3,
            incoming: 2,
            limit: 3,
        }
    );
    assert_eq!(bounded.credit_gate().pending_len(), 3);
    assert_eq!(bounded.credit_gate().dropped_frames(), 0);
    assert_eq!(
        bounded.reconciler().snapshot(SurfaceRegion::Main)[0]
            .text
            .as_deref(),
        Some("1234")
    );

    // Freeing only 1 slot still rejects the 2-frame commit atomically without partial queueing.
    let ack1 = encode_tsp_frame(&TspFrame::new(
        TspVerb::Input,
        json!({ "ev": "ack", "s": 1 }),
    ))
    .expect("ack 1");
    let _ = bounded.ingest_apc_chunk(&ack1).expect("ingest ack 1");
    let drained_2 = bounded.drain_ready_apc().expect("drain frame 2");
    assert_eq!(drained_2.len(), 1);
    assert!(drained_2[0].contains("\"suffix\":\"2\""));
    assert_eq!(bounded.credit_gate().pending_len(), 2);

    assert_eq!(
        bounded.commit_region(SurfaceRegion::Main, &commit_5),
        Err(TspLiveError::OutboundQueueFull {
            queued: 2,
            incoming: 2,
            limit: 3,
        })
    );
    assert_eq!(bounded.credit_gate().pending_len(), 2);
    assert_eq!(
        bounded.reconciler().snapshot(SurfaceRegion::Main)[0]
            .text
            .as_deref(),
        Some("1234")
    );

    // Freeing a second slot makes room for both blob chunk + patch; retry emits both cleanly.
    let ack2 = encode_tsp_frame(&TspFrame::new(
        TspVerb::Input,
        json!({ "ev": "ack", "s": 2 }),
    ))
    .expect("ack 2");
    let _ = bounded.ingest_apc_chunk(&ack2).expect("ingest ack 2");
    let drained_3 = bounded.drain_ready_apc().expect("drain frame 3");
    assert_eq!(drained_3.len(), 1);
    assert!(drained_3[0].contains("\"suffix\":\"3\""));
    assert_eq!(bounded.credit_gate().pending_len(), 1);

    let queued_5 = bounded
        .commit_region(SurfaceRegion::Main, &commit_5)
        .expect("retry succeeds once 2 slots are free");
    assert_eq!(queued_5.len(), 0);
    assert_eq!(bounded.credit_gate().pending_len(), 3);
    assert_eq!(bounded.credit_gate().dropped_frames(), 0);

    let mut remaining_frames = Vec::new();
    for seq in 3..=6_u64 {
        let ack = encode_tsp_frame(&TspFrame::new(
            TspVerb::Input,
            json!({ "ev": "ack", "s": seq }),
        ))
        .expect("ack");
        let _ = bounded.ingest_apc_chunk(&ack).expect("ingest ack");
        remaining_frames.extend(bounded.drain_ready_apc().expect("drain remaining"));
    }
    assert_eq!(remaining_frames.len(), 3);
    assert!(remaining_frames[0].contains("\"suffix\":\"4\""));
    assert!(remaining_frames[1].contains(&extra_blob));
    assert!(remaining_frames[2].contains("\"suffix\":\"5\""));
}

#[test]
fn small_negotiated_apc_limit_fails_atomically_before_committing_reconciler_credits_or_blobs() {
    let mut server = TspLiveBackend::new("small-apc-surface", TspLiveLimits::default());
    let small_hello = encode_tsp_frame(&TspFrame::new(
        TspVerb::Hello,
        json!({ "r": "hello", "v": 1, "term": "tern", "apc": 256, "credits": 2 }),
    ))
    .expect("encode small apc hello");
    let _ = server
        .ingest_apc_chunk(&small_hello)
        .expect("apply small apc hello");
    assert_eq!(server.handshake().effective_apc_limit(), 256);

    // Baseline valid commit consumes 1 of 2 credits (seq = 1).
    let base = vec![TspNode::new("base", "text").with_text("initial")];
    let first = server
        .commit_region(SurfaceRegion::Main, &base)
        .expect("baseline commit succeeds");
    assert_eq!(first.len(), 1);
    assert_eq!(server.credit_gate().available_credits(), 1);
    assert_eq!(server.credit_gate().in_flight(), 1);
    assert_eq!(server.credit_gate().next_seq(), 2);

    // Register a blob and build a 60 KiB patch (<= 1 MiB max_frame_bytes, but > 256 chunks at apc=256).
    let blob_id = server
        .blobs_mut()
        .register_blob("text/plain", b"atomic-blob-payload".to_vec())
        .expect("register blob");
    let oversized_for_small_apc = vec![
        TspNode::new("base", "text").with_text("initial"),
        TspNode::new("huge", "markdown")
            .with_text("X".repeat(60_000))
            .with_prop("blob", json!(blob_id)),
    ];

    // Failure with available credit must leave reconciler, credits, queue, seq, and blobs untouched.
    assert!(matches!(
        server.commit_region(SurfaceRegion::Main, &oversized_for_small_apc),
        Err(TspLiveError::FrameLimitExceeded { .. })
    ));
    assert_eq!(server.reconciler().snapshot(SurfaceRegion::Main).len(), 1);
    assert_eq!(
        server.reconciler().snapshot(SurfaceRegion::Main)[0].id,
        "base"
    );
    assert_eq!(server.credit_gate().available_credits(), 1);
    assert_eq!(server.credit_gate().in_flight(), 1);
    assert_eq!(server.credit_gate().pending_len(), 0);
    assert_eq!(server.credit_gate().next_seq(), 2);

    // Immediate retry under the same small APC limit MUST fail again (not silently emit nothing).
    assert!(matches!(
        server.commit_region(SurfaceRegion::Main, &oversized_for_small_apc),
        Err(TspLiveError::FrameLimitExceeded { .. })
    ));

    // Exhaust the 2nd credit so the next commit would queue; unrepresentable frame must STILL fail
    // atomically at commit time instead of advancing reconciler and failing later during drain.
    let step2 = vec![TspNode::new("base", "text").with_text("initial-step2")];
    let second = server
        .commit_region(SurfaceRegion::Main, &step2)
        .expect("small step2 commit uses second credit");
    assert_eq!(second.len(), 1);
    assert_eq!(server.credit_gate().available_credits(), 0);
    assert_eq!(server.credit_gate().in_flight(), 2);
    assert_eq!(server.credit_gate().next_seq(), 3);

    let oversized_after_step2 = vec![
        TspNode::new("base", "text").with_text("initial-step2"),
        TspNode::new("huge", "markdown")
            .with_text("X".repeat(60_000))
            .with_prop("blob", json!(blob_id)),
    ];
    assert!(matches!(
        server.commit_region(SurfaceRegion::Main, &oversized_after_step2),
        Err(TspLiveError::FrameLimitExceeded { .. })
    ));
    assert_eq!(server.reconciler().snapshot(SurfaceRegion::Main).len(), 1);
    assert_eq!(server.credit_gate().pending_len(), 0);
    assert_eq!(server.credit_gate().next_seq(), 3);

    // Raise negotiated APC limit and ack in-flight frames; retrying the exact same commit must now
    // emit BOTH the un-uploaded blob chunk AND the chunked patch cleanly.
    let ack2 = encode_tsp_frame(&TspFrame::new(
        TspVerb::Input,
        json!({ "ev": "ack", "s": 2 }),
    ))
    .expect("ack 2");
    let _ = server.ingest_apc_chunk(&ack2).expect("ingest ack 2");
    let larger_hello = encode_tsp_frame(&TspFrame::new(
        TspVerb::Hello,
        json!({ "r": "hello", "v": 1, "term": "tern", "apc": 4_096, "credits": 2 }),
    ))
    .expect("encode larger apc hello");
    let _ = server
        .ingest_apc_chunk(&larger_hello)
        .expect("apply larger apc hello");

    let retried_apc = server
        .commit_region(SurfaceRegion::Main, &oversized_after_step2)
        .expect("retry succeeds after APC limit increases");
    assert!(retried_apc.len() > 2);

    let mut peer = TspLiveBackend::new("small-apc-surface", TspLiveLimits::default());
    let mut saw_blob = false;
    for chunk in &retried_apc {
        let events = peer
            .ingest_apc_chunk(chunk)
            .expect("peer decodes retried chunked APC");
        if events.contains(&TspLiveInputEvent::BlobReceived {
            blob_id: blob_id.clone(),
            byte_len: b"atomic-blob-payload".len(),
        }) {
            saw_blob = true;
        }
    }
    assert!(saw_blob, "retry must upload previously uncommitted blob");
    assert_eq!(server.reconciler().snapshot(SurfaceRegion::Main).len(), 2);
}

#[test]
fn outbound_blob_chunking_enforces_max_chunks_ceiling_before_allocating() {
    // max_blob_chunk_bytes = 64 -> raw_chunk_cap = (64 / 4) * 3 = 48 raw bytes per chunk.
    let limits = TspLiveLimits {
        max_blob_bytes: 512 * 1024,
        max_blob_chunk_bytes: 64,
        ..TspLiveLimits::default()
    };
    let max_chunks_usize = usize::try_from(MAX_CHUNKS_PER_BLOB).expect("fits usize");
    let exact_ceiling_bytes = 48 * max_chunks_usize;

    let mut sender = TspBlobTransfer::new(limits);
    let exact_id = sender
        .register_blob(
            "application/octet-stream",
            vec![0x5a_u8; exact_ceiling_bytes],
        )
        .expect("registers blob at exact MAX_CHUNKS_PER_BLOB boundary");
    let exact_chunks = sender
        .encode_blob_chunks(&exact_id)
        .expect("exact 4096-chunk blob encodes");
    assert_eq!(exact_chunks.len(), max_chunks_usize);
    assert_eq!(exact_chunks[0].total_chunks, MAX_CHUNKS_PER_BLOB);
    assert!(exact_chunks[max_chunks_usize - 1].is_final);

    // One additional byte crosses MAX_CHUNKS_PER_BLOB (4,097 chunks) and must be rejected outbound.
    let too_many_id = sender
        .register_blob(
            "application/octet-stream",
            vec![0x5a_u8; exact_ceiling_bytes + 1],
        )
        .expect("registers blob within max_blob_bytes");
    assert_eq!(
        sender.encode_blob_chunks(&too_many_id),
        Err(TspLiveError::BlobChunkCountExceeded {
            count: max_chunks_usize + 1,
            limit: MAX_CHUNKS_PER_BLOB,
        })
    );
    assert_eq!(
        sender.encode_blob_frames("surface-blob", &too_many_id),
        Err(TspLiveError::BlobChunkCountExceeded {
            count: max_chunks_usize + 1,
            limit: MAX_CHUNKS_PER_BLOB,
        })
    );

    // Rejecting outbound chunk ceiling inside TspLiveBackend::commit_region is also atomic.
    let mut backend = TspLiveBackend::new("blob-ceiling", limits);
    let backend_blob_id = backend
        .blobs_mut()
        .register_blob(
            "application/octet-stream",
            vec![0x7c_u8; exact_ceiling_bytes + 1],
        )
        .expect("register blob in backend");
    let node = TspNode::new("oversplit", "image").with_prop("blob", json!(backend_blob_id));
    assert_eq!(
        backend.commit_region(SurfaceRegion::Main, &[node]),
        Err(TspLiveError::BlobChunkCountExceeded {
            count: max_chunks_usize + 1,
            limit: MAX_CHUNKS_PER_BLOB,
        })
    );
    assert_eq!(backend.reconciler().snapshot(SurfaceRegion::Main).len(), 0);
    assert_eq!(backend.credit_gate().in_flight(), 0);
    assert_eq!(backend.credit_gate().pending_len(), 0);
}
