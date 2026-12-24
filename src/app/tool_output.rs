//! Display text for tool outcomes and structured tool details.

use std::collections::BTreeMap;

use oms_contracts::{ContentBlock, EffectLifecycleState, ToolArtifact, ToolOutcome, ToolOutput};
use serde_json::Value;

use super::ToolExecutionView;
use crate::tsp::sanitize_terminal_text;

/// Longest part of one text block or structured detail section shown in the transcript, in bytes.
pub(super) const MAX_BLOCK_BYTES: usize = 64 * 1024;

/// Room for the note behind a text that was cut, in bytes.
pub(super) const MAX_NOTE_BYTES: usize = 72;

/// Most lines of structured tool details shown for one call.
pub(super) const MAX_DETAIL_LINES: usize = 1_000;

/// Most live progress messages retained per tool call.
pub(super) const MAX_PROGRESS_MESSAGES: usize = 64;

/// Longest single progress message retained per tool call, in bytes.
pub(super) const MAX_PROGRESS_MESSAGE_BYTES: usize = 1_024;

/// Longest tool name retained in the transcript, in bytes.
pub(super) const MAX_TOOL_NAME_BYTES: usize = 1_024;

/// Most content blocks kept in a single live tool call's output display.
const MAX_LIVE_OUTPUT_BLOCKS: usize = 1_000;

/// Most artifact lines kept in a single live tool call's display.
const MAX_LIVE_ARTIFACTS: usize = 256;

/// Display limits applied when storing a [`ToolOutcome`] in a [`ToolExecutionView`].
#[derive(Debug, Clone, Copy)]
pub(super) struct OutcomeLimits {
    /// Maximum bytes for a single text item (`output_text` block, artifact line, or summary).
    pub(super) block_bytes: usize,
    /// Maximum total bytes across all `output_text` entries (and separately across `artifacts`).
    pub(super) total_section_bytes: usize,
    /// Maximum number of `output_text` entries kept.
    pub(super) max_output_blocks: usize,
    /// Maximum number of `artifacts` entries kept.
    pub(super) max_artifacts: usize,
    /// Limit for structured `details_json` formatting.
    pub(super) details: DetailLimit,
}

impl OutcomeLimits {
    /// Display bounds applied to live `EngineEvent::ToolCallFinished` updates.
    pub(super) const LIVE: Self = Self {
        block_bytes: MAX_BLOCK_BYTES,
        total_section_bytes: MAX_BLOCK_BYTES,
        max_output_blocks: MAX_LIVE_OUTPUT_BLOCKS,
        max_artifacts: MAX_LIVE_ARTIFACTS,
        details: DetailLimit {
            bytes: MAX_BLOCK_BYTES,
            lines: MAX_DETAIL_LINES,
        },
    };

    /// Display bounds derived from history hydration's per-block budget.
    pub(super) const fn for_hydration(block_bytes: usize) -> Self {
        Self {
            block_bytes,
            // Hydration already bounds the full message via `StoredTexts::limit_each`.
            total_section_bytes: usize::MAX,
            max_output_blocks: usize::MAX,
            max_artifacts: usize::MAX,
            details: DetailLimit {
                bytes: block_bytes,
                lines: MAX_DETAIL_LINES,
            },
        }
    }
}

/// At most `limit` bytes of a text, without control characters. If something is missing, the
/// text says so.
///
/// Every text is cleaned alone, because an escape sequence without an end takes everything behind
/// it away.
pub(super) fn shown_text(text: &str, limit: usize) -> String {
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
                text.len().saturating_sub(shown.len())
            )
        }
        None => sanitize_terminal_text(cut_to(limit)),
    }
}

/// Append a bounded, sanitized live progress message to `view`, retaining at most
/// [`MAX_PROGRESS_MESSAGES`] newest messages.
pub(super) fn push_tool_progress(
    view: &mut ToolExecutionView,
    message: &str,
    bytes_processed: Option<u64>,
    total_bytes: Option<u64>,
) {
    let clean_msg = shown_text(message, MAX_PROGRESS_MESSAGE_BYTES);
    if view.progress_messages.len() >= MAX_PROGRESS_MESSAGES {
        let excess = view
            .progress_messages
            .len()
            .saturating_sub(MAX_PROGRESS_MESSAGES.saturating_sub(1));
        view.progress_messages.drain(..excess);
    }
    view.progress_messages.push(clean_msg);
    view.bytes_processed = bytes_processed;
    view.total_bytes = total_bytes;
}

