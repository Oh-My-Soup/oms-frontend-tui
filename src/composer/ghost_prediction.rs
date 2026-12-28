//! Predictive inline ghost text, Tab/Right acceptance, and pure-Rust prose word completion
//! (`composer-prediction-controller.ts`, `word-completion.ts`).

use ratatui::{
    style::{Modifier, Style},
    text::Span,
};

use super::{ComposerEditor, prose_mask::mask_non_prose};
use crate::{
    theme::OmsTheme,
    tsp::{sanitize_single_line, sanitize_terminal_text},
};

/// Maximum predictive next-turn alternatives retained simultaneously (`CS-37`).
pub const MAX_PREDICTION_ALTERNATIVES: usize = 4;

/// Maximum UTF-8 bytes allowed in a single ghost prediction or completion suffix (`CS-37`).
pub const MAX_GHOST_TEXT_BYTES: usize = 2_048;

/// Maximum dictionary candidates evaluated during inline word completion (`CS-37`).
pub const MAX_WORD_COMPLETION_CANDIDATES: usize = 2_048;

/// Origin of an active inline ghost-text suggestion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GhostSourceKind {
    /// Turn-level next-prompt prediction (up to 4 ranked alternatives).
    TurnPrediction,
    /// Inline prose word-completion suffix at the caret.
    WordCompletion,
}

/// Active ghost text suffix computed for the current composer draft and caret position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveGhostSuggestion {
    pub source: GhostSourceKind,
    pub suffix: String,
    pub alternative_index: usize,
    pub alternative_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct WordCompletionState {
    prefix: String,
    full_word: String,
}

/// Pure-Rust composer inline ghost prediction and prose word-completion state.
///
/// Offers either:
/// - Ranked turn-level predictive prompt alternatives when the draft is empty or forms a strict
///   prefix of the active prediction, or
/// - Inline prose word completion for the word ending at the caret (never mid-word, never inside
///   code/markup, paths, or slash commands).
///
/// Accepting via `Tab` or `Right` inserts only the remaining ghost suffix into [`ComposerEditor`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GhostPredictionState {
    anchor_key: Option<String>,
    alternatives: Vec<String>,
    active_index: usize,
    shown: bool,
    accepted_count: u64,
    word_completion: Option<WordCompletionState>,
}

impl GhostPredictionState {
    /// Create an empty ghost prediction state.
    pub fn new() -> Self {
        Self::default()
    }

    /// Active turn anchor key (session/turn identifier), if predictions are loaded.
    pub fn anchor_key(&self) -> Option<&str> {
        self.anchor_key.as_deref()
    }

    /// Offered turn-level prediction alternatives, most likely first.
    pub fn alternatives(&self) -> &[String] {
        &self.alternatives
    }

    /// Zero-based index of the currently active alternative.
    pub const fn active_index(&self) -> usize {
        self.active_index
    }

    /// Whether the currently offered prediction has been painted at least once.
    pub const fn is_shown(&self) -> bool {
        self.shown
    }

    /// Total number of accepted ghost suggestions during this session.
    pub const fn accepted_count(&self) -> u64 {
        self.accepted_count
    }

    /// Mark the active prediction as displayed by the renderer.
    pub fn mark_shown(&mut self) {
        if !self.alternatives.is_empty() || self.word_completion.is_some() {
            self.shown = true;
        }
    }

    /// Offer ranked turn-level next-message predictions keyed by `anchor_key`.
    ///
    /// Sanitizes every candidate via `oms_sdk::sanitize_terminal_text` (`CS-55`), deduplicates,
    /// drops empty strings, and enforces [`MAX_PREDICTION_ALTERNATIVES`] and
    /// [`MAX_GHOST_TEXT_BYTES`] (`CS-37`).
    pub fn offer_predictions(&mut self, anchor_key: &str, choices: Vec<String>) {
        let clean_anchor = sanitize_single_line(anchor_key);
        let mut clean = Vec::with_capacity(choices.len().min(MAX_PREDICTION_ALTERNATIVES));
        for choice in choices {
            if clean.len() >= MAX_PREDICTION_ALTERNATIVES {
                break;
            }
            let sanitized = sanitize_terminal_text(&choice);
            let trimmed = sanitized.trim();
            if trimmed.is_empty() {
                continue;
            }
            let bounded = truncate_utf8(trimmed, MAX_GHOST_TEXT_BYTES);
            if !bounded.is_empty() && !clean.iter().any(|existing| existing == &bounded) {
                clean.push(bounded);
            }
        }
        if clean.is_empty() {
            self.clear_predictions();
            return;
        }
        self.anchor_key = Some(clean_anchor);
        self.alternatives = clean;
        self.active_index = 0;
        self.shown = false;
    }

