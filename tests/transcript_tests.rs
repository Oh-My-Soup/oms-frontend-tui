//! What the transcript shows of tool calls and messages, and where it scrolls.

use oms_contracts::{
    BlobRef, ContentBlock, ContentDigest, EffectLifecycleState, EngineEvent, LogicalCallId,
    ProviderFinishReason, RunId, SessionId, ToolArtifact, ToolOutcome, ToolOutput,
    ToolProgressUpdate, ToolResultBlock, TurnId,
};
use oms_frontend_tui::{
    NoticeLevel, TranscriptEntry, TuiAppState, buffer_to_string, render_oh_my_soup_to_test_buffer,
};
use serde_json::json;

fn new_state() -> TuiAppState {
    let mut state = TuiAppState::oh_my_soup();
    state.chrome.show_welcome = false;
    state
}

fn screen(state: &TuiAppState, width: u16, height: u16) -> String {
    buffer_to_string(&render_oh_my_soup_to_test_buffer(state, width, height))
}

fn tool_status(state: &mut TuiAppState, status: EffectLifecycleState) {
    state.apply_event(&EngineEvent::ToolCallStatus {
        session_id: SessionId::initial(),
        turn_id: TurnId::initial(),
        logical_call_id: LogicalCallId::new(1),
        tool_name: "shell".to_owned(),
        state: status,
    });
}

fn finish_tool(state: &mut TuiAppState, outcome: ToolOutcome) {
    state.apply_event(&EngineEvent::ToolCallFinished {
        session_id: SessionId::initial(),
        turn_id: TurnId::initial(),
        result: ToolResultBlock {
            logical_call_id: LogicalCallId::new(1),
            provider_call_id: None,
            provider_item_id: None,
            tool_name: "shell".to_owned(),
            outcome,
        },
    });
}

fn completed(text: &str, details_json: serde_json::Value) -> ToolOutcome {
    ToolOutcome::Completed {
        output: ToolOutput {
            content_blocks: vec![ContentBlock::Text {
                text: text.to_owned(),
            }],
            details_json,
            is_error: false,
            artifacts: vec![],
        },
    }
}

fn assistant_text(state: &mut TuiAppState, turn: u64, text: &str) {
    state.apply_event(&EngineEvent::AssistantTextDelta {
        session_id: SessionId::initial(),
        turn_id: TurnId::new(turn),
        delta: text.to_owned(),
    });
}

#[test]
fn only_a_finished_call_looks_finished() {
    for (status, glyph, label) in [
        (EffectLifecycleState::Proposed, "⣾", "running"),
        (EffectLifecycleState::Prepared, "⣾", "running"),
        (EffectLifecycleState::Authorized, "⣾", "running"),
        (EffectLifecycleState::DispatchCommitted, "⣾", "running"),
        (EffectLifecycleState::Dispatched, "⣾", "running"),
        (EffectLifecycleState::Completed, "✔", "completed"),
        (EffectLifecycleState::Recorded, "✔", "completed"),
        (EffectLifecycleState::Failed, "✘", "failed"),
        (EffectLifecycleState::Denied, "✘", "denied"),
        (EffectLifecycleState::OutcomeUnknown, "✘", "outcome unknown"),
        (EffectLifecycleState::Cancelled, "⚠", "cancelled"),
    ] {
        let mut state = new_state();
        state.chrome.now_ms = 0;
        tool_status(&mut state, status);
        let snap = screen(&state, 80, 12);
        assert!(
            snap.contains(&format!("{glyph} shell {label} ")),
            "{status:?}:\n{snap}"
        );
    }
}

#[test]
fn a_reason_that_is_too_long_for_the_title_is_shown_below_it() {
    let words: Vec<String> = (0..30).map(|index| format!("word{index:02}")).collect();
    for message in [words.join(" "), words.join("\n")] {
        let mut state = new_state();
        finish_tool(
            &mut state,
            ToolOutcome::Failed {
                error_code: "E_LONG".to_owned(),
                message,
                retryable: false,
            },
        );
        let snap = screen(&state, 60, 50);
        assert!(snap.contains("✘ shell"), "{snap}");
        assert!(snap.contains("failed [E_LONG]"), "{snap}");
        state.toggle_expanded();
        let snap = screen(&state, 60, 50);
        for word in &words {
            assert!(snap.contains(word), "{word}:\n{snap}");
        }
    }
}

