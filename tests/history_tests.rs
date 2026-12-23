//! The stored messages of a session that is resumed.

use oms_contracts::{
    CanonicalMessage, ContentBlock, EffectLifecycleState, EngineEvent, ExecutionOwner,
    LogicalCallId, MessageRole, SessionId, ToolCallSpec, ToolOutcome, ToolOutput, ToolResultBlock,
    TurnId,
};
use oms_frontend_tui::{
    NoticeLevel, ToolExecutionView, TranscriptEntry, TuiAppState, buffer_to_string,
    render_oh_my_soup_to_test_buffer,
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
