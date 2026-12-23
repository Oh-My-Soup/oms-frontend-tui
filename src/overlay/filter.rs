//! The text that narrows a list down while somebody types.

use unicode_segmentation::UnicodeSegmentation;

use crate::tsp::sanitize_terminal_text;

/// Longest filter, in characters. Nobody types more, but a paste can be long.
const MAX_FILTER_CHARS: usize = 200;

/// A filter with its cursor always at the end.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FilterInput {
    text: String,
}

impl FilterInput {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Add typed or pasted text. Line breaks become spaces, and a space at the start is left out.
    pub(crate) fn push_str(&mut self, raw: &str) {
        let mut free = MAX_FILTER_CHARS.saturating_sub(self.text.chars().count());
        for ch in sanitize_terminal_text(raw).chars() {
            let ch = if ch.is_whitespace() { ' ' } else { ch };
            if free == 0 || ch.is_control() {
                continue;
            }
            if ch == ' ' && self.text.is_empty() {
                continue;
            }
            self.text.push(ch);
            free -= 1;
        }
    }

    pub(crate) fn delete_last(&mut self) {
        if let Some((start, _)) = self.text.grapheme_indices(true).next_back() {
            self.text.truncate(start);
        }
    }

    pub(crate) fn delete_last_word(&mut self) {
        let kept = self.text.trim_end().rfind(' ').map_or(0, |space| space + 1);
        self.text.truncate(kept);
    }

    pub(crate) fn clear(&mut self) {
        self.text.clear();
    }

    /// Whether every word of the filter is part of one of `texts`, in any letter case.
    pub(crate) fn matches<'text>(&self, texts: impl IntoIterator<Item = &'text str>) -> bool {
        if self.text.is_empty() {
            return true;
        }
        let haystack: Vec<String> = texts.into_iter().map(str::to_lowercase).collect();
        self.text
            .to_lowercase()
            .split_whitespace()
            .all(|word| haystack.iter().any(|text| text.contains(word)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filter(text: &str) -> FilterInput {
        let mut filter = FilterInput::default();
        filter.push_str(text);
        filter
    }

    #[test]
    fn every_word_has_to_be_found_in_any_letter_case() {
        let texts = ["Fix the PARSER", "branch 2"];
        for (text, expected) in [
            ("", true),
            ("parser", true),
            ("arse", true),
            ("Branch fix", true),
            ("fix lexer", false),
            ("ÄNDERN", false),
        ] {
            assert_eq!(filter(text).matches(texts), expected, "{text}");
        }
        assert!(filter("ändern").matches(["ÄNDERN"]));
    }

    #[test]
    fn typed_and_pasted_text_stays_one_clean_line_of_limited_length() {
        assert_eq!(filter("  a\r\nb\t\x1b[31mc\u{202E}").text(), "a b c");
        assert_eq!(filter(&"x".repeat(5_000)).text().len(), MAX_FILTER_CHARS);

        let mut edited = filter("one two 👨‍👩‍👧");
        edited.delete_last();
        assert_eq!(edited.text(), "one two ");
        edited.delete_last_word();
        assert_eq!(edited.text(), "one ");
        edited.delete_last_word();
        edited.delete_last_word();
        edited.delete_last();
        assert_eq!(edited.text(), "");
    }
}