pub(super) fn apply_tool_outcome(
    view: &mut ToolExecutionView,
    outcome: &ToolOutcome,
    limits: OutcomeLimits,
) {
    match outcome {
        ToolOutcome::Completed { output } => {
            view.state = EffectLifecycleState::Completed;
            view.is_error = output.is_error;
            view.output_text = extract_sanitized_content_blocks(output, limits);
            view.details_lines = format_details_within(&output.details_json, limits.details);
            view.artifacts = extract_sanitized_artifacts(output, limits);
            view.terminal_summary = Some(shown_text(
                if output.is_error {
                    "completed (error)"
                } else {
                    "completed"
                },
                limits.block_bytes,
            ));
        }
        ToolOutcome::Failed {
            error_code,
            message,
            retryable,
        } => {
            view.state = EffectLifecycleState::Failed;
            view.is_error = true;
            let code = shown_text(error_code, limits.block_bytes.min(MAX_TOOL_NAME_BYTES));
            let prefix = format!("failed [{code}] (retryable={retryable}): ");
            view.terminal_summary =
                Some(format_bounded_summary(&prefix, message, limits.block_bytes));
        }
        ToolOutcome::Denied {
            reason,
            hard_denial,
        } => {
            view.state = EffectLifecycleState::Denied;
            view.is_error = true;
            let prefix = format!("denied (hard={hard_denial}): ");
            view.terminal_summary =
                Some(format_bounded_summary(&prefix, reason, limits.block_bytes));
        }
        ToolOutcome::Cancelled {
            reason,
            non_execution_proven,
        } => {
            view.state = EffectLifecycleState::Cancelled;
            view.is_error = false;
            let prefix = format!("cancelled (non_execution_proven={non_execution_proven}): ");
            view.terminal_summary =
                Some(format_bounded_summary(&prefix, reason, limits.block_bytes));
        }
        ToolOutcome::OutcomeUnknown {
            reason,
            last_observed_state,
        } => {
            view.state = EffectLifecycleState::OutcomeUnknown;
            view.is_error = true;
            let prefix = format!("outcome_unknown (last={last_observed_state:?}): ");
            view.terminal_summary =
                Some(format_bounded_summary(&prefix, reason, limits.block_bytes));
        }
    }
}

fn format_bounded_summary(prefix: &str, detail: &str, limit: usize) -> String {
    let detail_budget = limit.saturating_sub(prefix.len());
    if detail.len() <= detail_budget {
        format!("{prefix}{}", sanitize_terminal_text(detail))
    } else if detail_budget >= MAX_NOTE_BYTES {
        format!("{prefix}{}", shown_text(detail, detail_budget))
    } else {
        let preview = detail
            .get(..detail.floor_char_boundary(limit))
            .unwrap_or_default();
        let combined = format!("{prefix}{}", sanitize_terminal_text(preview));
        shown_text(&combined, limit)
    }
}

fn format_wrapped_text(prefix: &str, body: &str, suffix: &str, limit: usize) -> String {
    let overhead = prefix.len().saturating_add(suffix.len());
    let body_budget = limit.saturating_sub(overhead);
    if body.len() <= body_budget {
        format!("{prefix}{}{suffix}", sanitize_terminal_text(body))
    } else if body_budget >= MAX_NOTE_BYTES {
        format!("{prefix}{}{suffix}", shown_text(body, body_budget))
    } else {
        let preview = body
            .get(..body.floor_char_boundary(limit))
            .unwrap_or_default();
        let combined = format!("{prefix}{}{suffix}", sanitize_terminal_text(preview));
        shown_text(&combined, limit)
    }
}

