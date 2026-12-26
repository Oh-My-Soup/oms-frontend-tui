//! Pluggable pure-Rust spelling suggestion port (`SpellingSuggestionPort`) and deterministic
//! Damerau-Levenshtein dictionary fallback (`DictionarySpellingProvider`) with zero OS/AppKit FFI.

use std::collections::BTreeSet;

pub use super::spelling_dict::BUILTIN_SPELLING_DICTIONARY;
use super::{magic_keywords::BUILTIN_MAGIC_KEYWORD_WORDS, prose_mask::mask_non_prose};
use crate::tsp::sanitize_single_line;

/// Maximum dictionary entries stored by [`DictionarySpellingProvider`] (`CS-37`).
pub const MAX_DICTIONARY_WORDS: usize = 8_192;

/// Maximum UTF-8 bytes evaluated per word for edit-distance calculations (`CS-37`).
pub const MAX_SPELLING_WORD_BYTES: usize = 64;

/// Maximum typo spans returned from a single scan (`CS-37`).
pub const MAX_TYPO_SPANS: usize = 256;

/// Hard cap on Damerau-Levenshtein edit distance considered during suggestion ranking (`CS-37`).
pub const MAX_EDIT_DISTANCE: usize = 3;

/// One misspelled prose word detected in a composer draft.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypoSpan {
    pub byte_start: usize,
    pub byte_end: usize,
    pub word: String,
}

/// One ranked spelling replacement candidate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpellingSuggestion {
    pub replacement: String,
    pub edit_distance: usize,
}

/// Pluggable spelling detection and replacement port for the composer (zero OS FFI required).
pub trait SpellingSuggestionPort: Send + Sync {
    /// Detect misspelled prose words in `text`.
    ///
    /// Implementations MUST skip non-prose regions (code blocks, inline code, HTML/XML tags)
    /// and leave the word currently touching `cursor_byte` unflagged until the caret leaves it.
    fn typo_spans(&self, text: &str, cursor_byte: Option<usize>) -> Vec<TypoSpan>;

    /// Return ranked replacement candidates for `word`, capped at `max_suggestions`.
    fn suggest_replacements(&self, word: &str, max_suggestions: usize) -> Vec<SpellingSuggestion>;

    /// High-confidence single autocorrection for a freshly completed word.
    fn autocorrect(&self, word: &str) -> Option<String> {
        let suggestions = self.suggest_replacements(word, 2);
        let first = suggestions.first()?;
        if first.edit_distance == 1 && suggestions.len() == 1 {
            Some(first.replacement.clone())
        } else {
            None
        }
    }
}

/// Pure-Rust dictionary + Damerau-Levenshtein fallback implementation of [`SpellingSuggestionPort`].
#[derive(Debug, Clone)]
pub struct DictionarySpellingProvider {
    words: BTreeSet<String>,
    max_edit_distance: usize,
}

impl Default for DictionarySpellingProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl DictionarySpellingProvider {
    /// Construct a provider seeded with [`BUILTIN_SPELLING_DICTIONARY`] and all built-in magic
    /// keywords so magic keywords are never misclassified as typos.
    pub fn new() -> Self {
        let mut words = BTreeSet::new();
        for &word in BUILTIN_SPELLING_DICTIONARY {
            words.insert(word.to_owned());
        }
        for &magic in BUILTIN_MAGIC_KEYWORD_WORDS {
            words.insert(magic.to_owned());
        }
        Self {
            words,
            max_edit_distance: 2,
        }
    }

    /// Construct a provider with only the provided `custom_words` (sanitized and bounded `CS-37`).
    pub fn from_words<I, S>(custom_words: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut provider = Self {
            words: BTreeSet::new(),
            max_edit_distance: 2,
        };
        for word in custom_words {
            let _added = provider.add_word(word.as_ref());
        }
        provider
    }

    /// Configure the maximum Damerau-Levenshtein edit distance (clamped to `1..=MAX_EDIT_DISTANCE`).
    pub const fn with_max_edit_distance(mut self, max_distance: usize) -> Self {
        self.max_edit_distance = if max_distance == 0 {
            1
        } else if max_distance > MAX_EDIT_DISTANCE {
            MAX_EDIT_DISTANCE
        } else {
            max_distance
        };
        self
    }

