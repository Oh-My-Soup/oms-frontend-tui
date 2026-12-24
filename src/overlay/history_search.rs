//! Interactive `Ctrl+R` fuzzy prompt history search picker (`P0-21`).

use super::{SelectionStep, filter::FilterInput};
use crate::{slash::subsequence_score, tsp::sanitize_single_line};

/// Maximum prompt history items indexed by `Ctrl+R` (`CS-37`).
const MAX_HISTORY_SEARCH_ITEMS: usize = 512;

/// Interactive `Ctrl+R` fuzzy history search overlay state.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HistorySearchOverlay {
    /// Prompt history entries, newest first, deduplicated.
    entries: Vec<String>,
    filter: FilterInput,
    selected: usize,
    /// Draft captured before opening `Ctrl+R` so `Esc` leaves it untouched.
    original_draft: String,
}

impl HistorySearchOverlay {
    /// Construct a `Ctrl+R` picker from host-provided + local composer history (newest first).
    pub fn new(history: impl IntoIterator<Item = String>, original_draft: String) -> Self {
        let mut deduped = Vec::new();
        for item in history {
            if item.trim().is_empty() {
                continue;
            }
            if !deduped.contains(&item) {
                deduped.push(item);
                if deduped.len() >= MAX_HISTORY_SEARCH_ITEMS {
                    break;
                }
            }
        }
        Self {
            entries: deduped,
            filter: FilterInput::default(),
            selected: 0,
            original_draft,
        }
    }

    pub fn original_draft(&self) -> &str {
        &self.original_draft
    }

    pub fn filter(&self) -> &FilterInput {
        &self.filter
    }

    pub(crate) fn edit_filter(&mut self, edit: impl FnOnce(&mut FilterInput)) {
        edit(&mut self.filter);
        self.selected = 0;
    }

    pub fn total(&self) -> usize {
        self.entries.len()
    }

    /// Matching history entries ranked by fuzzy subsequence score (newest first on ties).
    pub fn visible(&self) -> Vec<&str> {
        let query = self.filter.text();
        if query.is_empty() {
            return self.entries.iter().map(String::as_str).collect();
        }
        let mut scored: Vec<(i64, usize, &str)> = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(idx, entry)| {
                let single = sanitize_single_line(entry);
                let score = subsequence_score(query, &single)?;
                Some((score, idx, entry.as_str()))
            })
            .collect();
        scored.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
        scored.into_iter().map(|(_, _, entry)| entry).collect()
    }

    pub fn selected_index(&self) -> usize {
        let len = self.visible().len();
        self.selected.min(len.saturating_sub(1))
    }

    pub fn selected(&self) -> Option<&str> {
        self.visible().into_iter().nth(self.selected_index())
    }

    pub(crate) fn move_selection(&mut self, step: SelectionStep) {
        self.selected = step.apply(self.selected, self.visible().len());
    }
}
