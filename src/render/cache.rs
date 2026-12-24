//! Cache of rendered transcript entries, keyed by a full content fingerprint.

use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
    mem::discriminant,
};

use oms_contracts::TurnId;
use ratatui::text::Line;

use super::markdown_inline::EntryHyperlink;
use crate::{
    app::{CachedTranscriptEntry, NoticeLevel, ToolExecutionView, TranscriptRenderCacheInner},
    theme::OmsTheme,
};

/// Make sure that the cache holds the rows of an entry with the fingerprint `fp`.
pub(super) fn ensure_cached(
    cache: &mut TranscriptRenderCacheInner,
    entry_index: usize,
    fp: u64,
    render: impl FnOnce() -> (Vec<Line<'static>>, Vec<EntryHyperlink>),
) {
    if let Some(stored) = cache.entries.get(&entry_index) {
        if stored.fingerprint == fp {
            cache.hits = cache.hits.saturating_add(1);
            return;
        }
    }
    cache.misses = cache.misses.saturating_add(1);
    let (lines, hyperlinks) = render();
    cache.entries.insert(
        entry_index,
        CachedTranscriptEntry {
            fingerprint: fp,
            lines,
            hyperlinks,
        },
    );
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
    theme.md_link.hash(&mut hasher);
    theme.md_link_url.hash(&mut hasher);
    theme.md_code.hash(&mut hasher);
    theme.md_code_block.hash(&mut hasher);
    theme.md_code_block_border.hash(&mut hasher);
    theme.md_quote.hash(&mut hasher);
    theme.md_quote_border.hash(&mut hasher);
    theme.md_hr.hash(&mut hasher);
    theme.md_list_bullet.hash(&mut hasher);
    theme.syntax_comment.hash(&mut hasher);
    theme.syntax_keyword.hash(&mut hasher);
    theme.syntax_function.hash(&mut hasher);
    theme.syntax_variable.hash(&mut hasher);
    theme.syntax_string.hash(&mut hasher);
    theme.syntax_number.hash(&mut hasher);
    theme.syntax_type.hash(&mut hasher);
    hasher.finish()
}

pub(super) fn fingerprint_user(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    0u8.hash(&mut hasher);
    text.hash(&mut hasher);
    hasher.finish()
}

pub(super) fn fingerprint_assistant(
    turn_id: TurnId,
    text: &str,
    thinking: Option<&str>,
    completed: bool,
) -> u64 {
    let mut hasher = DefaultHasher::new();
    1u8.hash(&mut hasher);
    turn_id.as_u64().hash(&mut hasher);
    text.hash(&mut hasher);
    thinking.hash(&mut hasher);
    completed.hash(&mut hasher);
    hasher.finish()
}

pub(super) fn fingerprint_tool(tool: &ToolExecutionView) -> u64 {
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

pub(super) fn fingerprint_notice(level: NoticeLevel, code: &str, message: &str) -> u64 {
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
        BlobRef, ContentDigest, EngineEvent, LogicalCallId, SessionId, ToolArtifact, ToolOutcome,
        ToolOutput, ToolProgressUpdate, ToolResultBlock, TurnId,
    };
    use serde_json::json;

    use crate::{
        app::{NoticeLevel, ThinkingTrace, TranscriptEntry, TuiAppState},
        render::{buffer_to_string, render_oh_my_soup_to_test_buffer},
    };

    fn screen(state: &TuiAppState, width: u16, height: u16) -> String {
        buffer_to_string(&render_oh_my_soup_to_test_buffer(state, width, height))
    }

    #[test]
    fn cached_entries_reuse_unchanged_rows_and_invalidate_on_state_updates() {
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

        let _ = screen(&state, 80, 24);
        assert_eq!(state.render_cache_stats(), (0, 3));

        // Repeated render hits every cached entry.
        let _ = screen(&state, 80, 24);
        assert_eq!(state.render_cache_stats(), (3, 3));

        // Updating thinking trace invalidates only the assistant entry.
        state.push_assistant_thinking(turn_id, " expanded", 3);
        let snap = screen(&state, 80, 24);
        assert!(snap.contains("thought expanded"), "{snap}");
        assert_eq!(state.render_cache_stats(), (5, 4));
    }

    #[test]
    fn render_cache_invalidates_on_in_place_interior_string_mutations() {
        let mut state = TuiAppState::oh_my_soup();
        state.chrome.show_welcome = false;
        state.chrome.show_thinking = true;
        let session_id = SessionId::initial();
        let turn_id = TurnId::initial();

        // Strings >16 bytes where prefix (first 8) and suffix (last 8) stay unchanged.
        state.push_user_message("01234567_OLD_USER_89abcdef");
        state.apply_event(&EngineEvent::AssistantTextDelta {
            session_id,
            turn_id,
            delta: "01234567_OLD_ASST_89abcdef".to_owned(),
        });
        state.push_assistant_thinking(turn_id, "01234567_OLD_THNK_89abcdef", 4);
        state.push_notice(NoticeLevel::Info, "CODE", "01234567_OLD_NOTE_89abcdef");

        let before = screen(&state, 80, 30);
        assert!(before.contains("OLD_USER"), "{before}");
        assert!(before.contains("OLD_ASST"), "{before}");
        assert!(before.contains("OLD_THNK"), "{before}");
        assert!(before.contains("OLD_NOTE"), "{before}");

        // Mutate interior bytes in place without reallocating or changing length/head/tail.
        if let TranscriptEntry::User { text } = &mut state.transcript[0] {
            let ptr = text.as_ptr();
            text.replace_range(9..17, "NEW_USER");
            assert_eq!(text.as_ptr(), ptr);
        } else {
            panic!("expected user entry");
        }
        if let TranscriptEntry::Assistant { text, .. } = &mut state.transcript[1] {
            let ptr = text.as_ptr();
            text.replace_range(9..17, "NEW_ASST");
            assert_eq!(text.as_ptr(), ptr);
        } else {
            panic!("expected assistant entry");
        }
        if let Some(trace) = state.thinking_traces.get_mut(&turn_id) {
            let ptr = trace.thinking_text.as_ptr();
            trace.thinking_text.replace_range(9..17, "NEW_THNK");
            assert_eq!(trace.thinking_text.as_ptr(), ptr);
        } else {
            panic!("expected thinking trace");
        }
        if let TranscriptEntry::Notice { message, .. } = &mut state.transcript[2] {
            let ptr = message.as_ptr();
            message.replace_range(9..17, "NEW_NOTE");
            assert_eq!(message.as_ptr(), ptr);
        } else {
            panic!("expected notice entry");
        }

        let after = screen(&state, 80, 30);
        assert!(after.contains("NEW_USER"), "{after}");
        assert!(after.contains("NEW_ASST"), "{after}");
        assert!(after.contains("NEW_THNK"), "{after}");
        assert!(after.contains("NEW_NOTE"), "{after}");
        assert!(!after.contains("OLD_"), "{after}");
    }

    #[test]
    fn render_cache_invalidates_on_in_place_tool_vector_element_mutations() {
        let mut state = TuiAppState::oh_my_soup();
        state.chrome.show_welcome = false;
        state.chrome.expanded = true;
        let session_id = SessionId::initial();
        let turn_id = TurnId::initial();
        let call_id = LogicalCallId::new(1);

        state.apply_event(&EngineEvent::ToolProgress(ToolProgressUpdate {
            logical_call_id: call_id,
            message: "01234567_OLD_PROG_89abcdef".to_owned(),
            bytes_processed: None,
            total_bytes: None,
        }));
        state.apply_event(&EngineEvent::ToolCallFinished {
            session_id,
            turn_id,
            result: ToolResultBlock {
                logical_call_id: call_id,
                provider_call_id: None,
                provider_item_id: None,
                tool_name: "shell".to_owned(),
                outcome: ToolOutcome::Completed {
                    output: ToolOutput {
                        content_blocks: vec![oms_contracts::ContentBlock::Text {
                            text: "01234567_OLD_OUTP_89abcdef".to_owned(),
                        }],
                        details_json: json!({ "k": "01234567_OLD_DETL_89abcdef" }),
                        is_error: false,
                        artifacts: vec![ToolArtifact {
                            name: "01234567_OLD_ARTF_89abcdef".to_owned(),
                            media_type: "text/plain".to_owned(),
                            blob_ref: BlobRef::new("blob-1").expect("blob ref"),
                            digest: ContentDigest::sha256_of(b"artifact"),
                            byte_size: 42,
                        }],
                    },
                },
            },
        });

        let before = screen(&state, 80, 30);
        for token in ["OLD_PROG", "OLD_OUTP", "OLD_DETL", "OLD_ARTF"] {
            assert!(before.contains(token), "{token}:\n{before}");
        }

        // Mutate each Vec element in place without changing any Vec pointer or length.
        let TranscriptEntry::Tool(view) = &mut state.transcript[0] else {
            panic!("expected tool entry");
        };
        let prog_ptr = view.progress_messages.as_ptr();
        let out_ptr = view.output_text.as_ptr();
        let det_ptr = view.details_lines.as_ptr();
        let art_ptr = view.artifacts.as_ptr();

        view.progress_messages[0].replace_range(9..17, "NEW_PROG");
        view.output_text[0].replace_range(9..17, "NEW_OUTP");
        view.details_lines[0] = view.details_lines[0].replace("OLD_DETL", "NEW_DETL");
        view.artifacts[0] = view.artifacts[0].replace("OLD_ARTF", "NEW_ARTF");

        assert_eq!(view.progress_messages.as_ptr(), prog_ptr);
        assert_eq!(view.output_text.as_ptr(), out_ptr);
        assert_eq!(view.details_lines.as_ptr(), det_ptr);
        assert_eq!(view.artifacts.as_ptr(), art_ptr);

        let after = screen(&state, 80, 30);
        for token in ["NEW_PROG", "NEW_OUTP", "NEW_DETL", "NEW_ARTF"] {
            assert!(after.contains(token), "{token}:\n{after}");
        }
        assert!(!after.contains("OLD_"), "{after}");
    }

    #[test]
    fn render_cache_invalidates_after_direct_transcript_and_thinking_replacements() {
        let mut state = TuiAppState::oh_my_soup();
        state.chrome.show_welcome = false;
        state.chrome.show_thinking = true;
        let session_id = SessionId::initial();
        let turn_id = TurnId::new(7);

        state.push_user_message("first prompt");
        state.apply_event(&EngineEvent::AssistantTextDelta {
            session_id,
            turn_id,
            delta: "first answer".to_owned(),
        });
        state.push_assistant_thinking(turn_id, "first thought", 3);
        let initial = screen(&state, 80, 24);
        assert!(initial.contains("first prompt"), "{initial}");
        assert!(initial.contains("first thought"), "{initial}");

        // Direct clear + external push on `pub transcript` and direct overwrite on `pub thinking_traces`.
        state.transcript.clear();
        state.transcript.push(TranscriptEntry::User {
            text: "second prompt".to_owned(),
        });
        state.transcript.push(TranscriptEntry::Assistant {
            turn_id,
            text: "second answer".to_owned(),
            completed: true,
            finish_reason: None,
        });
        state.thinking_traces.insert(
            turn_id,
            ThinkingTrace {
                thinking_text: "replaced external thought".to_owned(),
                tokens: 5,
            },
        );
        let after_clear = screen(&state, 80, 24);
        assert!(after_clear.contains("second prompt"), "{after_clear}");
        assert!(after_clear.contains("second answer"), "{after_clear}");
        assert!(
            after_clear.contains("replaced external thought"),
            "{after_clear}"
        );
        assert!(!after_clear.contains("first prompt"), "{after_clear}");
        assert!(!after_clear.contains("first thought"), "{after_clear}");

        // Direct pop / truncate / remove followed by external push.
        state.transcript.pop();
        state.transcript.push(TranscriptEntry::User {
            text: "third prompt".to_owned(),
        });
        state.transcript.push(TranscriptEntry::User {
            text: "fourth prompt".to_owned(),
        });
        let _ = screen(&state, 80, 24);

        state.transcript.truncate(1);
        state.transcript.push(TranscriptEntry::User {
            text: "fifth prompt".to_owned(),
        });
        let after_truncate = screen(&state, 80, 24);
        assert!(after_truncate.contains("fifth prompt"), "{after_truncate}");
        assert!(!after_truncate.contains("third prompt"), "{after_truncate}");

        state.transcript.remove(0);
        let after_remove = screen(&state, 80, 24);
        assert!(after_remove.contains("fifth prompt"), "{after_remove}");
        assert!(!after_remove.contains("second prompt"), "{after_remove}");
    }
}
