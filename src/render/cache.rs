//! Cache of rendered transcript entries, keyed by O(1) mutation generations with fingerprint
//! fallback for entries mutated outside [`TuiAppState`] methods.

use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
    mem::discriminant,
};

use oms_contracts::TurnId;
use ratatui::text::Line;

use crate::{
    app::{EntryCacheKey, NoticeLevel, ToolExecutionView, TranscriptRenderCacheInner, TuiAppState},
    theme::OmsTheme,
};

/// Make sure that the cache holds the rows of an entry matching `key`.
pub(super) fn ensure_cached(
    cache: &mut TranscriptRenderCacheInner,
    entry_index: usize,
    key: EntryCacheKey,
    render: impl FnOnce() -> Vec<Line<'static>>,
) {
    if let Some((stored_key, _)) = cache.entries.get(&entry_index) {
        if *stored_key == key {
            cache.hits = cache.hits.saturating_add(1);
            return;
        }
    }
    cache.misses = cache.misses.saturating_add(1);
    cache.entries.insert(entry_index, (key, render()));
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

pub(super) fn cache_key_user(state: &TuiAppState, entry_index: usize, text: &str) -> EntryCacheKey {
    match state.transcript_entry_generation(entry_index) {
        Some(generation) => EntryCacheKey::Tracked {
            generation,
            auxiliary: None,
            shape: shape_user(text),
        },
        None => EntryCacheKey::Fingerprint(fingerprint_user(text)),
    }
}

pub(super) fn cache_key_assistant(
    state: &TuiAppState,
    entry_index: usize,
    turn_id: TurnId,
    text: &str,
    thinking: Option<&str>,
) -> EntryCacheKey {
    let Some(generation) = state.transcript_entry_generation(entry_index) else {
        return EntryCacheKey::Fingerprint(fingerprint_assistant(turn_id, text, thinking));
    };
    let auxiliary = match thinking {
        Some(_) => match state.thinking_trace_generation(turn_id) {
            Some(thought_gen) => Some(thought_gen),
            None => {
                return EntryCacheKey::Fingerprint(fingerprint_assistant(turn_id, text, thinking));
            }
        },
        None => None,
    };
    EntryCacheKey::Tracked {
        generation,
        auxiliary,
        shape: shape_assistant(turn_id, text, thinking),
    }
}

pub(super) fn cache_key_tool(
    state: &TuiAppState,
    entry_index: usize,
    tool: &ToolExecutionView,
) -> EntryCacheKey {
    match state.transcript_entry_generation(entry_index) {
        Some(generation) => EntryCacheKey::Tracked {
            generation,
            auxiliary: None,
            shape: shape_tool(tool),
        },
        None => EntryCacheKey::Fingerprint(fingerprint_tool(tool)),
    }
}

pub(super) fn cache_key_notice(
    state: &TuiAppState,
    entry_index: usize,
    level: NoticeLevel,
    code: &str,
    message: &str,
) -> EntryCacheKey {
    match state.transcript_entry_generation(entry_index) {
        Some(generation) => EntryCacheKey::Tracked {
            generation,
            auxiliary: None,
            shape: shape_notice(level, code, message),
        },
        None => EntryCacheKey::Fingerprint(fingerprint_notice(level, code, message)),
    }
}

fn shape_str(text: &str) -> (usize, usize, &[u8], &[u8]) {
    let bytes = text.as_bytes();
    let head = bytes.get(..bytes.len().min(8)).unwrap_or_default();
    let tail = bytes
        .get(bytes.len().saturating_sub(8)..)
        .unwrap_or_default();
    (text.as_ptr().addr(), text.len(), head, tail)
}

fn shape_vec(items: &[String]) -> (usize, usize) {
    (items.as_ptr().addr(), items.len())
}

fn shape_user(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    0u8.hash(&mut hasher);
    shape_str(text).hash(&mut hasher);
    hasher.finish()
}

fn shape_assistant(turn_id: TurnId, text: &str, thinking: Option<&str>) -> u64 {
    let mut hasher = DefaultHasher::new();
    1u8.hash(&mut hasher);
    turn_id.as_u64().hash(&mut hasher);
    shape_str(text).hash(&mut hasher);
    thinking.map(shape_str).hash(&mut hasher);
    hasher.finish()
}

fn shape_tool(tool: &ToolExecutionView) -> u64 {
    let mut hasher = DefaultHasher::new();
    2u8.hash(&mut hasher);
    tool.logical_call_id.as_u64().hash(&mut hasher);
    discriminant(&tool.state).hash(&mut hasher);
    shape_str(&tool.tool_name).hash(&mut hasher);
    shape_vec(&tool.progress_messages).hash(&mut hasher);
    tool.bytes_processed.hash(&mut hasher);
    tool.total_bytes.hash(&mut hasher);
    shape_vec(&tool.output_text).hash(&mut hasher);
    shape_vec(&tool.details_lines).hash(&mut hasher);
    shape_vec(&tool.artifacts).hash(&mut hasher);
    tool.is_error.hash(&mut hasher);
    tool.terminal_summary
        .as_deref()
        .map(shape_str)
        .hash(&mut hasher);
    hasher.finish()
}

fn shape_notice(level: NoticeLevel, code: &str, message: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    3u8.hash(&mut hasher);
    level.hash(&mut hasher);
    shape_str(code).hash(&mut hasher);
    shape_str(message).hash(&mut hasher);
    hasher.finish()
}

fn fingerprint_user(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    0u8.hash(&mut hasher);
    text.hash(&mut hasher);
    hasher.finish()
}

fn fingerprint_assistant(turn_id: TurnId, text: &str, thinking: Option<&str>) -> u64 {
    let mut hasher = DefaultHasher::new();
    1u8.hash(&mut hasher);
    turn_id.as_u64().hash(&mut hasher);
    text.hash(&mut hasher);
    thinking.hash(&mut hasher);
    hasher.finish()
}

fn fingerprint_tool(tool: &ToolExecutionView) -> u64 {
    let mut hasher = DefaultHasher::new();
    2u8.hash(&mut hasher);
    tool.logical_call_id.as_u64().hash(&mut hasher);
    tool.tool_name.hash(&mut hasher);
    discriminant(&tool.state).hash(&mut hasher);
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

fn fingerprint_notice(level: NoticeLevel, code: &str, message: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    3u8.hash(&mut hasher);
    level.hash(&mut hasher);
    code.hash(&mut hasher);
    message.hash(&mut hasher);
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use oms_contracts::{
        EngineEvent, LogicalCallId, SessionId, ToolOutcome, ToolOutput, ToolResultBlock, TurnId,
    };

    use super::*;
    use crate::{
        app::{ThinkingTrace, TranscriptEntry},
        render::{buffer_to_string, render_oh_my_soup_to_test_buffer},
    };

    #[test]
    fn tracked_entries_use_generation_keys_and_invalidate_on_mutation() {
        let mut state = TuiAppState::oh_my_soup();
        state.chrome.show_welcome = false;
        let session_id = SessionId::initial();
        let turn_id = TurnId::initial();
        let call_id = LogicalCallId::new(1);

        state.push_user_message("hello");
        state.apply_event(&EngineEvent::ToolCallFinished {
            session_id,
            turn_id,
            result: ToolResultBlock {
                logical_call_id: call_id,
                provider_call_id: None,
                provider_item_id: None,
                tool_name: "shell".to_owned(),
                outcome: ToolOutcome::Completed {
                    output: ToolOutput::text("first output"),
                },
            },
        });
        state.push_assistant_thinking(turn_id, "thought", 2);
        state.chrome.show_thinking = true;

        let _ = render_oh_my_soup_to_test_buffer(&state, 80, 24);
        {
            let guard = state.render_cache.inner.lock().expect("cache lock");
            for index in 0..3 {
                assert!(
                    matches!(
                        guard.entries.get(&index).map(|(key, _)| *key),
                        Some(EntryCacheKey::Tracked { .. })
                    ),
                    "entry {index} should use O(1) tracked generation key"
                );
            }
        }
        assert_eq!(state.render_cache_stats(), (0, 3));

        // Repeated render hits every tracked entry in O(1).
        let _ = render_oh_my_soup_to_test_buffer(&state, 80, 24);
        assert_eq!(state.render_cache_stats(), (3, 3));

        // Updating thinking trace bumps only the assistant entry's auxiliary generation.
        state.push_assistant_thinking(turn_id, " expanded", 3);
        let snap = buffer_to_string(&render_oh_my_soup_to_test_buffer(&state, 80, 24));
        assert!(snap.contains("thought expanded"), "{snap}");
        assert_eq!(state.render_cache_stats(), (5, 4));

        // Direct external push onto `pub transcript` falls back to content fingerprinting cleanly.
        state.transcript.push(TranscriptEntry::User {
            text: "direct push".to_owned(),
        });
        let snap = buffer_to_string(&render_oh_my_soup_to_test_buffer(&state, 80, 24));
        assert!(snap.contains("direct push"), "{snap}");
        {
            let guard = state.render_cache.inner.lock().expect("cache lock");
            assert!(matches!(
                guard.entries.get(&3).map(|(key, _)| *key),
                Some(EntryCacheKey::Fingerprint(_))
            ));
        }

        // Direct external `thinking_traces` insertion falls back safely too.
        let other_turn = TurnId::new(9);
        state.apply_event(&EngineEvent::AssistantTextDelta {
            session_id,
            turn_id: other_turn,
            delta: "reply".to_owned(),
        });
        state.thinking_traces.insert(
            other_turn,
            ThinkingTrace {
                thinking_text: "external thought".to_owned(),
                tokens: 4,
            },
        );
        let snap = buffer_to_string(&render_oh_my_soup_to_test_buffer(&state, 80, 30));
        assert!(snap.contains("external thought"), "{snap}");
    }
}