#[test]
fn a_long_tool_name_is_cut_and_not_left_out() {
    let mut state = new_state();
    state.apply_event(&EngineEvent::ToolCallStatus {
        session_id: SessionId::initial(),
        turn_id: TurnId::initial(),
        logical_call_id: LogicalCallId::new(1),
        tool_name: "mcp__a_server_with_a_long_name__tool".to_owned(),
        state: EffectLifecycleState::Dispatched,
    });
    let snap = screen(&state, 30, 12);
    assert!(snap.contains("mcp__a_server"), "{snap}");
}

#[test]
fn tabs_and_line_breaks_keep_text_apart() {
    let mut state = new_state();
    state.push_user_message("a\tb");
    assistant_text(&mut state, 1, "x\ty\n```go\n\tfmt.Println()\n```");
    finish_tool(
        &mut state,
        completed("1\t2", json!({ "diff": "first\nsecond" })),
    );
    let snap = screen(&state, 60, 40);
    for expected in ["a    b", "x    y", "│     fmt.Println()", "1    2"] {
        assert!(snap.contains(expected), "{expected}:\n{snap}");
    }
    assert!(snap.contains("│ diff: first "), "{snap}");
    assert!(snap.contains("│ second "), "{snap}");
}

#[test]
fn the_border_of_a_card_stays_straight() {
    let mut state = new_state();
    // Lam and alef are drawn in two cells, although they join into one letter.
    finish_tool(
        &mut state,
        completed("لا\nسلام\n\ttab\n文字\ne\u{301}\n👨‍👩‍👧‍👦", json!({})),
    );
    let buffer = render_oh_my_soup_to_test_buffer(&state, 40, 20);
    let mut rows = 0;
    for y in 0..20 {
        let cell = |x| buffer.cell((x, y)).unwrap().symbol();
        if cell(0) == "│" {
            rows += 1;
            assert_eq!(cell(39), "│", "row {y}:\n{}", buffer_to_string(&buffer));
        }
    }
    assert_eq!(rows, 6);
}

#[test]
fn unchanged_entries_are_rendered_once_also_while_a_turn_runs() {
    let mut state = new_state();
    state.push_user_message("question");
    assistant_text(&mut state, 1, "first round");
    tool_status(&mut state, EffectLifecycleState::Completed);
    assistant_text(&mut state, 2, "second round");
    for _ in 0..3 {
        screen(&state, 80, 24);
    }
    assert_eq!(state.render_cache_stats(), (8, 4));

    assistant_text(&mut state, 2, " goes on");
    let snap = screen(&state, 80, 24);
    assert!(snap.contains("second round goes on"), "{snap}");
    assert_eq!(state.render_cache_stats(), (11, 5));
}

#[test]
fn every_scroll_position_shows_the_same_rows_in_order() {
    let mut state = new_state();
    state.chrome.show_welcome = true;
    for index in 0..10 {
        state.push_user_message(format!("message {index}"));
        assistant_text(&mut state, index, &format!("answer {index}\n\nend"));
    }
    state.push_assistant_thinking(TurnId::new(9), "a thought", 3);
    tool_status(&mut state, EffectLifecycleState::Dispatched);

    let all = screen(&state, 60, 200);
    let all: Vec<&str> = all.lines().collect();
    let height = 20;
    screen(&state, 60, height);
    let max_scroll = state.last_max_scroll().unwrap();
    for offset in 0..=max_scroll {
        state.scroll_offset = offset;
        let snap = screen(&state, 60, height);
        let first = max_scroll - offset;
        // The last rows of the screen belong to the composer.
        for (index, line) in snap.lines().take(usize::from(height) - 4).enumerate() {
            assert_eq!(line, all[first + index], "offset {offset}, row {index}");
        }
    }
}

