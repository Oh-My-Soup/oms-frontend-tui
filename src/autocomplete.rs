//! Unified autocomplete coordinator combining `/` fuzzy slash commands,
//! `#` prompt actions / `#<num>` refs, and `:emoji:` shortcodes.

mod emoji;
mod prompt_actions;

pub use self::{
    emoji::{
        ActiveEmojiQuery, EMOJI_SHORTCODES, EmojiSuggestion, emoji_suggestions,
        lookup_emoji_shortcode, parse_emoji_at_cursor, try_inline_emoji_replace,
    },
    prompt_actions::{
        ActiveHashQuery, HashSuggestion, PromptActionKind, RefCandidate, hash_suggestions,
        parse_hash_at_cursor,
    },
};
use crate::slash::{
    FrecencyTracker, PopupEntry, SlashBadgeContext, slash_popup_entries_with_context,
};

/// Active completion popup family.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionPopupKind {
    Slash,
    PromptAction,
    Emoji,
}

/// Semantic kind of one unified completion suggestion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SuggestionKind {
    Slash,
    PromptAction(PromptActionKind),
    Emoji { glyph: &'static str },
}

/// One unified completion suggestion displayed in the composer popup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutocompleteSuggestion {
    pub label: String,
    pub completion: String,
    pub replace_start: usize,
    pub replace_end: usize,
    pub unicode_glyph: &'static str,
    pub ascii_glyph: &'static str,
    pub description: String,
    pub badge: Option<String>,
    pub opens_sub_options: bool,
    pub kind: SuggestionKind,
}

impl AutocompleteSuggestion {
    /// Convert into a legacy [`PopupEntry`] for rendering compatibility.
    pub fn to_popup_entry(&self) -> PopupEntry {
        PopupEntry {
            label: self.label.clone(),
            completion: self.completion.clone(),
            unicode_glyph: self.unicode_glyph,
            ascii_glyph: self.ascii_glyph,
            description: self.description.clone(),
            badge: self.badge.clone(),
            opens_sub_options: self.opens_sub_options,
        }
    }
}

/// Complete live snapshot of the active completion popup for the current draft + caret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveCompletionPopup {
    pub kind: CompletionPopupKind,
    pub items: Vec<AutocompleteSuggestion>,
}

/// Host-provided autocomplete datasets (`#<num>` refs).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AutocompleteCatalog {
    pub refs: Vec<RefCandidate>,
}

/// Resolve the active completion popup for `text` at `cursor_byte`.
///
/// Priority order:
/// 1. Leading single-line `/` slash commands (fuzzy + description + frecency + dynamic badges)
/// 2. `#` prompt actions (`#copy`, `#undo`, `#start`, `#end`) and `#<num>` refs
/// 3. `:emoji:` shortcodes
pub fn resolve_completion_popup(
    text: &str,
    cursor_byte: usize,
    catalog: &AutocompleteCatalog,
    badge_ctx: &SlashBadgeContext,
    frecency: &FrecencyTracker,
) -> Option<ActiveCompletionPopup> {
    // 1. Leading single-line `/` slash popup
    if text.starts_with('/') && !text.contains('\n') {
        let entries = slash_popup_entries_with_context(text, badge_ctx, frecency);
        if !entries.is_empty() {
            let items = entries
                .into_iter()
                .map(|entry| AutocompleteSuggestion {
                    label: entry.label,
                    completion: entry.completion,
                    replace_start: 0,
                    replace_end: text.len(),
                    unicode_glyph: entry.unicode_glyph,
                    ascii_glyph: entry.ascii_glyph,
                    description: entry.description,
                    badge: entry.badge,
                    opens_sub_options: entry.opens_sub_options,
                    kind: SuggestionKind::Slash,
                })
                .collect();
            return Some(ActiveCompletionPopup {
                kind: CompletionPopupKind::Slash,
                items,
            });
        }
    }

    // 2. `#` prompt actions & `#<num>` refs
    if let Some(hash_query) = parse_hash_at_cursor(text, cursor_byte) {
        let items = hash_suggestions(&hash_query, &catalog.refs);
        if !items.is_empty() {
            let mapped = items
                .into_iter()
                .map(|item| AutocompleteSuggestion {
                    label: item.label,
                    completion: item.completion,
                    replace_start: hash_query.token_start,
                    replace_end: hash_query.token_end,
                    unicode_glyph: item.unicode_glyph,
                    ascii_glyph: item.ascii_glyph,
                    description: item.description,
                    badge: None,
                    opens_sub_options: false,
                    kind: SuggestionKind::PromptAction(item.kind),
                })
                .collect();
            return Some(ActiveCompletionPopup {
                kind: CompletionPopupKind::PromptAction,
                items: mapped,
            });
        }
    }

    // 3. `:emoji:` shortcode completion
    if let Some(emoji_query) = parse_emoji_at_cursor(text, cursor_byte) {
        let items = emoji_suggestions(&emoji_query);
        if !items.is_empty() {
            let mapped = items
                .into_iter()
                .map(|item| AutocompleteSuggestion {
                    label: format!(":{}:", item.shortcode),
                    completion: item.glyph.to_owned(),
                    replace_start: emoji_query.token_start,
                    replace_end: emoji_query.token_end,
                    unicode_glyph: item.glyph,
                    ascii_glyph: "[:]",
                    description: format!("Insert {}", item.glyph),
                    badge: None,
                    opens_sub_options: false,
                    kind: SuggestionKind::Emoji { glyph: item.glyph },
                })
                .collect();
            return Some(ActiveCompletionPopup {
                kind: CompletionPopupKind::Emoji,
                items: mapped,
            });
        }
    }

    None
}