    /// Add a sanitized word to the dictionary. Returns `false` if empty, oversized, or full.
    pub fn add_word(&mut self, raw: &str) -> bool {
        if self.words.len() >= MAX_DICTIONARY_WORDS {
            return false;
        }
        let clean = sanitize_single_line(raw).to_lowercase();
        if clean.is_empty()
            || clean.len() > MAX_SPELLING_WORD_BYTES
            || !clean.chars().all(|ch| ch.is_alphabetic() || ch == '\'')
        {
            return false;
        }
        self.words.insert(clean)
    }

    /// Number of words currently held in the dictionary.
    pub fn dictionary_len(&self) -> usize {
        self.words.len()
    }

    /// Whether `word` is recognized as correctly spelled (case-insensitive, with simple inflection check).
    pub fn is_known_word(&self, word: &str) -> bool {
        let lower = word.to_lowercase();
        if self.words.contains(&lower) {
            return true;
        }
        for suffix in ["s", "es", "ed", "ing"] {
            if let Some(stem) = lower.strip_suffix(suffix) {
                if stem.len() >= 3 && self.words.contains(stem) {
                    return true;
                }
            }
        }
        false
    }
}

impl SpellingSuggestionPort for DictionarySpellingProvider {
    fn typo_spans(&self, text: &str, cursor_byte: Option<usize>) -> Vec<TypoSpan> {
        if text.is_empty() {
            return Vec::new();
        }
        let masked = mask_non_prose(text);
        let mut typos = Vec::new();
        let mut pos = 0usize;

        while pos < masked.len() && typos.len() < MAX_TYPO_SPANS {
            let Some(tail) = masked.get(pos..) else {
                break;
            };
            let Some(first_ch) = tail.chars().next() else {
                break;
            };
            if !first_ch.is_alphabetic() {
                pos = pos.saturating_add(first_ch.len_utf8());
                continue;
            }
            let start = pos;
            let mut end = start;
            for ch in tail.chars() {
                if ch.is_alphabetic() || ch == '\'' {
                    end = end.saturating_add(ch.len_utf8());
                } else {
                    break;
                }
            }
            pos = end;

            if let Some(caret) = cursor_byte {
                if caret >= start && caret <= end {
                    continue;
                }
            }

            if !is_standalone_prose_token(&masked, start, end) {
                continue;
            }
            let Some(word) = text.get(start..end) else {
                continue;
            };
            if word.len() < 2
                || word.len() > MAX_SPELLING_WORD_BYTES
                || is_acronym_or_camel_case(word)
            {
                continue;
            }
            if !self.is_known_word(word) {
                typos.push(TypoSpan {
                    byte_start: start,
                    byte_end: end,
                    word: word.to_owned(),
                });
            }
        }

        typos
    }

    fn suggest_replacements(&self, word: &str, max_suggestions: usize) -> Vec<SpellingSuggestion> {
        let cap = max_suggestions.min(16);
        if cap == 0 {
            return Vec::new();
        }
        let clean = sanitize_single_line(word);
        if clean.is_empty() || clean.len() > MAX_SPELLING_WORD_BYTES {
            return Vec::new();
        }
        let lower = clean.to_lowercase();
        if self.words.contains(&lower) {
            return Vec::new();
        }

        let query_chars: Vec<char> = lower.chars().collect();
        let max_dist = self.max_edit_distance;
        let mut ranked: Vec<SpellingSuggestion> = Vec::new();

        for dict_word in &self.words {
            let dict_chars: Vec<char> = dict_word.chars().collect();
            if query_chars.len().abs_diff(dict_chars.len()) > max_dist {
                continue;
            }
            let dist = damerau_levenshtein(&query_chars, &dict_chars);
            if dist > 0 && dist <= max_dist {
                ranked.push(SpellingSuggestion {
                    replacement: match_case_style(&clean, dict_word),
                    edit_distance: dist,
                });
            }
        }

        ranked.sort_by(|left, right| {
            left.edit_distance
                .cmp(&right.edit_distance)
                .then_with(|| left.replacement.cmp(&right.replacement))
        });
        ranked.truncate(cap);
        ranked
    }
}

