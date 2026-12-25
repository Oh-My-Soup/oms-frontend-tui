//! Interactive `Alt+/` incremental in-transcript search overlay with match highlighting,
//! next/prev match navigation, and scroll restoration (`P0-21`, Wave 2A).

use super::{SelectionStep, filter::FilterInput};
use crate::{app::TranscriptEntry, slash::subsequence_score, tsp::sanitize_single_line};

/// Maximum exact match spans indexed across a transcript (`CS-37`).
pub const MAX_TRANSCRIPT_SEARCH_MATCHES: usize = 2_048;

/// One searchable transcript entry summary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscriptSearchHit {
    pub entry_index: usize,
    pub role_label: &'static str,
    pub preview: String,
    pub searchable_text: String,
}

/// Exact case-insensitive substring match location within a transcript entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TranscriptMatchSpan {
    pub entry_index: usize,
    pub byte_start: usize,
    pub byte_end: usize,
}

/// Interactive `Alt+/` incremental transcript search overlay state.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TranscriptSearchOverlay {
    entries: Vec<TranscriptSearchHit>,
    filter: FilterInput,
    selected: usize,
    matches: Vec<TranscriptMatchSpan>,
    active_match: usize,
    saved_scroll_offset: usize,
}

impl TranscriptSearchOverlay {
    /// Snapshot searchable rows from the current transcript (newest first).
    pub fn from_transcript(transcript: &[TranscriptEntry]) -> Self {
        Self::from_transcript_with_scroll(transcript, 0)
    }

    /// Snapshot searchable rows from `transcript` while recording `saved_scroll_offset` so
    /// `Esc` can restore the operator's prior reading position.
    pub fn from_transcript_with_scroll(
        transcript: &[TranscriptEntry],
        saved_scroll_offset: usize,
    ) -> Self {
        let mut entries = Vec::with_capacity(transcript.len());
        for (entry_index, entry) in transcript.iter().enumerate().rev() {
            let (role_label, full_text) = match entry {
                TranscriptEntry::User { text } => ("You", text.clone()),
                TranscriptEntry::Assistant { text, .. } => ("Assistant", text.clone()),
                TranscriptEntry::Tool(view) => {
                    let mut joined = view.tool_name.clone();
                    if let Some(summary) = &view.terminal_summary {
                        joined.push(' ');
                        joined.push_str(summary);
                    }
                    for chunk in &view.output_text {
                        joined.push('\n');
                        joined.push_str(chunk);
                    }
                    ("Tool", joined)
                }
                TranscriptEntry::Notice { code, message, .. } => {
                    ("Notice", format!("{code}: {message}"))
                }
            };
            let preview = sanitize_single_line(&full_text);
            if !preview.is_empty() {
                entries.push(TranscriptSearchHit {
                    entry_index,
                    role_label,
                    preview,
                    searchable_text: full_text,
                });
            }
        }
        Self {
            entries,
            filter: FilterInput::default(),
            selected: 0,
            matches: Vec::new(),
            active_match: 0,
            saved_scroll_offset,
        }
    }

    /// Scroll offset saved when search opened (restored on cancel).
    pub const fn saved_scroll_offset(&self) -> usize {
        self.saved_scroll_offset
    }

    pub fn filter(&self) -> &FilterInput {
        &self.filter
    }

    /// Update the incremental search query and recompute all highlighted match spans.
    pub fn set_query(&mut self, query: &str) {
        self.filter.clear();
        self.filter.push_str(query);
        self.selected = 0;
        self.recompute_matches();
    }

    pub(crate) fn edit_filter(&mut self, edit: impl FnOnce(&mut FilterInput)) {
        edit(&mut self.filter);
        self.selected = 0;
        self.recompute_matches();
    }

    pub fn total(&self) -> usize {
        self.entries.len()
    }

    pub fn visible(&self) -> Vec<&TranscriptSearchHit> {
        let query = self.filter.text().trim();
        if query.is_empty() {
            return self.entries.iter().collect();
        }
        let lower_query = query.to_ascii_lowercase();
        self.entries
            .iter()
            .filter(|hit| {
                hit.searchable_text
                    .to_ascii_lowercase()
                    .contains(&lower_query)
                    || subsequence_score(query, &hit.preview).is_some()
                    || subsequence_score(query, hit.role_label).is_some()
            })
            .collect()
    }