fn format_content_block(block: &ContentBlock, limit: usize) -> String {
    match block {
        ContentBlock::Text { text } => shown_text(text, limit),
        ContentBlock::Reasoning { text, .. } => {
            format_wrapped_text("[reasoning] ", text, "", limit)
        }
        ContentBlock::ArtifactRef {
            blob_ref,
            media_type,
            label,
        } => {
            let part_limit = limit.min(MAX_BLOCK_BYTES);
            let lbl = label.as_deref().unwrap_or(blob_ref.as_str());
            let clean_media = shown_text(media_type, part_limit.min(MAX_TOOL_NAME_BYTES));
            let suffix = format!(" ({clean_media})]");
            format_wrapped_text("[artifact: ", lbl, &suffix, limit)
        }
        ContentBlock::Redacted { reason, .. } => {
            format_wrapped_text("[redacted: ", reason, "]", limit)
        }
        ContentBlock::ImageRef {
            blob_ref,
            media_type,
        } => {
            let part_limit = limit.min(MAX_BLOCK_BYTES);
            let clean_media = shown_text(media_type, part_limit.min(MAX_TOOL_NAME_BYTES));
            let suffix = format!(" ({clean_media})]");
            format_wrapped_text("[image: ", blob_ref.as_str(), &suffix, limit)
        }
        ContentBlock::ToolCall(spec) => {
            format_wrapped_text("[tool_call: ", &spec.tool_name, "]", limit)
        }
        ContentBlock::ToolResult(res) => {
            format_wrapped_text("[tool_result: ", &res.tool_name, "]", limit)
        }
    }
}

fn extract_sanitized_content_blocks(output: &ToolOutput, limits: OutcomeLimits) -> Vec<String> {
    let mut lines = Vec::new();
    let mut bytes_left = limits.total_section_bytes;
    let total_blocks = output.content_blocks.len();

    for (index, block) in output.content_blocks.iter().enumerate() {
        let remaining = total_blocks.saturating_sub(index);
        if limits.max_output_blocks < usize::MAX
            && lines.len() >= limits.max_output_blocks.saturating_sub(1)
            && remaining > 1
        {
            lines.push(format!(
                "… {remaining} more output blocks are stored but not shown."
            ));
            break;
        }
        let has_more = index.saturating_add(1) < total_blocks;
        let reserve = if limits.total_section_bytes < usize::MAX && has_more {
            MAX_NOTE_BYTES
        } else {
            0
        };
        if limits.total_section_bytes < usize::MAX
            && (bytes_left <= reserve
                || (index > 0 && bytes_left < reserve.saturating_add(MAX_NOTE_BYTES)))
        {
            let noun = if remaining == 1 { "block" } else { "blocks" };
            lines.push(format!(
                "… {remaining} more output {noun} are stored but not shown."
            ));
            break;
        }

        let entry_budget = if limits.total_section_bytes < usize::MAX {
            limits.block_bytes.min(bytes_left.saturating_sub(reserve))
        } else {
            limits.block_bytes
        };
        let entry = format_content_block(block, entry_budget);
        bytes_left = bytes_left.saturating_sub(entry.len());
        lines.push(entry);
    }
    lines
}

fn format_artifact_line(artifact: &ToolArtifact, limit: usize) -> String {
    let clean_media = shown_text(&artifact.media_type, limit.min(MAX_TOOL_NAME_BYTES));
    let suffix = format!(" ({clean_media}, {} bytes)", artifact.byte_size);
    format_wrapped_text("", &artifact.name, &suffix, limit)
}

fn extract_sanitized_artifacts(output: &ToolOutput, limits: OutcomeLimits) -> Vec<String> {
    let mut lines = Vec::new();
    let mut bytes_left = limits.total_section_bytes;
    let total_artifacts = output.artifacts.len();

    for (index, artifact) in output.artifacts.iter().enumerate() {
        let remaining = total_artifacts.saturating_sub(index);
        if limits.max_artifacts < usize::MAX
            && lines.len() >= limits.max_artifacts.saturating_sub(1)
            && remaining > 1
        {
            lines.push(format!(
                "… {remaining} more artifacts are stored but not shown."
            ));
            break;
        }
        let has_more = index.saturating_add(1) < total_artifacts;
        let reserve = if limits.total_section_bytes < usize::MAX && has_more {
            MAX_NOTE_BYTES
        } else {
            0
        };
        if limits.total_section_bytes < usize::MAX
            && (bytes_left <= reserve
                || (index > 0 && bytes_left < reserve.saturating_add(MAX_NOTE_BYTES)))
        {
            let noun = if remaining == 1 {
                "artifact"
            } else {
                "artifacts"
            };
            lines.push(format!(
                "… {remaining} more {noun} are stored but not shown."
            ));
            break;
        }

        let entry_budget = if limits.total_section_bytes < usize::MAX {
            limits.block_bytes.min(bytes_left.saturating_sub(reserve))
        } else {
            limits.block_bytes
        };
        let entry = format_artifact_line(artifact, entry_budget);
        bytes_left = bytes_left.saturating_sub(entry.len());
        lines.push(entry);
    }
    lines
}

