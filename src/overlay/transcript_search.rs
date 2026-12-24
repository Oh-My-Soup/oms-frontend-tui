//! Interactive `Alt+/` transcript search overlay (`P0-21`).

use super::{SelectionStep, filter::FilterInput};
use crate::{app::TranscriptEntry, slash::subsequence_score, tsp::sanitize_single_line};

/// One searchable transcript entry summary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscriptSearchHit {
    pub entry_index: usize,
    pub role_label: &'static str,
    pub preview: String,
}

/// Interactive `Alt+/` transcript search overlay state.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TranscriptSearchOverlay {
    entries: Vec<TranscriptSearchHit>,
    filter: FilterInput,
    selected: usize,
}

impl TranscriptSearchOverlay {
    /// Snapshot searchable rows from the current transcript (newest first).
    pub fn from_transcript(transcript: &[TranscriptEntry]) -> Self {
        let mut entries = Vec::with_capacity(transcript.len());
        for (entry_index, entry) in transcript.iter().enumerate().rev() {
            let (role_label, raw) = match entry {
                TranscriptEntry::User { text } => ("You", text.as_str()),
                TranscriptEntry::Assistant { text, .. } => ("Assistant", text.as_str()),
                TranscriptEntry::Tool(view) => ("Tool", view.tool_name.as_str()),
                TranscriptEntry::Notice { message, .. } => ("Notice", message.as_str()),
            };
            let preview = sanitize_single_line(raw);
            if !preview.is_empty() {
                entries.push(TranscriptSearchHit {
                    entry_index,
                    role_label,
                    preview,
                });
            }
        }
        Self {
            entries,
            filter: FilterInput::default(),
            selected: 0,
        }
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

    pub fn visible(&self) -> Vec<&TranscriptSearchHit> {
        let query = self.filter.text();
        if query.is_empty() {
            return self.entries.iter().collect();
        }
        self.entries
            .iter()
            .filter(|hit| {
                subsequence_score(query, &hit.preview).is_some()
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
    }
}