    /// Cycle to the next offered prediction alternative (wrapping around).
    /// Returns `true` if there were multiple alternatives to cycle across.
    pub fn cycle_alternative(&mut self) -> bool {
        if self.alternatives.len() <= 1 {
            return false;
        }
        self.active_index = (self.active_index.saturating_add(1)) % self.alternatives.len();
        true
    }

    /// Cycle to the previous offered prediction alternative (wrapping around).
    pub fn prev_alternative(&mut self) -> bool {
        if self.alternatives.len() <= 1 {
            return false;
        }
        self.active_index = if self.active_index == 0 {
            self.alternatives.len().saturating_sub(1)
        } else {
            self.active_index.saturating_sub(1)
        };
        true
    }

    /// Invalidate turn-level predictions whenever the conversation anchor changes.
    /// Returns `true` if stale predictions were cleared.
    pub fn invalidate_if_anchor_changed(&mut self, current_anchor: &str) -> bool {
        let clean = sanitize_single_line(current_anchor);
        if self.anchor_key.as_deref() == Some(clean.as_str()) {
            return false;
        }
        let had = !self.alternatives.is_empty() || self.anchor_key.is_some();
        self.clear_predictions();
        had
    }

    /// Set an explicit inline word-completion suggestion (`prefix` + `suffix`) from an external
    /// engine or dictionary lookup, sanitizing and bounding both strings (`CS-37`, `CS-55`).
    pub fn set_word_completion(&mut self, prefix: &str, suffix: &str) {
        let clean_prefix = sanitize_single_line(prefix);
        let clean_suffix = sanitize_single_line(suffix);
        if clean_prefix.is_empty() || clean_suffix.is_empty() {
            self.word_completion = None;
            return;
        }
        let full = truncate_utf8(
            &format!("{clean_prefix}{clean_suffix}"),
            MAX_GHOST_TEXT_BYTES,
        );
        if full.len() <= clean_prefix.len() {
            self.word_completion = None;
            return;
        }
        self.word_completion = Some(WordCompletionState {
            prefix: clean_prefix,
            full_word: full,
        });
    }

    /// Compute and store an inline prose word completion at `cursor_byte` from `candidates`.
    ///
    /// Skips mid-word positions, slash commands, paths, fenced code blocks, inline code spans,
    /// and HTML/XML sections. Returns the ghost suffix if a completion matched.
    pub fn update_word_completion_from_dictionary(
        &mut self,
        draft: &str,
        cursor_byte: usize,
        candidates: &[&str],
    ) -> Option<String> {
        let Some(prefix) = prose_word_prefix_at_cursor(draft, cursor_byte) else {
            self.word_completion = None;
            return None;
        };

        // Keep projecting an already-shown word while the user types through its prefix.
        if let Some(existing) = &self.word_completion {
            if let Some(projected) = project_word_suffix(&existing.full_word, &prefix) {
                return Some(projected);
            }
        }

        let lower_prefix = prefix.to_lowercase();
        let mut best: Option<String> = None;
        for &raw_cand in candidates.iter().take(MAX_WORD_COMPLETION_CANDIDATES) {
            let clean = sanitize_single_line(raw_cand);
            if clean.len() <= prefix.len() {
                continue;
            }
            if clean.to_lowercase().starts_with(&lower_prefix) {
                let candidate_word = truncate_utf8(&clean, MAX_GHOST_TEXT_BYTES);
                let is_better = match &best {
                    None => true,
                    Some(prev) => {
                        candidate_word.len() < prev.len()
                            || (candidate_word.len() == prev.len() && candidate_word < *prev)
                    }
                };
                if is_better {
                    best = Some(candidate_word);
                }
            }
        }

        let Some(matched_word) = best else {
            self.word_completion = None;
            return None;
        };
        let suffix = project_word_suffix(&matched_word, &prefix)?;
        self.word_completion = Some(WordCompletionState {
            prefix,
            full_word: matched_word,
        });
        Some(suffix)
    }