    pub fn selected_index(&self) -> usize {
        let len = self.visible().len();
        self.selected.min(len.saturating_sub(1))
    }

    pub fn selected(&self) -> Option<&TranscriptSearchHit> {
        self.visible().into_iter().nth(self.selected_index())
    }

    pub(crate) fn move_selection(&mut self, step: SelectionStep) {
        self.selected = step.apply(self.selected, self.visible().len());
        if let Some(hit) = self.selected().cloned() {
            if let Some(pos) = self
                .matches
                .iter()
                .position(|span| span.entry_index == hit.entry_index)
            {
                self.active_match = pos;
            }
        }
    }

    /// All exact case-insensitive match spans across the transcript (chronological order).
    pub fn matches(&self) -> &[TranscriptMatchSpan] {
        &self.matches
    }

    /// Number of exact incremental matches for the active query.
    pub fn match_count(&self) -> usize {
        self.matches.len()
    }

    /// 0-based index of the currently focused match span.
    pub fn active_match_index(&self) -> usize {
        self.active_match.min(self.matches.len().saturating_sub(1))
    }

    /// Currently focused match span, if any.
    pub fn active_match(&self) -> Option<TranscriptMatchSpan> {
        self.matches.get(self.active_match_index()).copied()
    }

    /// Advance to the next match (wrapping cleanly at end) and sync the selected hit.
    pub fn next_match(&mut self) -> Option<TranscriptMatchSpan> {
        if self.matches.is_empty() {
            return None;
        }
        self.active_match = (self.active_match + 1) % self.matches.len();
        self.sync_selected_from_active_match();
        self.active_match()
    }

    /// Step to the previous match (wrapping cleanly at start) and sync the selected hit.
    pub fn prev_match(&mut self) -> Option<TranscriptMatchSpan> {
        if self.matches.is_empty() {
            return None;
        }
        self.active_match = self
            .active_match
            .checked_sub(1)
            .unwrap_or(self.matches.len() - 1);
        self.sync_selected_from_active_match();
        self.active_match()
    }

    /// Compact counter label (`"2/7"`, `"No matches"`, or `""` when query is empty).
    pub fn match_counter_label(&self) -> String {
        if self.active_query().is_empty() {
            return String::new();
        }
        if self.matches.is_empty() {
            "No matches".to_owned()
        } else {
            format!("{}/{}", self.active_match_index() + 1, self.matches.len())
        }
    }

    /// Active trimmed query string used for inline transcript highlight painting.
    pub fn active_query(&self) -> &str {
        self.filter.text().trim()
    }

    fn sync_selected_from_active_match(&mut self) {
        let Some(span) = self.active_match() else {
            return;
        };
        if let Some(pos) = self
            .visible()
            .iter()
            .position(|hit| hit.entry_index == span.entry_index)
        {
            self.selected = pos;
        }
    }

    fn recompute_matches(&mut self) {
        self.matches.clear();
        self.active_match = 0;
        let query = self.filter.text().trim();
        if query.is_empty() {
            return;
        }
        let needle = query.to_ascii_lowercase();
        if needle.is_empty() {
            return;
        }
        // Index in chronological transcript order (entries are stored newest-first).
        'entries: for hit in self.entries.iter().rev() {
            let haystack = hit.searchable_text.to_ascii_lowercase();
            let mut offset = 0usize;
            while let Some(found) = haystack.get(offset..).and_then(|rest| rest.find(&needle)) {
                let start = offset.saturating_add(found);
                let end = start.saturating_add(needle.len());
                self.matches.push(TranscriptMatchSpan {
                    entry_index: hit.entry_index,
                    byte_start: start,
                    byte_end: end,
                });
                if self.matches.len() >= MAX_TRANSCRIPT_SEARCH_MATCHES {
                    break 'entries;
                }
                offset = end.max(start.saturating_add(1));
            }
        }
        // Default focus to the newest match (last in chronological order) for bottom-anchored UX.
        if !self.matches.is_empty() {
            self.active_match = self.matches.len() - 1;
            self.sync_selected_from_active_match();
        }
    }
}
