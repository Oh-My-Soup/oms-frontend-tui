//! Cache of rendered transcript entries, keyed by a fingerprint of their content.

use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
};

use oms_contracts::TurnId;
use ratatui::text::Line;

use crate::{
    app::{NoticeLevel, ToolExecutionView, TranscriptRenderCacheInner},
    theme::OmsTheme,
};

pub(super) fn cache_lookup(
    cache: Option<&mut TranscriptRenderCacheInner>,
    entry_index: usize,
    fp: u64,
) -> Option<Vec<Line<'static>>> {
    let cache = cache?;
    if let Some((stored_fp, lines)) = cache.entries.get(&entry_index) {
        if *stored_fp == fp {
            cache.hits = cache.hits.saturating_add(1);
            return Some(lines.clone());
        }
    }
    None
}

pub(super) fn cache_store(
    cache: Option<&mut TranscriptRenderCacheInner>,
    entry_index: usize,
    fp: u64,
    lines: &[Line<'static>],
) {
    if let Some(cache) = cache {
        cache.misses = cache.misses.saturating_add(1);
        cache.entries.insert(entry_index, (fp, lines.to_vec()));
    }
}

pub(super) fn fingerprint_theme(theme: &OmsTheme) -> u64 {
    let mut hasher = DefaultHasher::new();
    theme.name.hash(&mut hasher);
    theme.symbol_preset.hash(&mut hasher);
    theme.terminal_bg.hash(&mut hasher);
    theme.terminal_fg.hash(&mut hasher);
    theme.accent.hash(&mut hasher);
    theme.border.hash(&mut hasher);
    theme.border_accent.hash(&mut hasher);
    theme.success.hash(&mut hasher);
    theme.error.hash(&mut hasher);
    theme.warning.hash(&mut hasher);
    theme.muted.hash(&mut hasher);
    theme.dim.hash(&mut hasher);
    theme.text.hash(&mut hasher);
    theme.thinking_text.hash(&mut hasher);
    theme.user_message_bg.hash(&mut hasher);
    theme.user_message_text.hash(&mut hasher);
    theme.tool_pending_bg.hash(&mut hasher);
    theme.tool_success_bg.hash(&mut hasher);
    theme.tool_error_bg.hash(&mut hasher);
    theme.tool_output.hash(&mut hasher);
    theme.tool_diff_added.hash(&mut hasher);
    theme.tool_diff_removed.hash(&mut hasher);
    theme.md_heading.hash(&mut hasher);
    theme.md_code.hash(&mut hasher);
    theme.md_code_block.hash(&mut hasher);
    theme.md_code_block_border.hash(&mut hasher);
    theme.md_quote.hash(&mut hasher);
    theme.md_quote_border.hash(&mut hasher);
    theme.md_hr.hash(&mut hasher);
    theme.md_list_bullet.hash(&mut hasher);
    theme.syntax_comment.hash(&mut hasher);
    theme.syntax_keyword.hash(&mut hasher);
    theme.syntax_string.hash(&mut hasher);
    hasher.finish()
}

pub(super) fn fingerprint_user(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    0u8.hash(&mut hasher);
    text.hash(&mut hasher);
    hasher.finish()
}

pub(super) fn fingerprint_assistant(turn_id: TurnId, text: &str, thinking: Option<&str>) -> u64 {
    let mut hasher = DefaultHasher::new();
    1u8.hash(&mut hasher);
    turn_id.as_u64().hash(&mut hasher);
    text.hash(&mut hasher);
    thinking.hash(&mut hasher);
    hasher.finish()
}

pub(super) fn fingerprint_tool(tool: &ToolExecutionView) -> u64 {
    let mut hasher = DefaultHasher::new();
    2u8.hash(&mut hasher);
    tool.logical_call_id.as_u64().hash(&mut hasher);
    tool.tool_name.hash(&mut hasher);
    format!("{:?}", tool.state).hash(&mut hasher);
    tool.progress_messages.hash(&mut hasher);
    tool.bytes_processed.hash(&mut hasher);
    tool.total_bytes.hash(&mut hasher);
    tool.output_text.hash(&mut hasher);
    tool.details_lines.hash(&mut hasher);
    tool.artifacts.hash(&mut hasher);
    tool.is_error.hash(&mut hasher);
    tool.terminal_summary.hash(&mut hasher);
    hasher.finish()
}

pub(super) fn fingerprint_notice(level: NoticeLevel, code: &str, message: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    3u8.hash(&mut hasher);
    (level == NoticeLevel::Error).hash(&mut hasher);
    code.hash(&mut hasher);
    message.hash(&mut hasher);
    hasher.finish()
}