    /// Compute the active ghost suggestion suffix to render after the caret for `draft` at
    /// `cursor_byte`, or `None` if no ghost text applies.
    pub fn active_suggestion(
        &self,
        draft: &str,
        cursor_byte: usize,
    ) -> Option<ActiveGhostSuggestion> {
        let clamped_cursor = clamp_char_boundary(draft, cursor_byte);

        // Turn-level predictions apply only when the caret sits at the end of the draft and
        // the current draft is empty or a strict prefix of the active prediction.
        if clamped_cursor == draft.len() {
            if let Some(prediction) = self.alternatives.get(self.active_index) {
                if draft.is_empty() {
                    return Some(ActiveGhostSuggestion {
                        source: GhostSourceKind::TurnPrediction,
                        suffix: prediction.clone(),
                        alternative_index: self.active_index,
                        alternative_count: self.alternatives.len(),
                    });
                }
                if prediction.len() > draft.len() && prediction.starts_with(draft) {
                    if let Some(rest) = prediction.get(draft.len()..) {
                        if !rest.is_empty() {
                            return Some(ActiveGhostSuggestion {
                                source: GhostSourceKind::TurnPrediction,
                                suffix: rest.to_owned(),
                                alternative_index: self.active_index,
                                alternative_count: self.alternatives.len(),
                            });
                        }
                    }
                }
            }
        }

        // Otherwise check inline prose word completion at the caret.
        let word_state = self.word_completion.as_ref()?;
        let prefix = prose_word_prefix_at_cursor(draft, clamped_cursor)?;
        if !word_state
            .full_word
            .to_lowercase()
            .starts_with(&word_state.prefix.to_lowercase())
        {
            return None;
        }
        let suffix = project_word_suffix(&word_state.full_word, &prefix)?;
        Some(ActiveGhostSuggestion {
            source: GhostSourceKind::WordCompletion,
            suffix,
            alternative_index: 0,
            alternative_count: 1,
        })
    }

    /// Accept the active ghost suggestion on `Tab`, inserting the remaining suffix into `editor`.
    /// Returns the accepted suffix, or `None` if no ghost suggestion was active.
    pub fn accept_tab(&mut self, editor: &mut ComposerEditor) -> Option<String> {
        self.accept_into_editor(editor)
    }

    /// Accept the active ghost suggestion on `Right` arrow when the caret is at the completion
    /// boundary (e.g., end of draft for turn predictions or end of prose word for word completion).
    /// Returns `None` when `Right` should instead perform normal cursor motion.
    pub fn accept_right(&mut self, editor: &mut ComposerEditor) -> Option<String> {
        let draft = editor.text();
        let cursor = editor.cursor_byte();
        let active = self.active_suggestion(draft, cursor)?;
        if active.source == GhostSourceKind::WordCompletion {
            // Only steal Right-arrow at the end of the current line so mid-line navigation stays intact.
            let at_line_end = draft
                .get(cursor..)
                .is_none_or(|tail| tail.is_empty() || tail.starts_with('\n'));
            if !at_line_end {
                return None;
            }
        }
        self.accept_into_editor(editor)
    }

    /// Clear turn-level predictions while leaving word completion untouched.
    pub fn clear_predictions(&mut self) {
        self.anchor_key = None;
        self.alternatives.clear();
        self.active_index = 0;
        self.shown = false;
    }

    /// Clear the active inline word completion.
    pub fn clear_word_completion(&mut self) {
        self.word_completion = None;
    }

    /// Clear all predictive ghost text and word completions.
    pub fn clear(&mut self) {
        self.clear_predictions();
        self.clear_word_completion();
    }

