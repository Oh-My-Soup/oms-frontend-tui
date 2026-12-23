//! Editing of the draft: cursor, prompt history and popup selection.

use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation};

use crate::slash::{PopupEntry, slash_popup_entries};

/// Multi-line cursor-aware composer editor state with prompt history & live `/` popup filtering.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ComposerEditor {
    text: String,
    cursor_byte: usize,
    history: Vec<String>,
    history_index: Option<usize>,
    saved_draft: Option<(String, usize)>,
    popup_selected: usize,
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

    /// Currently highlighted index inside the slash-command popup.
    pub fn popup_selected(&self) -> usize {
        self.popup_selected
    }

    /// Submitted prompt history entries.
    pub fn history(&self) -> &[String] {
        &self.history
    }

    /// Whether any text, history, or popup interaction has occurred.
    pub fn has_activity(&self) -> bool {
        !self.text.is_empty() || !self.history.is_empty() || self.popup_selected > 0
    }

    /// Replace the entire draft text and move the cursor to the end.
    pub fn set_text(&mut self, next: impl Into<String>) {
        self.text = next.into();
        self.cursor_byte = self.text.len();
        self.popup_selected = 0;
        self.popup_dismissed = false;
        self.detach_history();
    }

    /// Clear the current draft text and close any active popup.
    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor_byte = 0;
        self.popup_selected = 0;
        self.popup_dismissed = false;
        self.detach_history();
    }

    /// Insert a single Unicode scalar at the cursor position.
    pub fn insert_char(&mut self, ch: char) {
        let idx = self.clamped_grapheme_boundary(self.cursor_byte);
        self.text.insert(idx, ch);
        self.cursor_byte = idx + ch.len_utf8();
        self.popup_selected = 0;
        self.popup_dismissed = false;
        self.detach_history();
    }

    /// Insert a UTF-8 string slice at the cursor position.
    pub fn insert_str(&mut self, fragment: &str) {
        let idx = self.clamped_grapheme_boundary(self.cursor_byte);
        self.text.insert_str(idx, fragment);
        self.cursor_byte = idx + fragment.len();
        self.popup_selected = 0;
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
            self.popup_selected = 0;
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
            self.popup_selected = 0;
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
            self.popup_selected = 0;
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
            self.popup_selected = 0;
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
        self.popup_selected = 0;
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
        self.popup_selected = 0;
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

    /// Move selection up in the `/` popup (`Up` arrow).
    pub fn popup_up(&mut self) {
        let len = self.matching_popup_items().len();
        if len == 0 {
            return;
        }
        let cur = self.popup_selected.min(len - 1);
        self.popup_selected = if cur == 0 { len - 1 } else { cur - 1 };
    }

    /// Move selection down in the `/` popup (`Down` arrow).
    pub fn popup_down(&mut self) {
        let len = self.matching_popup_items().len();
        if len == 0 {
            return;
        }
        let cur = self.popup_selected.min(len - 1);
        self.popup_selected = (cur + 1) % len;
    }

    /// Autocomplete the highlighted `/` popup entry into the editor (`Tab`).
    pub fn popup_tab_complete(&mut self) -> bool {
        let items = self.matching_popup_items();
        if items.is_empty() {
            return false;
        }
        #[expect(
            clippy::indexing_slicing,
            reason = "items is non-empty and the index is capped at len - 1"
        )]
        let entry = &items[self.popup_selected.min(items.len() - 1)];
        self.text.clone_from(&entry.completion);
        self.cursor_byte = self.text.len();
        self.popup_selected = 0;
        self.detach_history();
        true
    }

    /// Accept the highlighted `/` popup entry on `Enter`:
    /// - If something has to follow the entry (`/theme` or `/shape` without an argument), expands
    ///   into `"/theme "` / `"/shape "` and returns `None` so the sub-option picker opens.
    /// - Otherwise returns `Some(resolved_command)` and clears the composer!
    pub fn popup_enter_accept(&mut self) -> Option<String> {
        let items = self.matching_popup_items();
        if items.is_empty() {
            return None;
        }
        #[expect(
            clippy::indexing_slicing,
            reason = "items is non-empty and the index is capped at len - 1"
        )]
        let entry = &items[self.popup_selected.min(items.len() - 1)];
        if entry.opens_sub_options {
            self.text.clone_from(&entry.completion);
            self.cursor_byte = self.text.len();
            self.popup_selected = 0;
            self.detach_history();
            None
        } else {
            // `Tab` leaves room for an argument that can be left out.
            let cmd = entry.completion.trim_end().to_owned();
            self.history.push(cmd.clone());
            self.clear();
            Some(cmd)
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
