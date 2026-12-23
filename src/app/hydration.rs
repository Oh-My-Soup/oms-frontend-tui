//! Filling the transcript with the stored history of a session.

use oms_contracts::{
    CanonicalMessage, ContentBlock, EffectLifecycleState, LogicalCallId, MessageRole, ToolOutcome,
    TurnId,
};

use super::{
    NoticeLevel, ToolExecutionView, TranscriptEntry, TuiAppState,
    tool_output::{DetailLimit, apply_tool_outcome, format_details_within},
};
use crate::tsp::sanitize_terminal_text;

/// Most stored messages that are shown.
const MAX_MESSAGES: usize = 1_000;

/// Most stored text that is shown, in bytes. Every frame compares the text of the transcript with
/// what it has drawn before.
const MAX_TEXT_BYTES: usize = 2 * 1024 * 1024;

/// Longest part of one stored text that is shown, in bytes.
const MAX_BLOCK_BYTES: usize = 64 * 1024;

/// Room for the note behind a text that was cut, in bytes.
const MAX_NOTE_BYTES: usize = 72;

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
        let limit = StoredTexts::of(message).limit_each();
        match message.role {
            // Instructions and compaction marks, which are only for the model.
            MessageRole::System | MessageRole::Developer => {}
            MessageRole::User => {
                let text = joined_text(&message.content, limit);
                if !text.trim().is_empty() {
                    self.transcript.push(TranscriptEntry::User { text });
                }
            }
            MessageRole::Assistant | MessageRole::Tool => {
                self.push_stored_answer(message.turn_id, &message.content, limit);
                for block in &message.content {
                    match block {
                        ContentBlock::ToolCall(call) => {
                            self.push_stored_call(call.logical_call_id, &call.tool_name, limit);
                        }
                        ContentBlock::ToolResult(result) => self.apply_stored_result(
                            result.logical_call_id,
                            &result.tool_name,
                            &result.outcome,
                            limit,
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

    fn push_stored_answer(&mut self, turn_id: TurnId, content: &[ContentBlock], limit: usize) {
        let mut thinking = String::new();
        for block in content {
            if let ContentBlock::Reasoning { text, .. } = block {
                thinking.push_str(&shown_text(text, limit));
            }
        }
        if !thinking.trim().is_empty() {
            let trace = self.thinking_traces.entry(turn_id).or_default();
            trace.thinking_text.push_str(&thinking);
            let tokens = (thinking.chars().count() as u64).div_ceil(4);
            trace.tokens = trace.tokens.saturating_add(tokens);
        }

        let text = joined_text(content, limit);
        if text.trim().is_empty() && thinking.trim().is_empty() {
            return;
        }
        self.transcript.push(TranscriptEntry::Assistant {
            turn_id,
            text,
            completed: true,
            finish_reason: None,
        });
    }

    /// Show a call. Its result is in a later message.
    fn push_stored_call(&mut self, logical_call_id: LogicalCallId, tool_name: &str, limit: usize) {
        self.tool_index
            .insert(logical_call_id, self.transcript.len());
        self.transcript
            .push(TranscriptEntry::Tool(ToolExecutionView {
                logical_call_id,
                tool_name: shown_text(tool_name, limit),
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
        limit: usize,
    ) {
        if !self.tool_index.contains_key(&logical_call_id) {
            self.push_stored_call(logical_call_id, tool_name, limit);
        }
        let entry = self
            .tool_index
            .get(&logical_call_id)
            .and_then(|index| self.transcript.get_mut(*index));
        if let Some(TranscriptEntry::Tool(view)) = entry {
            let detail_limit = DetailLimit {
                bytes: limit,
                lines: MAX_DETAIL_LINES,
            };
            apply_tool_outcome(view, outcome, detail_limit);
            let texts = view
                .output_text
                .iter_mut()
                .chain(&mut view.artifacts)
                .chain(&mut view.terminal_summary);
            for text in texts.filter(|text| text.len() > limit) {
                *text = shown_text(text, limit);
            }
        }
    }
}

/// The last messages of a stored history that the transcript shows. A host does not have to send
/// more.
///
/// The last message is always part of it: [`hydrate_transcript`](TuiAppState::hydrate_transcript)
/// cuts its texts until they fit.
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
            |message| match bytes_left.checked_sub(shown_bytes(message)) {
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

/// How many bytes of the transcript a message takes.
fn shown_bytes(message: &CanonicalMessage) -> usize {
    StoredTexts::of(message).bytes.min(MAX_TEXT_BYTES)
}

/// The texts of a message that the transcript would hold.
#[derive(Default)]
struct StoredTexts {
    count: usize,
    /// Together, each one cut to [`MAX_BLOCK_BYTES`].
    bytes: usize,
}

impl StoredTexts {
    fn of(message: &CanonicalMessage) -> Self {
        let mut texts = Self::default();
        for block in &message.content {
            texts.add(block_bytes(block));
            if let ContentBlock::ToolResult(result) = block {
                texts.add_outcome(&result.outcome);
            }
        }
        texts
    }

    fn add(&mut self, bytes: usize) {
        self.count = self.count.saturating_add(1);
        self.bytes = self.bytes.saturating_add(bytes.min(MAX_BLOCK_BYTES));
    }

    fn add_outcome(&mut self, outcome: &ToolOutcome) {
        match outcome {
            ToolOutcome::Completed { output } => {
                for block in &output.content_blocks {
                    self.add(block_bytes(block));
                }
                for artifact in &output.artifacts {
                    self.add(
                        artifact
                            .name
                            .len()
                            .saturating_add(artifact.media_type.len()),
                    );
                }
                let details = format_details_within(
                    &output.details_json,
                    DetailLimit {
                        bytes: MAX_BLOCK_BYTES,
                        lines: MAX_DETAIL_LINES,
                    },
                );
                self.add(details.iter().map(String::len).sum());
            }
            ToolOutcome::Failed {
                error_code,
                message,
                ..
            } => self.add(error_code.len().saturating_add(message.len())),
            ToolOutcome::Denied { reason, .. }
            | ToolOutcome::Cancelled { reason, .. }
            | ToolOutcome::OutcomeUnknown { reason, .. } => self.add(reason.len()),
        }
    }

    /// Longest part of each text that is shown. All of them together fit into [`MAX_TEXT_BYTES`],
    /// so the last message is always shown, also if it holds the results of many calls.
    fn limit_each(&self) -> usize {
        if self.bytes <= MAX_TEXT_BYTES {
            return MAX_BLOCK_BYTES;
        }
        MAX_TEXT_BYTES
            .checked_div(self.count)
            .map_or(MAX_BLOCK_BYTES, |share| share.min(MAX_BLOCK_BYTES))
    }
}

/// The text of a block itself, in bytes. The outcome of a tool result comes on top.
fn block_bytes(block: &ContentBlock) -> usize {
    match block {
        ContentBlock::Text { text } | ContentBlock::Reasoning { text, .. } => text.len(),
        ContentBlock::ToolCall(call) => call.tool_name.len(),
        ContentBlock::ToolResult(result) => result.tool_name.len(),
        ContentBlock::ImageRef {
            blob_ref,
            media_type,
        } => blob_ref.as_str().len().saturating_add(media_type.len()),
        ContentBlock::ArtifactRef {
            blob_ref,
            media_type,
            label,
        } => label
            .as_deref()
            .unwrap_or(blob_ref.as_str())
            .len()
            .saturating_add(media_type.len()),
        ContentBlock::Redacted { reason, .. } => reason.len(),
    }
}

/// The text blocks of a message, with a note for each image.
fn joined_text(content: &[ContentBlock], limit: usize) -> String {
    let mut parts: Vec<String> = Vec::new();
    for block in content {
        match block {
            ContentBlock::Text { text } if !text.is_empty() => {
                parts.push(shown_text(text, limit));
            }
            ContentBlock::ImageRef { media_type, .. } => {
                parts.push(format!("[image: {}]", shown_text(media_type, limit)));
            }
            ContentBlock::Redacted { reason, .. } => {
                parts.push(format!("[redacted: {}]", shown_text(reason, limit)));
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

/// At most `limit` bytes of a stored text, without control characters. If something is missing, the
/// text says so.
///
/// Every text is cleaned alone, because an escape sequence without an end takes everything behind
/// it away.
fn shown_text(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return sanitize_terminal_text(text);
    }
    let cut_to = |bytes: usize| {
        text.get(..text.floor_char_boundary(bytes))
            .unwrap_or_default()
    };
    match limit.checked_sub(MAX_NOTE_BYTES) {
        Some(room) => {
            let shown = cut_to(room);
            format!(
                "{}\n… {} more bytes are stored but not shown.",
                sanitize_terminal_text(shown),
                text.len() - shown.len()
            )
        }
        None => sanitize_terminal_text(cut_to(limit)),
    }
}