    fn accept_into_editor(&mut self, editor: &mut ComposerEditor) -> Option<String> {
        let active = self.active_suggestion(editor.text(), editor.cursor_byte())?;
        editor.insert_str(&active.suffix);
        self.accepted_count = self.accepted_count.saturating_add(1);
        match active.source {
            GhostSourceKind::TurnPrediction => self.clear_predictions(),
            GhostSourceKind::WordCompletion => self.clear_word_completion(),
        }
        Some(active.suffix)
    }
}

/// Render an inline ghost-text suffix as a dimmed italic `ratatui` span (`CS-55` sanitized).
pub fn render_ghost_span(theme: &OmsTheme, suffix: &str) -> Span<'static> {
    let clean = truncate_utf8(&sanitize_single_line(suffix), MAX_GHOST_TEXT_BYTES);
    Span::styled(
        clean,
        Style::default()
            .fg(theme.dim.to_ratatui())
            .add_modifier(Modifier::ITALIC),
    )
}

/// Extract the prose word prefix ending strictly at `cursor_byte`, returning `None` if the caret
/// is mid-word, inside a code block / inline code / HTML tag, inside a slash command, or inside a
/// filesystem/URL path.
pub(crate) fn prose_word_prefix_at_cursor(draft: &str, cursor_byte: usize) -> Option<String> {
    let cursor = clamp_char_boundary(draft, cursor_byte);
    let tail = draft.get(cursor..)?;
    if tail.chars().next().is_some_and(is_word_char) {
        return None;
    }

    let masked = mask_non_prose(draft);
    let masked_before = masked.get(..cursor)?;
    let line_start = masked_before
        .rfind('\n')
        .map_or(0, |idx| idx.saturating_add(1));
    let masked_line_prefix = masked_before.get(line_start..)?;

    // Never offer prose word completions on slash commands or shell/eval prefix lines.
    let trimmed_line = draft.get(line_start..cursor).unwrap_or("").trim_start();
    if trimmed_line.starts_with('/')
        || trimmed_line.starts_with('!')
        || trimmed_line.starts_with('$')
    {
        return None;
    }

    let mut word_start = masked_line_prefix.len();
    for (byte_idx, ch) in masked_line_prefix.char_indices().rev() {
        if is_word_char(ch) {
            word_start = byte_idx;
        } else {
            break;
        }
    }
    if word_start == masked_line_prefix.len() {
        return None;
    }

    // Reject words inside an unclosed inline backtick code span on the current line.
    if let Some(before_word) = masked_line_prefix.get(..word_start) {
        let backtick_count = before_word.bytes().filter(|&byte| byte == b'`').count();
        if backtick_count % 2 == 1 {
            return None;
        }
        // Reject path segments, identifiers, inline code delimiters, or URL fragments attached left.
        if let Some(prev_ch) = before_word.chars().next_back() {
            if matches!(
                prev_ch,
                '/' | '\\' | '.' | '_' | '-' | ':' | '@' | '#' | '`'
            ) {
                return None;
            }
        }
    }

    let abs_start = line_start.saturating_add(word_start);
    let original_word = draft.get(abs_start..cursor)?;
    if original_word.is_empty() {
        return None;
    }
    Some(original_word.to_owned())
}

fn project_word_suffix(full_word: &str, typed_prefix: &str) -> Option<String> {
    if typed_prefix.is_empty() || full_word.len() <= typed_prefix.len() {
        return None;
    }
    let mut full_chars = full_word.chars();
    let mut byte_offset = 0usize;
    for typed_ch in typed_prefix.chars() {
        let cand_ch = full_chars.next()?;
        if typed_ch.to_lowercase().ne(cand_ch.to_lowercase()) {
            return None;
        }
        byte_offset = byte_offset.saturating_add(cand_ch.len_utf8());
    }
    let suffix = full_word.get(byte_offset..)?;
    (!suffix.is_empty()).then(|| suffix.to_owned())
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphabetic() || ch == '\''
}

fn clamp_char_boundary(text: &str, byte_idx: usize) -> usize {
    let mut pos = byte_idx.min(text.len());
    while pos > 0 && !text.is_char_boundary(pos) {
        pos = pos.saturating_sub(1);
    }
    pos
}

fn truncate_utf8(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end = end.saturating_sub(1);
    }
    text.get(..end).unwrap_or("").to_owned()
}
