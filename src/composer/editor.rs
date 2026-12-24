//! Editing of the draft: cursor, prompt history and popup selection.

use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation};

use crate::{
    overlay::SelectionStep,
    slash::{PopupEntry, is_complete_without, slash_popup_entries},
};

/// Multi-line cursor-aware composer editor state with prompt history & live `/` popup filtering.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ComposerEditor {
    text: String,
    cursor_byte: usize,
    history: Vec<String>,
    history_index: Option<usize>,
    saved_draft: Option<(String, usize)>,
    /// The popup entry that a key has chosen.
    popup_selected: Option<usize>,
    popup_dismissed: bool,
}

impl ComposerEditor {
    /// Construct an empty composer editor.
    pub fn new() -> Self {
        Self::default()
    }

    /// Current UTF-8 draft text.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Whether the draft is empty.
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Current byte offset of the caret within `text()`.
    pub fn cursor_byte(&self) -> usize {
        self.clamped_grapheme_boundary(self.cursor_byte)
    }

    /// Submitted prompt history entries.
    pub fn history(&self) -> &[String] {
        &self.history
    }

    /// Whether any text, history, or popup interaction has occurred.
    pub fn has_activity(&self) -> bool {
        !self.text.is_empty() || !self.history.is_empty() || self.popup_selected.is_some()
    }

    /// Replace the entire draft text and move the cursor to the end.
    pub fn set_text(&mut self, next: impl Into<String>) {
        self.text = next.into();
        self.cursor_byte = self.text.len();
        self.popup_selected = None;
        self.popup_dismissed = false;
        self.detach_history();
    }