/// Optimal string alignment (restricted Damerau-Levenshtein) edit distance supporting insertions,
/// deletions, substitutions, and adjacent transpositions using bounded `O(n)` row vectors.
pub fn damerau_levenshtein(left: &[char], right: &[char]) -> usize {
    let left_len = left.len();
    let right_len = right.len();
    if left_len == 0 {
        return right_len;
    }
    if right_len == 0 {
        return left_len;
    }

    let width = right_len.saturating_add(1);
    let mut prev_prev = vec![0usize; width];
    let mut prev: Vec<usize> = (0..=right_len).collect();
    let mut curr = vec![0usize; width];

    for left_idx in 1..=left_len {
        if let Some(first) = curr.first_mut() {
            *first = left_idx;
        }
        let left_ch = left.get(left_idx.saturating_sub(1)).copied();
        let left_prev_ch = if left_idx > 1 {
            left.get(left_idx.saturating_sub(2)).copied()
        } else {
            None
        };

        for right_idx in 1..=right_len {
            let right_ch = right.get(right_idx.saturating_sub(1)).copied();
            let cost = usize::from(left_ch != right_ch);

            let del = prev
                .get(right_idx)
                .copied()
                .unwrap_or(usize::MAX)
                .saturating_add(1);
            let ins = curr
                .get(right_idx.saturating_sub(1))
                .copied()
                .unwrap_or(usize::MAX)
                .saturating_add(1);
            let sub = prev
                .get(right_idx.saturating_sub(1))
                .copied()
                .unwrap_or(usize::MAX)
                .saturating_add(cost);
            let mut best = del.min(ins).min(sub);

            if left_idx > 1 && right_idx > 1 {
                let right_prev_ch = right.get(right_idx.saturating_sub(2)).copied();
                if left_ch == right_prev_ch && left_prev_ch == right_ch {
                    let transpose = prev_prev
                        .get(right_idx.saturating_sub(2))
                        .copied()
                        .unwrap_or(usize::MAX)
                        .saturating_add(1);
                    best = best.min(transpose);
                }
            }

            if let Some(slot) = curr.get_mut(right_idx) {
                *slot = best;
            }
        }

        std::mem::swap(&mut prev_prev, &mut prev);
        std::mem::swap(&mut prev, &mut curr);
    }

    prev.get(right_len).copied().unwrap_or(usize::MAX)
}

fn is_standalone_prose_token(masked: &str, start: usize, end: usize) -> bool {
    let before = masked.get(..start).unwrap_or("");
    let after = masked.get(end..).unwrap_or("");
    if let Some(prev_ch) = before.chars().next_back() {
        if prev_ch.is_numeric() || matches!(prev_ch, '_' | '/' | '\\' | '.' | ':' | '@' | '#' | '-')
        {
            return false;
        }
    }
    if let Some(next_ch) = after.chars().next() {
        if next_ch.is_numeric() || matches!(next_ch, '_' | '/' | '\\' | ':' | '@' | '-') {
            return false;
        }
    }
    true
}

fn is_acronym_or_camel_case(word: &str) -> bool {
    let mut has_upper = false;
    let mut has_lower = false;
    let mut internal_upper = false;
    for (idx, ch) in word.chars().enumerate() {
        if ch.is_uppercase() {
            has_upper = true;
            if idx > 0 {
                internal_upper = true;
            }
        } else if ch.is_lowercase() {
            has_lower = true;
        }
    }
    (has_upper && !has_lower) || (has_lower && internal_upper)
}

fn match_case_style(original: &str, replacement_lower: &str) -> String {
    let all_upper = original.chars().any(char::is_alphabetic)
        && original
            .chars()
            .filter(|ch| ch.is_alphabetic())
            .all(char::is_uppercase);
    if all_upper {
        return replacement_lower.to_uppercase();
    }
    if original.chars().next().is_some_and(char::is_uppercase) {
        let mut chars = replacement_lower.chars();
        if let Some(first) = chars.next() {
            let mut titled = String::with_capacity(replacement_lower.len());
            for up in first.to_uppercase() {
                titled.push(up);
            }
            titled.push_str(chars.as_str());
            return titled;
        }
    }
    replacement_lower.to_owned()
}