#[test]
fn the_end_of_a_run_completes_the_answers_of_all_its_rounds() {
    let ended = [
        EngineEvent::TurnCompleted {
            session_id: SessionId::initial(),
            run_id: RunId::initial(),
            turn_id: TurnId::new(2),
            finish_reason: ProviderFinishReason::Stop,
        },
        EngineEvent::TurnFailed {
            session_id: SessionId::initial(),
            run_id: RunId::initial(),
            turn_id: TurnId::new(2),
            code: "E".to_owned(),
            message: "failed".to_owned(),
        },
    ];
    for (event, reason) in ended.iter().zip([Some(ProviderFinishReason::Stop), None]) {
        let mut state = new_state();
        assistant_text(&mut state, 1, "first round");
        tool_status(&mut state, EffectLifecycleState::Completed);
        assistant_text(&mut state, 2, "second round");
        state.apply_event(event);
        let ends: Vec<_> = state
            .transcript
            .iter()
            .filter_map(|entry| match entry {
                TranscriptEntry::Assistant {
                    completed,
                    finish_reason,
                    ..
                } => Some((*completed, *finish_reason)),
                _ => None,
            })
            .collect();
        assert_eq!(ends, [(true, None), (true, reason)]);
    }
}

#[test]
fn text_that_somebody_reads_stays_while_the_turn_goes_on() {
    let mut state = new_state();
    for index in 0..20 {
        state.push_user_message(format!("message {index}"));
    }
    screen(&state, 60, 20);
    state.scroll_up(12);
    let transcript = |state: &TuiAppState| -> Vec<String> {
        let snap = screen(state, 60, 20);
        snap.lines().take(15).map(str::to_owned).collect()
    };
    let before = transcript(&state);

    tool_status(&mut state, EffectLifecycleState::Dispatched);
    assert_eq!(transcript(&state), before);
    // The interactive session does this after every frame.
    state.clamp_scroll_to_last_layout();
    assistant_text(&mut state, 1, "one\ntwo\nthree\n");
    assert_eq!(transcript(&state), before);
    assistant_text(&mut state, 1, "four\nfive\n");
    assert_eq!(transcript(&state), before);
    assert_eq!(transcript(&state), before, "a frame without new text");

    state.scroll_down(1);
    assert_eq!(transcript(&state)[..14], before[1..]);
    state.scroll_down(1_000);
    assert!(screen(&state, 60, 20).contains("five"));
    assistant_text(&mut state, 1, "six\n");
    assert!(screen(&state, 60, 20).contains("six"), "follows the end");
}

/// Subagents can write while the main agent answers.
#[test]
fn a_notice_in_the_middle_of_an_answer_does_not_cut_it() {
    let mut state = new_state();
    assistant_text(&mut state, 1, "```rust\nlet par");
    state.push_notice(NoticeLevel::Info, "SWARM", "Scout: found it");
    assistant_text(&mut state, 1, "ser = 1;\n```");
    let snap = screen(&state, 60, 20);
    assert!(snap.contains("let parser = 1;"), "{snap}");
    assert!(snap.contains("Scout: found it"), "{snap}");
    assert_eq!(state.last_answer(), Some("```rust\nlet parser = 1;\n```"));

    // The next answer, and one behind a tool call, stand below everything before them.
    assistant_text(&mut state, 2, "second");
    state.push_notice(NoticeLevel::Info, "SWARM", "Scout: finished");
    tool_status(&mut state, EffectLifecycleState::Completed);
    assistant_text(&mut state, 2, "third");
    let kinds: Vec<&str> = state
        .transcript
        .iter()
        .map(|entry| match entry {
            TranscriptEntry::Assistant { text, .. } if text.len() < 10 => text.as_str(),
            TranscriptEntry::Assistant { .. } => "first",
            TranscriptEntry::Notice { .. } => "notice",
            TranscriptEntry::Tool(_) => "tool",
            TranscriptEntry::User { .. } => "user",
        })
        .collect();
    assert_eq!(
        kinds,
        ["first", "notice", "second", "notice", "tool", "third"]
    );
}

