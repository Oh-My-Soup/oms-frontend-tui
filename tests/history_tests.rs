//! The stored messages of a session that is resumed.

use oms_contracts::{
    CanonicalMessage, ContentBlock, EffectLifecycleState, EngineEvent, ExecutionOwner,
    LogicalCallId, MessageRole, SessionId, ToolCallSpec, ToolOutcome, ToolOutput, ToolResultBlock,
    TurnId,
};
use oms_frontend_tui::{
    NoticeLevel, ToolExecutionView, ToolOutputVisibility, TranscriptEntry, TuiAppState,
    buffer_to_string, render_oh_my_soup_to_test_buffer,
};
use serde_json::json;

fn text(text: &str) -> ContentBlock {
    ContentBlock::Text {
        text: text.to_owned(),
    }
}

fn message(entry_id: u64, role: MessageRole, content: Vec<ContentBlock>) -> CanonicalMessage {
    CanonicalMessage {
        entry_id,
        parent_entry_id: None,
        turn_id: TurnId::new(entry_id),
        role,
        content,
        created_at_unix_ms: 0,
        injection_receipts: Vec::new(),
    }
}

fn call(id: u64) -> ContentBlock {
    ContentBlock::ToolCall(ToolCallSpec {
        logical_call_id: LogicalCallId::new(id),
        provider_call_id: None,
        provider_item_id: None,
        execution_owner: ExecutionOwner::Host,
        tool_name: "read_file".to_owned(),
        arguments_json: json!({ "path": "a" }),
    })
}

fn result(id: u64, outcome: ToolOutcome) -> ContentBlock {
    ContentBlock::ToolResult(ToolResultBlock {
        logical_call_id: LogicalCallId::new(id),
        provider_call_id: None,
        provider_item_id: None,
        tool_name: "read_file".to_owned(),
        outcome,
    })
}

fn completed(output: &str) -> ToolOutcome {
    ToolOutcome::Completed {
        output: ToolOutput::text(output),
    }
}

fn tool(state: &TuiAppState, id: u64) -> &ToolExecutionView {
    state
        .transcript
        .iter()
        .find_map(|entry| match entry {
            TranscriptEntry::Tool(view) if view.logical_call_id.as_u64() == id => Some(view),
            _ => None,
        })
        .expect("the call is shown")
}

#[test]
fn a_stored_conversation_is_shown_like_a_live_one() {
    let mut state = TuiAppState::oh_my_soup();
    state.push_user_message("from the session before");
    state.hydrate_transcript(
        &[
            message(1, MessageRole::Developer, vec![text("instructions")]),
            message(2, MessageRole::User, vec![text("Read \x1b[31mit")]),
            message(
                3,
                MessageRole::Assistant,
                vec![
                    ContentBlock::Reasoning {
                        text: "I have to look".to_owned(),
                        signature: None,
                    },
                    text("Reading"),
                    call(7),
                    call(8),
                ],
            ),
            message(
                4,
                MessageRole::Tool,
                vec![
                    result(
                        8,
                        ToolOutcome::Denied {
                            reason: "not today".to_owned(),
                            hard_denial: false,
                        },
                    ),
                    result(7, completed("the \x1b]0;title\x07content")),
                ],
            ),
            message(5, MessageRole::Assistant, vec![text("Done")]),
        ],
        0,
    );

    let shown: Vec<String> = state
        .transcript
        .iter()
        .map(|entry| match entry {
            TranscriptEntry::User { text } => format!("user: {text}"),
            TranscriptEntry::Assistant { text, .. } => format!("assistant: {text}"),
            TranscriptEntry::Tool(view) => format!("tool {}", view.logical_call_id.as_u64()),
            TranscriptEntry::Notice { .. } => "notice".to_owned(),
        })
        .collect();
    assert_eq!(
        shown,
        [
            "user: Read it",
            "assistant: Reading",
            "tool 7",
            "tool 8",
            "assistant: Done"
        ]
    );
    assert_eq!(tool(&state, 7).state, EffectLifecycleState::Completed);
    assert_eq!(tool(&state, 7).output_text, ["the content"]);
    assert_eq!(tool(&state, 8).state, EffectLifecycleState::Denied);
    assert_eq!(
        state.assistant_thinking_text(TurnId::new(3)),
        Some("I have to look")
    );
    assert!(!state.chrome.show_welcome);
    let snap = buffer_to_string(&render_oh_my_soup_to_test_buffer(&state, 100, 40));
    assert!(snap.contains("Read it") && snap.contains("Done"), "{snap}");
    assert!(!snap.contains("instructions"), "{snap}");

    // The next live answer goes on behind the history.
    state.apply_event(&EngineEvent::AssistantTextDelta {
        session_id: SessionId::initial(),
        turn_id: TurnId::new(5),
        delta: "new".to_owned(),
    });
    assert_eq!(state.transcript.len(), 6);
}

