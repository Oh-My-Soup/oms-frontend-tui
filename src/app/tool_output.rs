//! Display text for tool outcomes and structured tool details.

use std::collections::BTreeMap;

use oms_contracts::{ContentBlock, EffectLifecycleState, ToolOutcome, ToolOutput};
use serde_json::Value;

use super::ToolExecutionView;
use crate::tsp::{sanitize_json_value, sanitize_terminal_text};

pub(super) fn apply_tool_outcome(view: &mut ToolExecutionView, outcome: &ToolOutcome) {
    match outcome {
        ToolOutcome::Completed { output } => {
            view.state = EffectLifecycleState::Completed;
            view.is_error = output.is_error;
            view.output_text = extract_sanitized_content_blocks(output);
            view.details_lines = format_structured_details(&output.details_json);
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
    let clean = sanitize_json_value(details);
    let mut lines = Vec::new();
    format_value_lines(&clean, "", &mut lines);
    lines
}

fn format_value_lines(value: &Value, prefix: &str, out: &mut Vec<String>) {
    match value {
        Value::Null => {}
        Value::Bool(flag) => out.push(format!("{prefix}{flag}")),
        Value::Number(number) => out.push(format!("{prefix}{number}")),
        Value::String(text) => out.push(format!("{prefix}{text}")),
        Value::Array(items) => {
            for (idx, item) in items.iter().enumerate() {
                match item {
                    Value::Object(_) | Value::Array(_) => {
                        out.push(format!("{prefix}[{idx}]:"));
                        format_value_lines(item, &format!("{prefix}  "), out);
                    }
                    _ => out.push(format!("{prefix}- {}", scalar_display(item))),
                }
            }
        }
        Value::Object(map) => {
            // Collect into BTreeMap for deterministic key ordering in snapshots.
            let ordered: BTreeMap<&String, &Value> = map.iter().collect();
            for (key, child) in ordered {
                match child {
                    Value::Object(_) | Value::Array(_) => {
                        out.push(format!("{prefix}{key}:"));
                        format_value_lines(child, &format!("{prefix}  "), out);
                    }
                    _ => out.push(format!("{prefix}{key}: {}", scalar_display(child))),
                }
            }
        }
    }
}

fn scalar_display(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}