    /// Clear the current draft text and close any active popup.
    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor_byte = 0;
        self.popup_selected = None;
        self.popup_dismissed = false;
        self.detach_history();
    }

    /// Insert a single Unicode scalar at the cursor position.
    pub fn insert_char(&mut self, ch: char) {
        let idx = self.clamped_grapheme_boundary(self.cursor_byte);
        self.text.insert(idx, ch);
        self.cursor_byte = idx + ch.len_utf8();
        self.popup_selected = None;
        self.popup_dismissed = false;
        self.detach_history();
    }

    /// Insert a UTF-8 string slice at the cursor position.
    pub fn insert_str(&mut self, fragment: &str) {
        let idx = self.clamped_grapheme_boundary(self.cursor_byte);
        self.text.insert_str(idx, fragment);
        self.cursor_byte = idx + fragment.len();
        self.popup_selected = None;
        self.popup_dismissed = false;
        self.detach_history();
    }

    /// Insert a newline (`\n`) at the cursor position (`Shift+Enter` / `Alt+Enter` / `Ctrl+J`).
    pub fn insert_newline(&mut self) {
        self.insert_char('\n');
    }

    /// Delete the extended grapheme cluster immediately before the cursor (`Backspace` / `Ctrl+H`).
    #[expect(
        clippy::string_slice,
        reason = "idx from clamped_grapheme_boundary is a char boundary within text"
    )]
    pub fn backspace(&mut self) {
        let idx = self.clamped_grapheme_boundary(self.cursor_byte);
        if idx == 0 {
            return;
        }
        if let Some((prev_idx, _)) = self.text[..idx].grapheme_indices(true).next_back() {
            self.text.drain(prev_idx..idx);
            self.cursor_byte = prev_idx;
            self.popup_selected = None;
            self.popup_dismissed = false;
            self.detach_history();
        }
    }

    /// Delete the extended grapheme cluster under the cursor (`Delete` / `Ctrl+D`).
    #[expect(
        clippy::string_slice,
        reason = "idx from clamped_grapheme_boundary is a char boundary within text"
    )]
    pub fn delete_char(&mut self) {
        let idx = self.clamped_grapheme_boundary(self.cursor_byte);
        if let Some((_, grapheme)) = self.text[idx..].grapheme_indices(true).next() {
            let end = idx + grapheme.len();
            self.text.drain(idx..end);
            self.cursor_byte = idx;
            self.popup_selected = None;
            self.detach_history();
        }
    }

    /// Delete the preceding word (or newline) before the cursor using Unicode grapheme clusters
    /// (`Ctrl+W` / `Ctrl+Backspace` / `Alt+Backspace`).
    #[expect(
        clippy::string_slice,
        reason = "idx from clamped_grapheme_boundary is a char boundary within text"
    )]
    #[expect(
        clippy::indexing_slicing,
        reason = "pos starts at graphemes.len(), only decreases, and is checked > 0 before pos - 1"
    )]
    pub fn delete_word_backward(&mut self) {
        let idx = self.clamped_grapheme_boundary(self.cursor_byte);
        if idx == 0 {
            return;
        }
        let graphemes: Vec<(usize, &str)> = self.text[..idx].grapheme_indices(true).collect();
        let mut pos = graphemes.len();
        if pos > 0 && is_newline_grapheme(graphemes[pos - 1].1) {
            pos -= 1;
        } else {
            while pos > 0 && is_inline_whitespace(graphemes[pos - 1].1) {
                pos -= 1;
            }
            while pos > 0
                && !is_newline_grapheme(graphemes[pos - 1].1)
                && !is_inline_whitespace(graphemes[pos - 1].1)
            {
                pos -= 1;
            }
        }
        let start = graphemes.get(pos).map_or(idx, |(byte_off, _)| *byte_off);
        if start < idx {
            self.text.drain(start..idx);
            self.cursor_byte = start;
            self.popup_selected = None;
            self.popup_dismissed = false;
            self.detach_history();
        }
    }

    /// Kill from the cursor to the end of the current line (or join with the next line if already
    /// positioned on a newline), matching readline `Ctrl+K`.
    #[expect(
        clippy::string_slice,
        reason = "idx from clamped_grapheme_boundary is a char boundary within text"
    )]
    pub fn kill_to_end(&mut self) {
        let idx = self.clamped_grapheme_boundary(self.cursor_byte);
        if idx >= self.text.len() {
            return;
        }
        let end = if self.text[idx..].starts_with('\n') {
            idx + 1
        } else {
            self.text[idx..]
                .find('\n')
                .map_or(self.text.len(), |rel| idx + rel)
        };
        if end > idx {
            self.text.drain(idx..end);
            self.cursor_byte = idx;
            self.popup_selected = None;
            self.popup_dismissed = false;
            self.detach_history();
        }
    }

    /// Move the cursor left by one extended grapheme cluster.
    #[expect(
        clippy::string_slice,
        reason = "idx from clamped_grapheme_boundary is a char boundary within text"
    )]
    pub fn move_left(&mut self) {
        let idx = self.clamped_grapheme_boundary(self.cursor_byte);
        if idx == 0 {
            return;
        }
        if let Some((prev_idx, _)) = self.text[..idx].grapheme_indices(true).next_back() {
            self.cursor_byte = prev_idx;
        }
    }

    /// Move the cursor right by one extended grapheme cluster.
    #[expect(
        clippy::string_slice,
        reason = "idx from clamped_grapheme_boundary is a char boundary within text"
    )]
    pub fn move_right(&mut self) {
        let idx = self.clamped_grapheme_boundary(self.cursor_byte);
        if let Some((_, grapheme)) = self.text[idx..].grapheme_indices(true).next() {
            self.cursor_byte = idx + grapheme.len();
        }
    }

    /// Move the cursor to the start of the current line.
    #[expect(
        clippy::string_slice,
        reason = "idx from clamped_grapheme_boundary is a char boundary within text"
    )]
    pub fn move_home(&mut self) {
        let idx = self.clamped_grapheme_boundary(self.cursor_byte);
        let line_start = self.text[..idx]
            .rfind('\n')
            .map_or(0, |newline| newline + 1);
        self.cursor_byte = line_start;
    }

    /// Move the cursor to the end of the current line.
    #[expect(
        clippy::string_slice,
        reason = "idx from clamped_grapheme_boundary is a char boundary within text"
    )]
    pub fn move_end(&mut self) {
        let idx = self.clamped_grapheme_boundary(self.cursor_byte);
        let line_end = self.text[idx..]
            .find('\n')
            .map_or(self.text.len(), |rel| idx + rel);
        self.cursor_byte = line_end;
    }

    /// Navigate backward in submitted prompt history, preserving any unsent draft on first entry.
    pub fn history_prev(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let next_idx = match self.history_index {
            None => {
                self.saved_draft = Some((self.text.clone(), self.cursor_byte()));
                self.history.len() - 1
            }
            Some(0) => 0,
            Some(i) => i - 1,
        };
        self.history_index = Some(next_idx);
        #[expect(
            clippy::indexing_slicing,
            reason = "history is non-empty, never shrinks, and next_idx is at most len - 1"
        )]
        let recalled = &self.history[next_idx];
        self.text.clone_from(recalled);
        self.cursor_byte = self.text.len();
        self.popup_selected = None;
        self.popup_dismissed = false;
    }

    /// Navigate forward in submitted prompt history, restoring the saved draft when walking
    /// past the newest history entry.
    pub fn history_next(&mut self) {
        let Some(curr) = self.history_index else {
            return;
        };
        if curr + 1 < self.history.len() {
            let next = curr + 1;
            self.history_index = Some(next);
            #[expect(
                clippy::indexing_slicing,
                reason = "next < history.len() is checked above"
            )]
            let recalled = &self.history[next];
            self.text.clone_from(recalled);
            self.cursor_byte = self.text.len();
        } else {
            self.history_index = None;
            if let Some((draft, cursor)) = self.saved_draft.take() {
                self.text = draft;
                self.cursor_byte = self.clamped_grapheme_boundary(cursor);
            } else {
                self.text.clear();
                self.cursor_byte = 0;
            }
        }
        self.popup_selected = None;
        self.popup_dismissed = false;
    }

    /// Consume and clear the current draft, recording non-empty text in history.
    pub fn take_submission(&mut self) -> String {
        let submitted = self.text.clone();
        if !submitted.trim().is_empty() {
            self.history.push(submitted.clone());
        }
        self.clear();
        submitted
    }

    /// Dismiss the active `/` popup (`Esc`).
    pub fn dismiss_popup(&mut self) {
        self.popup_dismissed = true;
    }

    /// Compute all live-filtered `/` popup entries for the current draft.
    pub fn matching_popup_items(&self) -> Vec<PopupEntry> {
        if self.popup_dismissed || !self.text.starts_with('/') || self.text.contains('\n') {
            return Vec::new();
        }
        slash_popup_entries(&self.text)
    }

    /// Whether the `/` slash-command completion popup is currently visible.
    pub fn is_slash_popup_open(&self) -> bool {
        !self.matching_popup_items().is_empty()
    }

    /// The entry that the popup highlights. `items` are the entries for the draft.
    ///
    /// The first one is highlighted without a key only if the draft needs it. If the draft is a
    /// complete command, `Enter` runs just that.
    pub(super) fn highlighted(&self, items: &[PopupEntry]) -> Option<usize> {
        let last = items.len().checked_sub(1)?;
        match self.popup_selected {
            Some(selected) => Some(selected.min(last)),
            None => (!is_complete_without(&self.text, items)).then_some(0),
        }
    }

    /// Move the highlight in the `/` popup (`Up` and `Down`). If there is none yet, a list of
    /// values starts at `current`, the value that is set now.
    pub(crate) fn popup_step(&mut self, step: SelectionStep, current: Option<&str>) {
        let items = self.matching_popup_items();
        if items.is_empty() {
            return;
        }
        let next = if let Some(selected) = self.highlighted(&items) {
            step.apply(selected, items.len())
        } else {
            let edge = if step == SelectionStep::Previous {
                SelectionStep::Last
            } else {
                SelectionStep::First
            };
            current
                .and_then(|value| {
                    items
                        .iter()
                        .position(|item| item.label.split(' ').next_back() == Some(value))
                })
                .unwrap_or_else(|| edge.apply(0, items.len()))
        };
        self.popup_selected = Some(next);
    }

    /// Autocomplete the highlighted `/` popup entry into the editor (`Tab`).
    pub fn popup_tab_complete(&mut self) -> bool {
        let items = self.matching_popup_items();
        let Some(entry) = self.highlighted(&items).and_then(|index| items.get(index)) else {
            return false;
        };
        self.complete_draft(entry);
        true
    }

    /// Accept the `/` popup on `Enter`:
    /// - If something has to follow the highlighted entry (`/theme` or `/shape` without an
    ///   argument), expands into `"/theme "` / `"/shape "` and returns `None` so the sub-option
    ///   picker opens.
    /// - Otherwise clears the composer and returns the command of the highlighted entry, or the
    ///   draft if no entry is highlighted.
    pub fn popup_enter_accept(&mut self) -> Option<String> {
        let items = self.matching_popup_items();
        if items.is_empty() {
            return None;
        }
        let entry = self.highlighted(&items).and_then(|index| items.get(index));
        if let Some(entry) = entry.filter(|entry| entry.opens_sub_options) {
            self.complete_draft(entry);
            return None;
        }
        // `Tab` leaves room for an argument that can be left out.
        let cmd = entry
            .map_or(self.text.as_str(), |entry| entry.completion.as_str())
            .trim_end()
            .to_owned();
        self.history.push(cmd.clone());
        self.clear();
        Some(cmd)
    }

    fn complete_draft(&mut self, entry: &PopupEntry) {
        self.text.clone_from(&entry.completion);
        self.cursor_byte = self.text.len();
        self.popup_selected = None;
        self.detach_history();
    }

    /// Make the text that was submitted last the draft again, because it was refused.
    pub(crate) fn take_back_submission(&mut self) {
        if let Some(text) = self.history.pop() {
            self.set_text(text);
        }
    }

    fn detach_history(&mut self) {
        self.history_index = None;
        self.saved_draft = None;
    }

    /// The last border between two grapheme clusters that is not behind `idx`.
    fn clamped_grapheme_boundary(&self, idx: usize) -> usize {
        let clamped = idx.min(self.text.len());
        // Looks only at the text around the position, which can be far into a large paste.
        let mut cursor = GraphemeCursor::new(clamped, self.text.len(), true);
        match cursor.is_boundary(&self.text, 0) {
            Ok(true) => clamped,
            _ => cursor
                .prev_boundary(&self.text, 0)
                .ok()
                .flatten()
                .unwrap_or(0),
        }
    }
}

pub(super) fn is_newline_grapheme(grapheme: &str) -> bool {
    grapheme == "\n" || grapheme == "\r\n" || grapheme == "\r"
}

fn is_inline_whitespace(grapheme: &str) -> bool {
    !is_newline_grapheme(grapheme) && grapheme.chars().all(char::is_whitespace)
}