#[test]
fn a_call_without_a_result_is_not_shown_as_running() {
    let mut state = TuiAppState::oh_my_soup();
    state.hydrate_transcript(&[message(1, MessageRole::Assistant, vec![call(7)])], 0);
    let view = tool(&state, 7);
    assert_eq!(view.state, EffectLifecycleState::OutcomeUnknown);
    assert_eq!(
        view.terminal_summary.as_deref(),
        Some("no result was stored")
    );
}

#[test]
fn an_empty_session_shows_the_welcome_card_and_nothing_of_the_one_before() {
    let mut state = TuiAppState::oh_my_soup();
    state.push_user_message("from the session before");
    state.chrome.show_welcome = false;
    state.scroll_offset = 9;
    state.hydrate_transcript(&[], 0);
    assert_eq!(state.transcript, []);
    assert!(state.chrome.show_welcome);
    assert_eq!(state.scroll_offset, 0);
}

fn history_note(state: &TuiAppState) -> Option<&str> {
    match state.transcript.first() {
        Some(TranscriptEntry::Notice {
            level: NoticeLevel::Info,
            code,
            message,
        }) if code == "HISTORY" => Some(message),
        _ => None,
    }
}

#[test]
fn a_long_history_is_cut_at_a_question_and_says_so() {
    let messages: Vec<CanonicalMessage> = (0..3_001)
        .map(|index| {
            let role = if index % 3 == 0 {
                MessageRole::User
            } else {
                MessageRole::Assistant
            };
            message(index + 1, role, vec![text(&format!("message {index}"))])
        })
        .collect();
    let mut state = TuiAppState::oh_my_soup();
    state.hydrate_transcript(&messages, 5);

    assert!(
        state.transcript.len() <= 1_001,
        "{}",
        state.transcript.len()
    );
    assert!(
        matches!(&state.transcript[1], TranscriptEntry::User { .. }),
        "{:?}",
        state.transcript[1]
    );
    let hidden = 5 + messages.len() - (state.transcript.len() - 1);
    let note = history_note(&state).expect("a note about the hidden messages");
    assert!(note.contains(&format!("({hidden})")), "{note}");
    assert_eq!(
        state.transcript.last(),
        Some(&TranscriptEntry::User {
            text: "message 3000".to_owned()
        })
    );
}

#[test]
fn huge_texts_are_cut_and_do_not_push_out_everything_else() {
    let huge = "ä".repeat(200_000);
    let mut messages = vec![message(1, MessageRole::User, vec![text("start")])];
    for index in 0..60 {
        let id = index + 2;
        messages.push(message(id, MessageRole::Assistant, vec![call(id)]));
        messages.push(message(
            id,
            MessageRole::Tool,
            vec![result(id, completed(&huge))],
        ));
    }
    let mut state = TuiAppState::oh_my_soup();
    state.hydrate_transcript(&messages, 0);

    let shown: usize = state
        .transcript
        .iter()
        .map(|entry| match entry {
            TranscriptEntry::Tool(view) => view.output_text.iter().map(String::len).sum(),
            _ => 0,
        })
        .sum();
    assert!(shown > 1_000_000, "{shown}");
    assert!(shown < 3_000_000, "{shown}");
    let last = tool(&state, 61);
    assert!(
        last.output_text[0].contains("more bytes are stored but not shown"),
        "the end of the text says that it was cut"
    );
    assert!(history_note(&state).is_some());
}

/// All text of the transcript, in bytes.
fn shown_bytes(state: &TuiAppState) -> usize {
    state
        .transcript
        .iter()
        .map(|entry| match entry {
            TranscriptEntry::User { text } | TranscriptEntry::Assistant { text, .. } => text.len(),
            TranscriptEntry::Tool(view) => view
                .output_text
                .iter()
                .chain(&view.details_lines)
                .chain(&view.artifacts)
                .chain(&view.terminal_summary)
                .map(String::len)
                .sum(),
            TranscriptEntry::Notice { message, .. } => message.len(),
        })
        .sum()
}

/// A little more than the 2 MiB for stored texts: the labels of the interface come on top.
const MAX_SHOWN_BYTES: usize = 2_200_000;