#[test]
fn live_tool_outcomes_and_progress_are_bounded_in_memory() {
    let mut state = new_state();
    let call_id = LogicalCallId::new(1);

    // Emit many oversized live progress updates.
    let big_progress = "p".repeat(16_384);
    for step in 0..500_usize {
        state.apply_event(&EngineEvent::ToolProgress(ToolProgressUpdate {
            logical_call_id: call_id,
            message: format!("step {step}: {big_progress}"),
            bytes_processed: Some(step as u64),
            total_bytes: Some(500),
        }));
    }

    // Build deeply nested details_json (120 levels deep with 2,000 scalar entries):
    // without bounds this expands to >2,100 lines and >480 KiB from a tiny payload.
    let mut nested = json!(vec!["x"; 2_000]);
    for _ in 0..120 {
        nested = json!([nested]);
    }
    let big_output = "o".repeat(200_000);
    let artifacts = (0..500_usize)
        .map(|index| ToolArtifact {
            name: format!("artifact-{index}-{}", "a".repeat(512)),
            media_type: "text/plain".to_owned(),
            blob_ref: BlobRef::new(format!("blob-{index}")).expect("blob ref"),
            digest: ContentDigest::sha256_of(b"artifact"),
            byte_size: 1_024,
        })
        .collect();

    finish_tool(
        &mut state,
        ToolOutcome::Completed {
            output: ToolOutput {
                content_blocks: vec![
                    ContentBlock::Text { text: big_output },
                    ContentBlock::Text {
                        text: "second block".to_owned(),
                    },
                ],
                details_json: json!({ "raw": nested }),
                is_error: false,
                artifacts,
            },
        },
    );

    let Some(TranscriptEntry::Tool(view)) = state.transcript.first() else {
        panic!("expected tool entry");
    };
    assert!(
        view.progress_messages.len() <= 64,
        "progress_messages unbounded: {}",
        view.progress_messages.len()
    );
    assert!(
        view.progress_messages
            .last()
            .is_some_and(|msg| msg.starts_with("step 499:")),
        "latest progress message should be retained: {:?}",
        view.progress_messages.last()
    );
    let progress_bytes: usize = view.progress_messages.iter().map(String::len).sum();
    assert!(
        progress_bytes <= 64 * 1024,
        "progress bytes exceeded cap: {progress_bytes}"
    );

    assert!(
        view.details_lines.len() <= 1_000,
        "details_lines unbounded: {}",
        view.details_lines.len()
    );
    assert_eq!(
        view.details_lines.last().map(String::as_str),
        Some("… more details are stored but not shown.")
    );
    let detail_bytes: usize = view.details_lines.iter().map(String::len).sum();
    assert!(
        detail_bytes <= 64 * 1024,
        "detail bytes exceeded cap: {detail_bytes}"
    );

    let output_bytes: usize = view.output_text.iter().map(String::len).sum();
    assert!(
        output_bytes <= 64 * 1024,
        "output_text bytes exceeded cap: {output_bytes}"
    );
    assert!(
        view.output_text
            .first()
            .is_some_and(|text| text.contains("more bytes are stored but not shown")),
        "oversized live output_text should note truncation"
    );

    let artifact_bytes: usize = view.artifacts.iter().map(String::len).sum();
    assert!(
        artifact_bytes <= 64 * 1024,
        "artifact bytes exceeded cap: {artifact_bytes}"
    );
    assert!(
        view.artifacts.len() <= 256,
        "artifacts count exceeded cap: {}",
        view.artifacts.len()
    );

    // Oversized live Failed outcome summary must also be bounded.
    let mut failed_state = new_state();
    finish_tool(
        &mut failed_state,
        ToolOutcome::Failed {
            error_code: "E_BIG".to_owned(),
            message: "m".repeat(200_000),
            retryable: false,
        },
    );
    let Some(TranscriptEntry::Tool(failed_view)) = failed_state.transcript.first() else {
        panic!("expected failed tool entry");
    };
    let summary = failed_view
        .terminal_summary
        .as_deref()
        .expect("terminal summary");
    assert!(
        summary.len() <= 64 * 1024,
        "terminal_summary exceeded cap: {}",
        summary.len()
    );
    assert!(summary.contains("more bytes are stored but not shown"));

    // Many small content blocks in a single live tool result are also bounded.
    let mut many_blocks_state = new_state();
    finish_tool(
        &mut many_blocks_state,
        ToolOutcome::Completed {
            output: ToolOutput {
                content_blocks: (0..2_000_usize)
                    .map(|index| ContentBlock::Text {
                        text: format!("block-{index}"),
                    })
                    .collect(),
                details_json: serde_json::Value::Null,
                is_error: false,
                artifacts: Vec::new(),
            },
        },
    );
    let Some(TranscriptEntry::Tool(many_view)) = many_blocks_state.transcript.first() else {
        panic!("expected tool entry");
    };
    assert!(many_view.output_text.len() <= 1_000);
    assert!(
        many_view
            .output_text
            .last()
            .is_some_and(|line| line.contains("more output blocks are stored but not shown")),
        "{:?}",
        many_view.output_text.last()
    );

    // Expanding the tool card (Ctrl+O) renders cleanly and hits the cache on subsequent frames.
    state.toggle_expanded();
    let _ = screen(&state, 80, 24);
    let (hits_before, misses_before) = state.render_cache_stats();
    let _ = screen(&state, 80, 24);
    let (hits_after, misses_after) = state.render_cache_stats();
    assert_eq!(hits_after, hits_before + 1);
    assert_eq!(misses_after, misses_before);
}

