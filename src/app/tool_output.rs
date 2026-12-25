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
            let mid = format!("] (retryable={retryable}): ");
            view.terminal_summary = Some(format_prefixed_with_meta(
                "failed [",
                error_code,
                &mid,
                message,
                limits.block_bytes,
            ));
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

/// A piece of a formatted line, either already sanitized framing text or untrusted input.
enum TextPart<'a> {
    Literal(&'a str),
    Untrusted(&'a str),
}

/// Truncate a sequence of literal and untrusted segments to at most `limit` bytes, sanitizing each
/// untrusted segment independently and reporting the exact raw byte count omitted when room allows.
fn truncate_parts(parts: &[TextPart<'_>], limit: usize) -> String {
    let take_prefix = |budget: usize| -> (String, usize) {
        let mut out = String::new();
        let mut room = budget;
        let mut omitted = 0usize;
        let mut truncated = false;
        for part in parts {
            let (raw, untrusted) = match part {
                TextPart::Literal(text) => (*text, false),
                TextPart::Untrusted(text) => (*text, true),
            };
            if truncated {
                omitted = omitted.saturating_add(raw.len());
                continue;
            }
            let shown = raw.get(..raw.floor_char_boundary(room)).unwrap_or_default();
            if untrusted {
                out.push_str(&sanitize_terminal_text(shown));
            } else {
                out.push_str(shown);
            }
            room = room.saturating_sub(shown.len());
            if shown.len() < raw.len() {
                truncated = true;
                omitted = omitted.saturating_add(raw.len().saturating_sub(shown.len()));
            }
        }
        (out, omitted)
    };

    match limit.checked_sub(MAX_NOTE_BYTES) {
        Some(room) => {
            let (out, omitted) = take_prefix(room);
            if omitted > 0 {
                format!("{out}\n… {omitted} more bytes are stored but not shown.")
            } else {
                out
            }
        }
        None => take_prefix(limit).0,
    }
}

fn format_bounded_summary(prefix: &str, detail: &str, limit: usize) -> String {
    format_wrapped_text(prefix, detail, "", limit)
}

fn format_wrapped_text(prefix: &str, body: &str, suffix: &str, limit: usize) -> String {
    let overhead = prefix.len().saturating_add(suffix.len());
    if let Some(body_budget) = limit.checked_sub(overhead) {
        if body.len() <= body_budget {
            return format!("{prefix}{}{suffix}", sanitize_terminal_text(body));
        }
        if body_budget >= MAX_NOTE_BYTES {
            return format!("{prefix}{}{suffix}", shown_text(body, body_budget));
        }
    }
    truncate_parts(
        &[
            TextPart::Literal(prefix),
            TextPart::Untrusted(body),
            TextPart::Literal(suffix),
        ],
        limit,
    )
}

fn format_labeled_with_meta(
    open: &str,
    primary: &str,
    mid: &str,
    meta: &str,
    close: &str,
    limit: usize,
) -> String {
    let clean_meta = shown_text(meta, MAX_TOOL_NAME_BYTES);
    let suffix = format!("{mid}{clean_meta}{close}");
    let overhead = open.len().saturating_add(suffix.len());
    if let Some(primary_budget) = limit.checked_sub(overhead) {
        if primary.len() <= primary_budget {
            return format!("{open}{}{suffix}", sanitize_terminal_text(primary));
        }
        if primary_budget >= MAX_NOTE_BYTES {
            return format!("{open}{}{suffix}", shown_text(primary, primary_budget));
        }
    }
    truncate_parts(
        &[
            TextPart::Literal(open),
            TextPart::Untrusted(primary),
            TextPart::Literal(mid),
            TextPart::Untrusted(meta),
            TextPart::Literal(close),
        ],
        limit,
    )
}

fn format_prefixed_with_meta(
    open: &str,
    meta: &str,
    mid: &str,
    primary: &str,
    limit: usize,
) -> String {
    let clean_meta = shown_text(meta, MAX_TOOL_NAME_BYTES);
    let prefix = format!("{open}{clean_meta}{mid}");
    if let Some(primary_budget) = limit.checked_sub(prefix.len()) {
        if primary.len() <= primary_budget {
            return format!("{prefix}{}", sanitize_terminal_text(primary));
        }
        if primary_budget >= MAX_NOTE_BYTES {
            return format!("{prefix}{}", shown_text(primary, primary_budget));
        }
    }
    truncate_parts(
        &[
            TextPart::Literal(open),
            TextPart::Untrusted(meta),
            TextPart::Literal(mid),
            TextPart::Untrusted(primary),
        ],
        limit,
    )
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
            let lbl = label.as_deref().unwrap_or(blob_ref.as_str());
            format_labeled_with_meta("[artifact: ", lbl, " (", media_type, ")]", limit)
        }
        ContentBlock::Redacted { reason, .. } => {
            format_wrapped_text("[redacted: ", reason, "]", limit)
        }
        ContentBlock::ImageRef {
            blob_ref,
            media_type,
        } => format_labeled_with_meta("[image: ", blob_ref.as_str(), " (", media_type, ")]", limit),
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
    let close = format!(", {} bytes)", artifact.byte_size);
    format_labeled_with_meta(
        "",
        &artifact.name,
        " (",
        &artifact.media_type,
        &close,
        limit,
    )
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

#[cfg(test)]
mod tests {
    use oms_contracts::{
        BlobRef, ContentBlock, ContentDigest, EffectLifecycleState, LogicalCallId, ToolArtifact,
        ToolOutcome,
    };

    use super::*;

    fn empty_tool_view() -> ToolExecutionView {
        ToolExecutionView {
            logical_call_id: LogicalCallId::new(1),
            tool_name: "shell".to_owned(),
            state: EffectLifecycleState::Dispatched,
            progress_messages: Vec::new(),
            bytes_processed: None,
            total_bytes: None,
            output_text: Vec::new(),
            details_lines: Vec::new(),
            artifacts: Vec::new(),
            is_error: false,
            terminal_summary: None,
        }
    }

    #[test]
    fn wrapped_text_and_summary_never_exceed_limit_when_overhead_exceeds_budget() {
        let long_suffix = format!(" ({})]", "m".repeat(120));
        let prefix = "[artifact: ";
        let total_wrapped = prefix.len() + long_suffix.len();

        for limit in [0, 1, 10, 40, MAX_NOTE_BYTES - 1, MAX_NOTE_BYTES, 100, 125] {
            let out = format_wrapped_text(prefix, "", &long_suffix, limit);
            assert!(
                out.len() <= limit,
                "limit={limit}, len={}, out={out:?}",
                out.len()
            );
            if limit >= MAX_NOTE_BYTES {
                let shown_raw = limit - MAX_NOTE_BYTES;
                let expected_omitted = total_wrapped - shown_raw;
                assert!(
                    out.ends_with(&format!(
                        "\n… {expected_omitted} more bytes are stored but not shown."
                    )),
                    "limit={limit}, out={out:?}"
                );
            }
        }

        let long_prefix = "cancelled (non_execution_proven=false): ";
        for limit in [0, 1, 15, long_prefix.len() - 1] {
            let out = format_bounded_summary(long_prefix, "", limit);
            assert!(
                out.len() <= limit,
                "limit={limit}, len={}, out={out:?}",
                out.len()
            );
        }

        let very_long_prefix = format!("failed [{}] (retryable=false): ", "E".repeat(100));
        let out = format_bounded_summary(&very_long_prefix, "", 100);
        assert!(out.len() <= 100, "len={}, out={out:?}", out.len());
        let expected_omitted = very_long_prefix.len() - (100 - MAX_NOTE_BYTES);
        assert!(
            out.ends_with(&format!(
                "\n… {expected_omitted} more bytes are stored but not shown."
            )),
            "out={out:?}"
        );
    }

    #[test]
    fn wrapped_text_and_summary_report_true_omitted_bytes_even_when_ansi_shrinks_prefix() {
        // Case 1: summary with `detail_budget < MAX_NOTE_BYTES` and ANSI-heavy detail whose
        // `limit`-byte prefix shrinks below `limit` after sanitization.
        let prefix = "cancelled (non_execution_proven=false): ";
        let ansi_detail = format!("{}{}", "\x1b[31m".repeat(15), "r".repeat(500));
        let limit = 100;
        let out = format_bounded_summary(prefix, &ansi_detail, limit);
        assert!(out.len() <= limit, "len={}, out={out:?}", out.len());
        let expected_omitted = (prefix.len() + ansi_detail.len()) - (limit - MAX_NOTE_BYTES);
        assert!(
            out.ends_with(&format!(
                "\n… {expected_omitted} more bytes are stored but not shown."
            )),
            "expected {expected_omitted} omitted bytes, got {out:?}"
        );

        // Case 2: wrapped text where `prefix.len() < room`, `body_budget < MAX_NOTE_BYTES`, and
        // ANSI escapes inside the sliced body shrink it well below `limit`.
        let wrap_prefix = "[artifact: ";
        let wrap_suffix = " (application/vnd.custom-long-media-type)]";
        let ansi_body = format!("{}{}", "\x1b[31m".repeat(20), "a".repeat(500));
        let wrap_limit = 110;
        let wrapped = format_wrapped_text(wrap_prefix, &ansi_body, wrap_suffix, wrap_limit);
        assert!(
            wrapped.len() <= wrap_limit,
            "len={}, wrapped={wrapped:?}",
            wrapped.len()
        );
        let expected_wrap_omitted = (wrap_prefix.len() + ansi_body.len() + wrap_suffix.len())
            - (wrap_limit - MAX_NOTE_BYTES);
        assert!(
            wrapped.ends_with(&format!(
                "\n… {expected_wrap_omitted} more bytes are stored but not shown."
            )),
            "expected {expected_wrap_omitted} omitted bytes, got {wrapped:?}"
        );

        // Case 3: plain long detail in `budget < MAX_NOTE_BYTES` reports true total omitted bytes.
        let plain_detail = "d".repeat(500);
        let plain_out = format_bounded_summary(prefix, &plain_detail, limit);
        assert!(plain_out.len() <= limit);
        let expected_plain_omitted = (prefix.len() + plain_detail.len()) - (limit - MAX_NOTE_BYTES);
        assert!(
            plain_out.ends_with(&format!(
                "\n… {expected_plain_omitted} more bytes are stored but not shown."
            )),
            "expected {expected_plain_omitted} omitted bytes, got {plain_out:?}"
        );

        // Case 4: unterminated escape sequence in body never swallows the truncation note.
        let open_escape = format!("a\x1b]{}", "x".repeat(500));
        let safe = format_wrapped_text(wrap_prefix, &open_escape, wrap_suffix, wrap_limit);
        assert!(safe.len() <= wrap_limit);
        assert!(safe.starts_with("[artifact: a\n… "), "got {safe:?}");
        assert!(
            safe.ends_with(" more bytes are stored but not shown."),
            "got {safe:?}"
        );
    }

    #[test]
    fn artifact_and_failed_metadata_respect_tight_limits_without_double_truncation() {
        let artifact_block = ContentBlock::ArtifactRef {
            blob_ref: BlobRef::new("blob-1").expect("blob ref"),
            media_type: "m".repeat(500),
            label: Some(String::new()),
        };
        let artifact = ToolArtifact {
            name: String::new(),
            media_type: "m".repeat(500),
            blob_ref: BlobRef::new("blob-1").expect("blob ref"),
            digest: ContentDigest::sha256_of(b"artifact"),
            byte_size: 1_024,
        };

        for limit in [0, 12, MAX_NOTE_BYTES - 1, MAX_NOTE_BYTES, 100, 180] {
            let block_line = format_content_block(&artifact_block, limit);
            assert!(
                block_line.len() <= limit,
                "block limit={limit}, len={}, line={block_line:?}",
                block_line.len()
            );
            assert!(
                block_line.matches("more bytes are stored").count() <= 1,
                "double truncation note: {block_line:?}"
            );

            let art_line = format_artifact_line(&artifact, limit);
            assert!(
                art_line.len() <= limit,
                "artifact limit={limit}, len={}, line={art_line:?}",
                art_line.len()
            );
            assert!(
                art_line.matches("more bytes are stored").count() <= 1,
                "double truncation note: {art_line:?}"
            );

            for outcome in [
                ToolOutcome::Failed {
                    error_code: "E".repeat(500),
                    message: String::new(),
                    retryable: false,
                },
                ToolOutcome::Denied {
                    reason: String::new(),
                    hard_denial: true,
                },
                ToolOutcome::Cancelled {
                    reason: format!("{}{}", "\x1b[31m".repeat(15), "c".repeat(400)),
                    non_execution_proven: false,
                },
                ToolOutcome::OutcomeUnknown {
                    reason: String::new(),
                    last_observed_state: EffectLifecycleState::Dispatched,
                },
            ] {
                let mut view = empty_tool_view();
                apply_tool_outcome(&mut view, &outcome, OutcomeLimits::for_hydration(limit));
                let summary = view.terminal_summary.expect("outcome summary");
                assert!(
                    summary.len() <= limit,
                    "outcome={outcome:?}, limit={limit}, len={}, summary={summary:?}",
                    summary.len()
                );
                assert!(
                    summary.matches("more bytes are stored").count() <= 1,
                    "double truncation note: {summary:?}"
                );
            }
        }
    }
}
