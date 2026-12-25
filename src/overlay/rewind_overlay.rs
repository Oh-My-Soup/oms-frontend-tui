//! Interactive `/rewind` overlay restoring an earlier prompt + attachments into the composer.

use oms_contracts::TurnId;

use super::{SelectionStep, filter::FilterInput};
use crate::{composer::ComposerAttachment, slash::subsequence_score, tsp::sanitize_single_line};

/// Maximum rewindable checkpoints retained (`CS-37`).
pub const MAX_REWIND_ENTRIES: usize = 512;

/// One rewindable user turn checkpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RewindEntry {
    pub entry_id: u64,
    pub turn_id: TurnId,
    pub prompt_text: String,
    pub attachments: Vec<ComposerAttachment>,
    pub summary: String,
    pub timestamp_ms: u64,
}

impl RewindEntry {
    pub fn sanitized(mut self) -> Self {
        self.summary = sanitize_single_line(&self.summary);
        self
    }

    /// Headline text shown in the rewind picker.
    pub fn headline(&self) -> String {
        if self.summary.is_empty() {
            sanitize_single_line(&self.prompt_text)
        } else {
            self.summary.clone()
        }
    }
}

/// Interactive `/rewind` overlay state.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RewindOverlay {
    entries: Vec<RewindEntry>,
    filter: FilterInput,
    selected: usize,
    /// Whether the operator has explicitly moved selection or filtered this overlay.
    selection_moved: bool,
    /// Whether the current entries are synthetic transcript-position fallbacks whose IDs must
    /// never be matched against real host `entry_id`s when host checkpoints arrive.
    is_fallback: bool,
}

impl RewindOverlay {
    /// Construct a `/rewind` overlay (newest rewindable turn first).
    pub fn new(entries: Vec<RewindEntry>) -> Self {
        Self::build(entries, false)
    }

    /// Construct a `/rewind` overlay populated with synthetic fallback transcript positions.
    pub(crate) fn new_fallback(entries: Vec<RewindEntry>) -> Self {
        Self::build(entries, true)
    }

    fn build(entries: Vec<RewindEntry>, is_fallback: bool) -> Self {
        Self {
            entries: entries
                .into_iter()
                .take(MAX_REWIND_ENTRIES)
                .map(RewindEntry::sanitized)
                .collect(),
            filter: FilterInput::default(),
            selected: 0,
            selection_moved: false,
            is_fallback,
        }
    }

    /// Replace rewind points. Preserves the highlighted checkpoint by `entry_id` only if the
    /// operator explicitly moved selection on real (non-fallback) entries; otherwise resets to
    /// the newest checkpoint (`0`).
    pub fn set_entries(&mut self, entries: Vec<RewindEntry>) {
        let prev_id = (self.selection_moved && !self.is_fallback)
            .then(|| self.selected().map(|entry| entry.entry_id))
            .flatten();
        if self.is_fallback {
            self.is_fallback = false;
            self.selection_moved = false;
        }
        self.entries = entries
            .into_iter()
            .take(MAX_REWIND_ENTRIES)
            .map(RewindEntry::sanitized)
            .collect();
        let visible = self.visible();
        self.selected = match prev_id {
            Some(id) => visible
                .iter()
                .position(|entry| entry.entry_id == id)
                .unwrap_or_else(|| self.selected.min(visible.len().saturating_sub(1))),
            None => 0,
        };
    }

    pub fn filter(&self) -> &FilterInput {
        &self.filter
    }

    pub(crate) fn edit_filter(&mut self, edit: impl FnOnce(&mut FilterInput)) {
        edit(&mut self.filter);
        self.selected = 0;
        self.selection_moved = true;
    }

    pub fn total(&self) -> usize {
        self.entries.len()
    }

    pub fn visible(&self) -> Vec<&RewindEntry> {
        let query = self.filter.text();
        self.entries
            .iter()
            .filter(|entry| {
                query.is_empty()
                    || subsequence_score(query, &entry.prompt_text).is_some()
                    || subsequence_score(query, &entry.summary).is_some()
            })
            .collect()
    }

    pub fn selected_index(&self) -> usize {
        let len = self.visible().len();
        self.selected.min(len.saturating_sub(1))
    }

    pub fn selected(&self) -> Option<&RewindEntry> {
        self.visible().into_iter().nth(self.selected_index())
    }

    pub(crate) fn move_selection(&mut self, step: SelectionStep) {
        let len = self.visible().len();
        if len > 0 {
            self.selection_moved = true;
        }
        self.selected = step.apply(self.selected, len);
    }
}