/// Deterministically format structured `details_json` into clean, sanitized display lines.
///
/// Guarantees tools can never smuggle ANSI escape sequences through `details_json`.
pub fn format_structured_details(details: &Value) -> Vec<String> {
    format_details_within(details, DetailLimit::NONE)
}

/// How much of structured details is shown for one call.
#[derive(Debug, Clone, Copy)]
pub(super) struct DetailLimit {
    pub(super) bytes: usize,
    pub(super) lines: usize,
}

impl DetailLimit {
    pub(super) const NONE: Self = Self {
        bytes: usize::MAX,
        lines: usize::MAX,
    };
}

/// Format details up to `limit`, and say so if there is more. Stops there: a few bytes of JSON can
/// become many lines with a deep indentation.
pub(super) fn format_details_within(details: &Value, limit: DetailLimit) -> Vec<String> {
    const NOTE: &str = "… more details are stored but not shown.";
    // The note counts too. If there is no room for it, there is none for details either.
    let bytes_for_text = limit.bytes.saturating_sub(NOTE.len());
    let mut details_lines = DetailLines {
        lines: Vec::new(),
        bytes_left: bytes_for_text,
        lines_left: limit.lines.saturating_sub(1),
        is_cut: false,
    };
    details_lines.add_value(details, "");
    if details_lines.is_cut && bytes_for_text > 0 {
        details_lines.lines.push(NOTE.to_owned());
    }
    details_lines.lines
}

struct DetailLines {
    lines: Vec<String>,
    bytes_left: usize,
    lines_left: usize,
    /// Whether something was left out.
    is_cut: bool,
}

impl DetailLines {
    /// Whether there is room for another line. If not, that line is left out.
    fn has_room(&mut self) -> bool {
        let has_room = self.bytes_left > 0 && self.lines_left > 0;
        self.is_cut |= !has_room;
        has_room
    }

    fn add_line(&mut self, mut line: String) {
        if !self.has_room() {
            return;
        }
        if line.len() > self.bytes_left {
            line.truncate(line.floor_char_boundary(self.bytes_left));
            self.is_cut = true;
            self.bytes_left = 0;
        } else {
            self.bytes_left -= line.len();
        }
        self.lines_left -= 1;
        self.lines.push(line);
    }

    fn sanitize_bounded(&mut self, text: &str) -> String {
        if text.len() > self.bytes_left {
            self.is_cut = true;
            let preview = text
                .get(..text.floor_char_boundary(self.bytes_left))
                .unwrap_or_default();
            sanitize_terminal_text(preview)
        } else {
            sanitize_terminal_text(text)
        }
    }

    fn scalar_display(&mut self, value: &Value) -> String {
        match value {
            Value::String(text) => self.sanitize_bounded(text),
            other => other.to_string(),
        }
    }

    fn add_value(&mut self, value: &Value, prefix: &str) {
        match value {
            Value::Null => {}
            Value::Bool(_) | Value::Number(_) | Value::String(_) => {
                if !self.has_room() {
                    return;
                }
                let display = self.scalar_display(value);
                self.add_line(format!("{prefix}{display}"));
            }
            Value::Array(items) => {
                for (idx, item) in items.iter().enumerate() {
                    if !self.has_room() {
                        return;
                    }
                    match item {
                        Value::Object(_) | Value::Array(_) => {
                            self.add_line(format!("{prefix}[{idx}]:"));
                            self.add_value(item, &format!("{prefix}  "));
                        }
                        _ => {
                            let display = self.scalar_display(item);
                            self.add_line(format!("{prefix}- {display}"));
                        }
                    }
                }
            }
            Value::Object(map) => {
                // Collect into BTreeMap for deterministic key ordering in snapshots.
                let ordered: BTreeMap<&String, &Value> = map.iter().collect();
                for (key, child) in ordered {
                    if !self.has_room() {
                        return;
                    }
                    let key = self.sanitize_bounded(key);
                    match child {
                        Value::Object(_) | Value::Array(_) => {
                            self.add_line(format!("{prefix}{key}:"));
                            self.add_value(child, &format!("{prefix}  "));
                        }
                        _ => {
                            let display = self.scalar_display(child);
                            self.add_line(format!("{prefix}{key}: {display}"));
                        }
                    }
                }
            }
        }
    }
}