#[test]
fn live_tool_sections_stay_within_byte_cap_when_artifact_metadata_exceeds_remaining_budget() {
    let mut state = new_state();
    finish_tool(
        &mut state,
        ToolOutcome::Completed {
            output: ToolOutput {
                content_blocks: vec![
                    ContentBlock::Text {
                        text: "a".repeat(64 * 1024 - 96),
                    },
                    ContentBlock::ArtifactRef {
                        blob_ref: BlobRef::new("blob-tail").expect("blob ref"),
                        media_type: "m".repeat(120),
                        label: Some(String::new()),
                    },
                ],
                details_json: serde_json::Value::Null,
                is_error: false,
                artifacts: vec![
                    ToolArtifact {
                        name: "b".repeat(64 * 1024 - 136),
                        media_type: "t".to_owned(),
                        blob_ref: BlobRef::new("blob-first").expect("blob ref"),
                        digest: ContentDigest::sha256_of(b"first"),
                        byte_size: 1,
                    },
                    ToolArtifact {
                        name: String::new(),
                        media_type: "m".repeat(140),
                        blob_ref: BlobRef::new("blob-second").expect("blob ref"),
                        digest: ContentDigest::sha256_of(b"second"),
                        byte_size: 1_024,
                    },
                ],
            },
        },
    );

    let Some(TranscriptEntry::Tool(view)) = state.transcript.first() else {
        panic!("expected tool entry");
    };
    let output_bytes: usize = view.output_text.iter().map(String::len).sum();
    assert!(
        output_bytes <= 64 * 1024,
        "output_text exceeded 64 KiB cap: {output_bytes}"
    );
    assert!(
        view.output_text
            .last()
            .is_some_and(|line| line.contains("more bytes are stored but not shown")),
        "tail ArtifactRef should report truncation: {:?}",
        view.output_text.last()
    );

    let artifact_bytes: usize = view.artifacts.iter().map(String::len).sum();
    assert!(
        artifact_bytes <= 64 * 1024,
        "artifacts exceeded 64 KiB cap: {artifact_bytes}"
    );
    assert!(
        view.artifacts
            .last()
            .is_some_and(|line| line.contains("more bytes are stored but not shown")),
        "tail ToolArtifact should report truncation: {:?}",
        view.artifacts.last()
    );
}
