//! Display text for tool outcomes and structured tool details.

use std::collections::BTreeMap;

use oms_contracts::{ContentBlock, EffectLifecycleState, ToolOutcome, ToolOutput};
use serde_json::Value;

use super::ToolExecutionView;
use crate::tsp::sanitize_terminal_text;

pub(super) fn apply_tool_outcome(
    view: &mut ToolExecutionView,
    outcome: &ToolOutcome,
    detail_limit: DetailLimit,
) {
    match outcome {
        ToolOutcome::Completed { output } => {
            view.state = EffectLifecycleState::Completed;
            view.is_error = output.is_error;
            view.output_text = extract_sanitized_content_blocks(output);
            view.details_lines = format_details_within(&output.details_json, detail_limit);
            view.artifacts = output
                .artifacts
                .iter()
                .map(|artifact| {
                    format!(
                        "{} ({}, {} bytes)",
                        sanitize_terminal_text(&artifact.name),
                        sanitize_terminal_text(&artifact.media_type),
                        artifact.byte_size
                    )
                })
                .collect();
            view.terminal_summary = Some(if output.is_error {
                "completed (error)".to_owned()
            } else {
                "completed".to_owned()
            });
        }
        ToolOutcome::Failed {
            error_code,
            message,
            retryable,
        } => {
            view.state = EffectLifecycleState::Failed;
            view.is_error = true;
            view.terminal_summary = Some(format!(
                "failed [{}] (retryable={}): {}",
                sanitize_terminal_text(error_code),
                retryable,
                sanitize_terminal_text(message)
            ));
        }
        ToolOutcome::Denied {
            reason,
            hard_denial,
        } => {
            view.state = EffectLifecycleState::Denied;
            view.is_error = true;
            view.terminal_summary = Some(format!(
                "denied (hard={}): {}",
                hard_denial,
                sanitize_terminal_text(reason)
            ));
        }
        ToolOutcome::Cancelled {
            reason,
            non_execution_proven,
        } => {
            view.state = EffectLifecycleState::Cancelled;
            view.is_error = false;
            view.terminal_summary = Some(format!(
                "cancelled (non_execution_proven={}): {}",
                non_execution_proven,
                sanitize_terminal_text(reason)
            ));
        }
        ToolOutcome::OutcomeUnknown {
            reason,
            last_observed_state,
        } => {
            view.state = EffectLifecycleState::OutcomeUnknown;
            view.is_error = true;
            view.terminal_summary = Some(format!(
                "outcome_unknown (last={:?}): {}",
                last_observed_state,
                sanitize_terminal_text(reason)
            ));
        }
    }
}

fn extract_sanitized_content_blocks(output: &ToolOutput) -> Vec<String> {
    let mut lines = Vec::new();
    for block in &output.content_blocks {
        match block {
            ContentBlock::Text { text } => {
                lines.push(sanitize_terminal_text(text));
            }
            ContentBlock::Reasoning { text, .. } => {
                lines.push(format!("[reasoning] {}", sanitize_terminal_text(text)));
            }
            ContentBlock::ArtifactRef {
                blob_ref,
                media_type,
                label,
            } => {
                let lbl = label.as_deref().map_or_else(
                    || sanitize_terminal_text(blob_ref.as_str()),
                    sanitize_terminal_text,
                );
                lines.push(format!(
                    "[artifact: {} ({})]",
                    lbl,
                    sanitize_terminal_text(media_type)
                ));
            }
            ContentBlock::Redacted { reason, .. } => {
                lines.push(format!("[redacted: {}]", sanitize_terminal_text(reason)));
            }
            ContentBlock::ImageRef {
                blob_ref,
                media_type,
            } => {
                lines.push(format!(
                    "[image: {} ({})]",
                    sanitize_terminal_text(blob_ref.as_str()),
                    sanitize_terminal_text(media_type)
                ));
            }
            ContentBlock::ToolCall(spec) => {
                lines.push(format!(
                    "[tool_call: {}]",
                    sanitize_terminal_text(&spec.tool_name)
                ));
            }
            ContentBlock::ToolResult(res) => {
                lines.push(format!(
                    "[tool_result: {}]",
                    sanitize_terminal_text(&res.tool_name)
                ));
            }
        }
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

    fn add_value(&mut self, value: &Value, prefix: &str) {
        match value {
            Value::Null => {}
            Value::Bool(_) | Value::Number(_) | Value::String(_) => {
                self.add_line(format!("{prefix}{}", scalar_display(value)));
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
                        _ => self.add_line(format!("{prefix}- {}", scalar_display(item))),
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
                    let key = sanitize_terminal_text(key);
                    match child {
                        Value::Object(_) | Value::Array(_) => {
                            self.add_line(format!("{prefix}{key}:"));
                            self.add_value(child, &format!("{prefix}  "));
                        }
                        _ => self.add_line(format!("{prefix}{key}: {}", scalar_display(child))),
                    }
                }
            }
        }
    }
}

fn scalar_display(value: &Value) -> String {
    match value {
        Value::String(text) => sanitize_terminal_text(text),
        other => other.to_string(),
    }
}
