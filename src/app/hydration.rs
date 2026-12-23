//! Filling the transcript with the stored history of a session.

use std::borrow::Cow;

use oms_contracts::{
    CanonicalMessage, ContentBlock, EffectLifecycleState, LogicalCallId, MessageRole, ToolOutcome,
    TurnId,
};

use super::{
    NoticeLevel, ToolExecutionView, TranscriptEntry, TuiAppState, tool_output::apply_tool_outcome,
};
use crate::tsp::sanitize_terminal_text;

/// Most stored messages that are shown.
const MAX_MESSAGES: usize = 1_000;

/// Most stored text that is shown, in bytes. Every frame compares the text of the transcript with
/// what it has drawn before.
const MAX_TEXT_BYTES: usize = 2 * 1024 * 1024;

/// Longest part of one stored text that is shown, in bytes.
const MAX_BLOCK_BYTES: usize = 64 * 1024;

/// Most lines of structured tool details that are shown for one call.
const MAX_DETAIL_LINES: usize = 1_000;

impl TuiAppState {
    /// Replace the transcript by the stored messages of the session that was opened. The welcome
    /// card stays only if there are none.
    ///
    /// Shown is only the [`history_tail`]. `omitted` counts the messages in front of `messages`
    /// that the host has already left out.
    pub fn hydrate_transcript(&mut self, messages: &[CanonicalMessage], omitted: usize) {
        self.clear_transcript();
        self.dock.active_run_id = None;
        self.dock.active_turn_id = None;
        self.chrome.turn_started_at_ms = None;

        let shown = history_tail(messages);
        let hidden = omitted.saturating_add(messages.len() - shown.len());
        if hidden > 0 {
            self.push_notice(
                NoticeLevel::Info,
                "HISTORY",
                format!(
                    "Earlier messages are not shown ({hidden}). They still belong to the session, and `/export` writes all of them."
                ),
            );
        }
        for message in shown {
            self.push_stored_message(message);
        }
        self.chrome.show_welcome = self.transcript.is_empty();
    }

    /// Remove everything from the transcript.
    pub(super) fn clear_transcript(&mut self) {
        self.transcript.clear();
        self.thinking_traces.clear();
        self.tool_index.clear();
        self.scroll_offset = 0;
        self.scroll_bounds.record(0);
        if let Ok(mut cache) = self.render_cache.inner.lock() {
            cache.entries.clear();
        }
    }

    fn push_stored_message(&mut self, message: &CanonicalMessage) {
        match message.role {
            // Instructions and compaction marks, which are only for the model.
            MessageRole::System | MessageRole::Developer => {}
            MessageRole::User => {
                let text = joined_text(&message.content);
                if !text.trim().is_empty() {
                    self.push_user_message(text);
                }
            }
            MessageRole::Assistant | MessageRole::Tool => {
                self.push_stored_answer(message.turn_id, &message.content);
                for block in &message.content {
                    match block {
                        ContentBlock::ToolCall(call) => {
                            self.push_stored_call(call.logical_call_id, &call.tool_name);
                        }
                        ContentBlock::ToolResult(result) => self.apply_stored_result(
                            result.logical_call_id,
                            &result.tool_name,
                            &result.outcome,
                        ),
                        ContentBlock::Text { .. }
                        | ContentBlock::Reasoning { .. }
                        | ContentBlock::ImageRef { .. }
                        | ContentBlock::ArtifactRef { .. }
                        | ContentBlock::Redacted { .. } => {}
                    }
                }
            }
        }
    }

    fn push_stored_answer(&mut self, turn_id: TurnId, content: &[ContentBlock]) {
        let mut thinking = String::new();
        for block in content {
            if let ContentBlock::Reasoning { text, .. } = block {
                thinking.push_str(&clip_text(text));
            }
        }
        if !thinking.trim().is_empty() {
            let trace = self.thinking_traces.entry(turn_id).or_default();
            trace
                .thinking_text
                .push_str(&sanitize_terminal_text(&thinking));
            let tokens = (thinking.chars().count() as u64).div_ceil(4);
            trace.tokens = trace.tokens.saturating_add(tokens);
        }

        let text = joined_text(content);
        if text.trim().is_empty() && thinking.trim().is_empty() {
            return;
        }
        self.transcript.push(TranscriptEntry::Assistant {
            turn_id,
            text: sanitize_terminal_text(&text),
            completed: true,
            finish_reason: None,
        });
    }

