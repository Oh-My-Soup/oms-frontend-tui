//! Unified autocomplete coordinator combining `/` fuzzy slash commands, mid-prompt `/skill:`,
//! `@` mentions (`@files`, `@m:`, `@chat:`, `@git:`, `@int:`, `@ssh:`, `@s:`),
//! `#` prompt actions / `#<num>` refs, and `:emoji:` shortcodes (`P0-22`).

mod emoji;
mod mentions;
mod prompt_actions;

pub use self::{
    emoji::{
        ActiveEmojiQuery, EMOJI_SHORTCODES, EmojiSuggestion, emoji_suggestions,
        lookup_emoji_shortcode, parse_emoji_at_cursor, try_inline_emoji_replace,
    },
    mentions::{
        ActiveMentionQuery, MAX_MENTION_ITEMS_PER_SCOPE, MentionCandidate, MentionCatalog,
        MentionScopeId, parse_mention_at_cursor, rank_mention_candidates,
    },
    prompt_actions::{
        ActiveHashQuery, HashSuggestion, PromptActionKind, RefCandidate, hash_suggestions,
        parse_hash_at_cursor,
    },
};
use crate::slash::{
    FrecencyTracker, PopupEntry, SkillCompletionEntry, SlashBadgeContext,
    slash_popup_entries_with_context, subsequence_score,
};

/// Active completion popup family.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionPopupKind {
    Slash,
    Skill,
    Mention {
        active_scope: Option<MentionScopeId>,
    },
    PromptAction,
    Emoji,
}

/// Semantic kind of one unified completion suggestion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SuggestionKind {
    Slash,
    Skill {
        name: String,
    },
    Mention {
        scope: MentionScopeId,
        target: String,
    },
    PromptAction(PromptActionKind),
    Emoji {
        glyph: &'static str,
    },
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

/// Host-provided autocomplete datasets (mentions, skills, `#<num>` refs).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AutocompleteCatalog {
    pub mentions: MentionCatalog,
    pub skills: Vec<SkillCompletionEntry>,
    pub refs: Vec<RefCandidate>,
}

/// Detect mid-prompt `/skill:<query>` completion at `cursor_byte`.
pub fn resolve_mid_prompt_skill(
    text: &str,
    cursor_byte: usize,
    skills: &[SkillCompletionEntry],
) -> Option<ActiveCompletionPopup> {
    if skills.is_empty() {
        return None;
    }
    let clamped = cursor_byte.min(text.len());
    let before = text.get(..clamped)?;
    let line_start = before.rfind('\n').map_or(0, |newline| newline + 1);
    let line_prefix = before.get(line_start..)?;
    let rel_token_start = line_prefix
        .char_indices()
        .rev()
        .find(|(_, ch)| ch.is_whitespace())
        .map_or(0, |(idx, ch)| idx.saturating_add(ch.len_utf8()));
    let token = line_prefix.get(rel_token_start..)?;
    let query = token
        .strip_prefix("/skill:")
        .or_else(|| token.strip_prefix("/SKILL:"))?;
    let token_start = line_start.saturating_add(rel_token_start);

    let mut scored: Vec<(i64, usize, &SkillCompletionEntry)> = Vec::new();
    for (idx, skill) in skills.iter().enumerate() {
        let score = if query.is_empty() {
            Some(0)
        } else {
            subsequence_score(query, &skill.name)
                .or_else(|| subsequence_score(query, &skill.description).map(|val| val / 4))
        };
        if let Some(val) = score {
            scored.push((val, idx, skill));
        }
    }
    if scored.is_empty() {
        return None;
    }
    scored.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));

    let items = scored
        .into_iter()
        .take(16)
        .map(|(_, _, skill)| AutocompleteSuggestion {
            label: format!("/skill:{}", skill.name),
            completion: format!("/skill:{} ", skill.name),
            replace_start: token_start,
            replace_end: clamped,
            unicode_glyph: "✦",
            ascii_glyph: "[*]",
            description: skill.description.clone(),
            badge: Some("skill".to_owned()),
            opens_sub_options: false,
            kind: SuggestionKind::Skill {
                name: skill.name.clone(),
            },
        })
        .collect();

    Some(ActiveCompletionPopup {
        kind: CompletionPopupKind::Skill,
        items,
    })
}

/// Resolve the active completion popup for `text` at `cursor_byte`.
///
/// Priority order:
/// 1. Mid-prompt `/skill:<query>`
/// 2. Leading single-line `/` slash commands (fuzzy + description + frecency + dynamic badges)
/// 3. `@` unified mentions (`@files`, `@m:`, `@chat:`, `@git:`, `@int:`, `@ssh:`, `@s:`)
/// 4. `#` prompt actions (`#copy`, `#undo`, `#start`, `#end`) and `#<num>` refs
/// 5. `:emoji:` shortcodes
pub fn resolve_completion_popup(
    text: &str,
    cursor_byte: usize,
    catalog: &AutocompleteCatalog,
    badge_ctx: &SlashBadgeContext,
    frecency: &FrecencyTracker,
    mention_scope_lock: Option<MentionScopeId>,
) -> Option<ActiveCompletionPopup> {
    // 1. Mid-prompt `/skill:` completion works anywhere in single or multi-line drafts
    if let Some(skill_popup) = resolve_mid_prompt_skill(text, cursor_byte, &catalog.skills) {
        return Some(skill_popup);
    }

    // 2. Leading single-line `/` slash popup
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

    // 3. `@` unified mentions
    if let Some(mention_query) = parse_mention_at_cursor(text, cursor_byte) {
        // Never allow a stale or empty scope lock to hide bare `@` completions.
        let effective_lock = if mention_query.explicit_scope.is_some() {
            None
        } else {
            mention_scope_lock.filter(|&scope| !catalog.mentions.scope_items(scope).is_empty())
        };
        let ranked = rank_mention_candidates(&catalog.mentions, &mention_query, effective_lock);
        if !ranked.is_empty() {
            let active_scope = mention_query.explicit_scope.or(effective_lock);
            let items = ranked
                .into_iter()
                .map(|cand| {
                    let (uni, asc) = cand.scope.glyphs();
                    let token = cand.scope.format_token(&cand.target);
                    AutocompleteSuggestion {
                        label: token.clone(),
                        completion: format!("{token} "),
                        replace_start: mention_query.token_start,
                        replace_end: mention_query.token_end,
                        unicode_glyph: uni,
                        ascii_glyph: asc,
                        description: cand.description.clone(),
                        badge: cand
                            .badge
                            .clone()
                            .or_else(|| Some(cand.scope.label().to_owned())),
                        opens_sub_options: false,
                        kind: SuggestionKind::Mention {
                            scope: cand.scope,
                            target: cand.target.clone(),
                        },
                    }
                })
                .collect();
            return Some(ActiveCompletionPopup {
                kind: CompletionPopupKind::Mention { active_scope },
                items,
            });
        }
    }

    // 4. `#` prompt actions & `#<num>` refs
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

    // 5. `:emoji:` shortcode completion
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
