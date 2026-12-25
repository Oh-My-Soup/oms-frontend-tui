//! Consecutive `read_file` tool-call group collapsing (`ReadGroupCollapse`).

use std::fmt::Write as _;

use oms_contracts::EffectLifecycleState;

use crate::{
    app::{ToolExecutionView, TranscriptEntry},
    tsp::sanitize_single_line,
};

/// Collapsed summary of two or more consecutive completed `read_file` tool calls.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadGroupCollapse {
    /// Indices into `TuiAppState::transcript` covered by this group.
    pub entry_indices: Vec<usize>,
    /// Extracted file paths (or fallback call IDs) read by this group.
    pub paths: Vec<String>,
    /// Total output lines across all collapsed reads.
    pub total_lines: usize,
    /// Total processed bytes reported across all collapsed reads.
    pub total_bytes: u64,
    /// Number of failed/error reads inside the group.
    pub error_count: usize,
}

impl ReadGroupCollapse {
    /// Human-readable one-line header summary (e.g. `"Read 4 files (a.rs, b.rs, +2 more) · 120 lines"`).
    pub fn summary_headline(&self) -> String {
        let count = self.entry_indices.len();
        let preview_paths: Vec<&str> = self.paths.iter().take(3).map(String::as_str).collect();
        let remaining = self.paths.len().saturating_sub(preview_paths.len());
        let list = if preview_paths.is_empty() {
            String::new()
        } else if remaining > 0 {
            format!(" ({}, +{remaining} more)", preview_paths.join(", "))
        } else {
            format!(" ({})", preview_paths.join(", "))
        };
        let mut out = format!("Read {count} files{list}");
        if self.total_lines > 0 {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "writing to an in-memory String cannot fail"
            )]
            let _ = write!(out, " · {} lines", self.total_lines);
        }
        if self.error_count > 0 {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "writing to an in-memory String cannot fail"
            )]
            let _ = write!(out, " · {} errors", self.error_count);
        }
        out
    }
}

/// Partitioned transcript item for rendering: either a single transcript entry or a collapsed
/// run of consecutive `read_file` entries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TranscriptGroupItem {
    Single(usize),
    ReadGroup(ReadGroupCollapse),
}

/// Collapse runs of 2 or more consecutive completed `read_file` entries when `enabled` is `true`.
///
/// Single `read_file` calls and pending/in-flight calls always remain `TranscriptGroupItem::Single`
/// so live spinners and Wave 1 single-tool snapshots render untouched.
pub fn collapse_consecutive_reads(
    entries: &[TranscriptEntry],
    enabled: bool,
) -> Vec<TranscriptGroupItem> {
    if !enabled {
        return (0..entries.len())
            .map(TranscriptGroupItem::Single)
            .collect();
    }

    let mut out = Vec::with_capacity(entries.len());
    let mut idx = 0usize;
    while idx < entries.len() {
        if entries.get(idx).is_some_and(is_collapsible_completed_read) {
            let run_start = idx;
            while entries.get(idx).is_some_and(is_collapsible_completed_read) {
                idx += 1;
            }
            let run_len = idx - run_start;
            if run_len >= 2 {
                let mut indices = Vec::with_capacity(run_len);
                let mut paths = Vec::with_capacity(run_len);
                let mut total_lines = 0usize;
                let mut total_bytes = 0u64;
                let mut error_count = 0usize;

                for entry_idx in run_start..idx {
                    indices.push(entry_idx);
                    if let Some(TranscriptEntry::Tool(tool)) = entries.get(entry_idx) {
                        paths.push(extract_read_path(tool));
                        let lines: usize = tool
                            .output_text
                            .iter()
                            .map(|chunk| chunk.split('\n').count())
                            .sum();
                        total_lines = total_lines.saturating_add(lines);
                        total_bytes = total_bytes.saturating_add(tool.bytes_processed.unwrap_or(0));
                        if tool.is_error
                            || matches!(
                                tool.state,
                                EffectLifecycleState::Failed | EffectLifecycleState::Denied
                            )
                        {
                            error_count = error_count.saturating_add(1);
                        }
                    }
                }
                out.push(TranscriptGroupItem::ReadGroup(ReadGroupCollapse {
                    entry_indices: indices,
                    paths,
                    total_lines,
                    total_bytes,
                    error_count,
                }));
            } else {
                out.push(TranscriptGroupItem::Single(run_start));
            }
        } else {
            out.push(TranscriptGroupItem::Single(idx));
            idx += 1;
        }
    }
    out
}

fn is_collapsible_completed_read(entry: &TranscriptEntry) -> bool {
    let TranscriptEntry::Tool(tool) = entry else {
        return false;
    };
    if tool.is_error
        || !matches!(
            tool.state,
            EffectLifecycleState::Completed | EffectLifecycleState::Recorded
        )
    {
        return false;
    }
    let name = tool.tool_name.trim().to_ascii_lowercase();
    matches!(
        name.as_str(),
        "read_file" | "read" | "file_read" | "view_file"
    )
}

fn extract_read_path(tool: &ToolExecutionView) -> String {
    for line in &tool.details_lines {
        if let Some((lhs, rhs)) = line.split_once(':') {
            let key = lhs.trim();
            if key.eq_ignore_ascii_case("path")
                || key.eq_ignore_ascii_case("file_path")
                || key.eq_ignore_ascii_case("file")
            {
                let cleaned = sanitize_single_line(rhs.trim().trim_matches('"'));
                if !cleaned.is_empty() {
                    return cleaned;
                }
            }
        }
    }
    if let Some(summary) = tool.terminal_summary.as_deref() {
        let cleaned = sanitize_single_line(summary);
        if !cleaned.is_empty() && cleaned != "completed" {
            return cleaned;
        }
    }
    format!("#{}", tool.logical_call_id.as_u64())
}