/// A server can put the bulk of its reply outside of the text for the model.
#[test]
fn details_are_cut_and_count_towards_the_limit() {
    let mut nested = json!(vec!["x"; 200]);
    for _ in 0..100 {
        nested = json!([nested]);
    }
    for details in [
        json!({ "raw": "ä".repeat(200_000) }),
        json!({ "raw": vec!["x".repeat(200); 2_000] }),
        json!({ "raw": vec![nested; 200] }),
    ] {
        let mut messages = Vec::new();
        for id in 1..=60 {
            messages.push(message(id, MessageRole::User, vec![text("go on")]));
            let outcome = ToolOutcome::Completed {
                output: ToolOutput {
                    details_json: details.clone(),
                    ..ToolOutput::text("ok")
                },
            };
            messages.push(message(id, MessageRole::Tool, vec![result(id, outcome)]));
        }
        let mut state = TuiAppState::oh_my_soup();
        state.hydrate_transcript(&messages, 0);

        let shown = shown_bytes(&state);
        assert!(shown < MAX_SHOWN_BYTES, "{shown}");
        assert!(history_note(&state).is_some());
        let last = tool(&state, 60);
        assert!(last.details_lines.len() <= 1_000);
        assert_eq!(
            last.details_lines.last().map(String::as_str),
            Some("… more details are stored but not shown.")
        );
    }
}

#[test]
fn small_details_are_shown_in_full() {
    let mut state = TuiAppState::oh_my_soup();
    let outcome = ToolOutcome::Completed {
        output: ToolOutput {
            details_json: json!({ "a": [1, "b\u{1b}[31m"], "c": { "d": null } }),
            ..ToolOutput::text("ok")
        },
    };
    state.hydrate_transcript(
        &[message(1, MessageRole::Tool, vec![result(1, outcome)])],
        0,
    );
    assert_eq!(
        tool(&state, 1).details_lines,
        ["a:", "  - 1", "  - b", "c:", "  d: null"]
    );
}

/// All results of a batch of calls are one message.
#[test]
fn the_last_message_is_shown_whatever_its_size() {
    let huge = "x".repeat(100_000);
    let failed = ToolOutcome::Failed {
        error_code: "BROKEN".to_owned(),
        message: huge.clone(),
        retryable: false,
    };
    for outcome in [completed(&huge), failed] {
        let results = (1..=80).map(|id| result(id, outcome.clone())).collect();
        let mut state = TuiAppState::oh_my_soup();
        state.hydrate_transcript(
            &[
                message(1, MessageRole::User, vec![text("start")]),
                message(2, MessageRole::Tool, results),
            ],
            0,
        );
        for id in [1, 80] {
            let view = tool(&state, id);
            let shown = match view.output_text.first() {
                Some(output) => output,
                None => view.terminal_summary.as_ref().unwrap(),
            };
            assert!(shown.contains("xxx"), "{id}");
            assert!(
                shown.contains("more bytes are stored but not shown"),
                "{id}"
            );
        }
        let shown = shown_bytes(&state);
        assert!(shown < MAX_SHOWN_BYTES, "{shown}");
    }
}

#[test]
fn an_escape_sequence_without_an_end_hides_only_its_own_block() {
    let open_end = format!("a\x1b]{}", "x".repeat(100_000));
    let mut state = TuiAppState::oh_my_soup();
    state.hydrate_transcript(
        &[
            message(1, MessageRole::User, vec![text("a\x1b]"), text("b")]),
            message(
                2,
                MessageRole::Assistant,
                vec![
                    ContentBlock::Reasoning {
                        text: "one\x1b]".to_owned(),
                        signature: None,
                    },
                    ContentBlock::Reasoning {
                        text: " two".to_owned(),
                        signature: None,
                    },
                    text(&open_end),
                    text("b"),
                ],
            ),
        ],
        0,
    );
    let [
        TranscriptEntry::User { text: question },
        TranscriptEntry::Assistant { text: answer, .. },
    ] = state.transcript.as_slice()
    else {
        panic!("{:?}", state.transcript);
    };
    assert_eq!(question, "a\n\nb");
    assert!(answer.starts_with("a\n… "), "{answer}");
    assert!(
        answer.ends_with("more bytes are stored but not shown.\n\nb"),
        "{answer}"
    );
    assert_eq!(
        state.assistant_thinking_text(TurnId::new(2)),
        Some("one two")
    );
}

#[test]
fn hidden_output_leaves_only_the_edges_of_a_tool_card() {
    let mut state = TuiAppState::oh_my_soup();
    let output = completed("one\ntwo");
    state.hydrate_transcript(
        &[
            message(1, MessageRole::Assistant, vec![call(7)]),
            message(2, MessageRole::Tool, vec![result(7, output)]),
        ],
        0,
    );
    state.chrome.tool_visibility = ToolOutputVisibility::Hidden;
    let screen = buffer_to_string(&render_oh_my_soup_to_test_buffer(&state, 80, 24));
    assert!(screen.contains("read_file"), "{screen}");
    assert!(!screen.contains("more lines"), "{screen}");
}