    /// Show a call. Its result is in a later message.
    fn push_stored_call(&mut self, logical_call_id: LogicalCallId, tool_name: &str) {
        self.tool_index
            .insert(logical_call_id, self.transcript.len());
        self.transcript
            .push(TranscriptEntry::Tool(ToolExecutionView {
                logical_call_id,
                tool_name: sanitize_terminal_text(tool_name),
                state: EffectLifecycleState::OutcomeUnknown,
                progress_messages: Vec::new(),
                bytes_processed: None,
                total_bytes: None,
                output_text: Vec::new(),
                details_lines: Vec::new(),
                artifacts: Vec::new(),
                is_error: false,
                terminal_summary: Some("no result was stored".to_owned()),
            }));
    }

    fn apply_stored_result(
        &mut self,
        logical_call_id: LogicalCallId,
        tool_name: &str,
        outcome: &ToolOutcome,
    ) {
        if !self.tool_index.contains_key(&logical_call_id) {
            self.push_stored_call(logical_call_id, tool_name);
        }
        let entry = self
            .tool_index
            .get(&logical_call_id)
            .and_then(|index| self.transcript.get_mut(*index));
        if let Some(TranscriptEntry::Tool(view)) = entry {
            apply_tool_outcome(view, outcome);
            for text in &mut view.output_text {
                if let Cow::Owned(clipped) = clip_text(text) {
                    *text = clipped;
                }
            }
            view.details_lines.truncate(MAX_DETAIL_LINES);
        }
    }
}

/// The last messages of a stored history that the transcript shows. A host does not have to send
/// more.
///
/// If something is left out, the first message is one of the user, if possible, so that the history
/// does not begin in the middle of an answer.
pub fn history_tail(messages: &[CanonicalMessage]) -> &[CanonicalMessage] {
    let mut bytes_left = MAX_TEXT_BYTES;
    let fitting = messages
        .iter()
        .rev()
        .take(MAX_MESSAGES)
        .take_while(
            |message| match bytes_left.checked_sub(text_bytes(message)) {
                Some(left) => {
                    bytes_left = left;
                    true
                }
                None => false,
            },
        )
        .count();
    let (omitted, tail) = messages.split_at(messages.len() - fitting);
    if omitted.is_empty() {
        return tail;
    }
    let first_question = tail
        .iter()
        .position(|message| message.role == MessageRole::User)
        .unwrap_or_default();
    tail.split_at(first_question).1
}

/// The text of a message that the transcript would hold, in bytes.
fn text_bytes(message: &CanonicalMessage) -> usize {
    message
        .content
        .iter()
        .map(|block| match block {
            ContentBlock::Text { text } | ContentBlock::Reasoning { text, .. } => {
                text.len().min(MAX_BLOCK_BYTES)
            }
            ContentBlock::ToolResult(result) => match &result.outcome {
                ToolOutcome::Completed { output } => output
                    .content_blocks
                    .iter()
                    .map(|block| match block {
                        ContentBlock::Text { text } => text.len().min(MAX_BLOCK_BYTES),
                        _ => 0,
                    })
                    .fold(0, usize::saturating_add),
                ToolOutcome::Failed { message, .. } => message.len(),
                ToolOutcome::Denied { reason, .. }
                | ToolOutcome::Cancelled { reason, .. }
                | ToolOutcome::OutcomeUnknown { reason, .. } => reason.len(),
            },
            ContentBlock::ToolCall(_)
            | ContentBlock::ImageRef { .. }
            | ContentBlock::ArtifactRef { .. }
            | ContentBlock::Redacted { .. } => 0,
        })
        .fold(0, usize::saturating_add)
}

/// The text blocks of a message, with a note for each image.
fn joined_text(content: &[ContentBlock]) -> String {
    let mut parts: Vec<Cow<'_, str>> = Vec::new();
    for block in content {
        match block {
            ContentBlock::Text { text } if !text.is_empty() => parts.push(clip_text(text)),
            ContentBlock::ImageRef { media_type, .. } => {
                parts.push(Cow::Owned(format!("[image: {media_type}]")));
            }
            ContentBlock::Redacted { reason, .. } => {
                parts.push(Cow::Owned(format!("[redacted: {reason}]")));
            }
            ContentBlock::Text { .. }
            | ContentBlock::Reasoning { .. }
            | ContentBlock::ToolCall(_)
            | ContentBlock::ToolResult(_)
            | ContentBlock::ArtifactRef { .. } => {}
        }
    }
    parts.join("\n\n")
}

/// Cut a stored text that is too long, and say so.
fn clip_text(text: &str) -> Cow<'_, str> {
    if text.len() <= MAX_BLOCK_BYTES {
        return Cow::Borrowed(text);
    }
    let shown = text
        .get(..text.floor_char_boundary(MAX_BLOCK_BYTES))
        .unwrap_or_default();
    Cow::Owned(format!(
        "{shown}\n… {} more bytes are stored but not shown.",
        text.len() - shown.len()
    ))
}
