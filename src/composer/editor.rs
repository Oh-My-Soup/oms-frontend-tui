//! Multi-line cursor-aware composer editor: readline motion, undo/redo, kill ring,
//! atomic chips (`AtomDocument`), attachment bar, prompt history, and completion popups.

use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation};

use super::{
    atom_doc::{AtomDocument, AtomFragment, AtomKind, MAX_ATOMS_PER_DOCUMENT},
    attachments::{ComposerAttachment, MAX_COMPOSER_ATTACHMENTS},
    editor_motion::{
        CharJumpDirection, find_char_backward, find_char_forward, line_display_col, move_down_line,
        move_up_line, word_left_byte, word_right_byte,
    },
    kill_ring::{KillDirection, KillRing},
    undo::{UndoSnapshot, UndoStack},
};
use crate::{
    overlay::SelectionStep,
    slash::{PopupEntry, is_complete_without, slash_popup_entries},
    tsp::sanitize_terminal_text,
};

/// Maximum prompt history entries retained in memory (`CS-37`).
const MAX_HISTORY_ENTRIES: usize = 512;

/// Multi-line cursor-aware composer editor state with readline editing, undo/redo,
/// kill ring, atomic chips, attachments, prompt history, and live completion popups.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ComposerEditor {
    doc: AtomDocument,
    cursor_byte: usize,
    preferred_col: Option<usize>,
    history: Vec<String>,
    history_index: Option<usize>,
    saved_draft: Option<(AtomDocument, usize)>,
    /// The popup entry that a key has chosen.
    popup_selected: Option<usize>,
    popup_dismissed: bool,
    kill_ring: KillRing,
    undo_stack: UndoStack,
    pending_char_jump: Option<CharJumpDirection>,
    raw_paste_armed: bool,
    attachments: Vec<ComposerAttachment>,
}

impl ComposerEditor {
    /// Construct an empty composer editor.
    pub fn new() -> Self {
        Self::default()
    }

    /// Current UTF-8 display draft text (including inline chip labels).
    pub fn text(&self) -> &str {
        self.doc.text()
    }

    /// Underlying [`AtomDocument`] storing inline atomic chips and draft text.
    pub fn document(&self) -> &AtomDocument {
        &self.doc
    }

    /// Draft text with all collapsed `[Paste #N]` chips expanded to their full content.
    pub fn expanded_text(&self) -> String {
        self.doc.expand_for_submission()
    }

    /// Whether the draft is empty (ignoring attachments).
    pub fn is_empty(&self) -> bool {
        self.doc.text().is_empty()
    }

    /// Current byte offset of the caret within [`Self::text`].
    pub fn cursor_byte(&self) -> usize {
        self.clamped_grapheme_boundary(self.cursor_byte)
    }

    /// Submitted prompt history entries.
    pub fn history(&self) -> &[String] {
        &self.history
    }

    /// Seed or merge host-provided prompt history entries (bounded to `MAX_HISTORY_ENTRIES`).
    pub fn seed_history(&mut self, entries: Vec<String>) {
        self.history = entries
            .into_iter()
            .filter(|entry| !entry.trim().is_empty())
            .rev()
            .take(MAX_HISTORY_ENTRIES)
            .collect();
        self.history.reverse();
        self.detach_history();
    }

    /// Active attachments shown in the composer chip bar.
    pub fn attachments(&self) -> &[ComposerAttachment] {
        &self.attachments
    }

    /// Attach an image, audio, or file chip to the composer draft.
    /// Returns `false` if [`MAX_COMPOSER_ATTACHMENTS`] has already been reached.
    pub fn attach(&mut self, attachment: ComposerAttachment) -> bool {
        if self.attachments.len() >= MAX_COMPOSER_ATTACHMENTS {
            return false;
        }
        self.attachments.push(attachment);
        true
    }

    /// Remove an attachment chip by ID. Returns `true` if removed.
    pub fn remove_attachment(&mut self, id: u64) -> bool {
        let before = self.attachments.len();
        self.attachments.retain(|att| att.id != id);
        self.attachments.len() != before
    }

    /// Replace the composer attachment list (used by `/rewind` restoration).
    pub fn set_attachments(&mut self, attachments: Vec<ComposerAttachment>) {
        self.attachments = attachments
            .into_iter()
            .take(MAX_COMPOSER_ATTACHMENTS)
            .collect();
    }

    /// Drain and return all current composer attachments.
    pub fn take_attachments(&mut self) -> Vec<ComposerAttachment> {
        std::mem::take(&mut self.attachments)
    }

    /// Readline kill ring state.
    pub fn kill_ring(&self) -> &KillRing {
        &self.kill_ring
    }

    /// Number of available undo snapshots.
    pub fn undo_depth(&self) -> usize {
        self.undo_stack.undo_len()
    }

    /// Number of available redo snapshots.
    pub fn redo_depth(&self) -> usize {
        self.undo_stack.redo_len()
    }

    /// Pending `Ctrl+]` character jump direction, if armed.
    pub const fn pending_char_jump(&self) -> Option<CharJumpDirection> {
        self.pending_char_jump
    }

    /// Arm a `Ctrl+]` character jump so the next typed character moves the caret to it.
    pub fn arm_char_jump(&mut self, direction: CharJumpDirection) {
        self.pending_char_jump = Some(direction);
    }

    /// Cancel any armed `Ctrl+]` character jump.
    pub fn cancel_char_jump(&mut self) {
        self.pending_char_jump = None;
    }

    /// Execute an armed character jump toward `target`. Returns `true` if a jump was armed.
    pub fn apply_char_jump(&mut self, target: char) -> bool {
        let Some(direction) = self.pending_char_jump.take() else {
            return false;
        };
        let cur = self.cursor_byte();
        let next = match direction {
            CharJumpDirection::Forward => find_char_forward(self.doc.text(), cur, target),
            CharJumpDirection::Backward => find_char_backward(self.doc.text(), cur, target),
        };
        if let Some(pos) = next {
            self.cursor_byte = self.doc.clamp_cursor(pos, cur);
            self.preferred_col = None;
            self.kill_ring.break_chain();
        }
        true
    }

    /// Arm raw paste mode (`Ctrl+Shift+V`) so the next large paste inserts uncollapsed text.
    pub fn arm_raw_paste(&mut self) {
        self.raw_paste_armed = true;
    }

    /// Consume and return whether raw paste mode was armed.
    pub fn take_raw_paste_armed(&mut self) -> bool {
        std::mem::replace(&mut self.raw_paste_armed, false)
    }

    /// Whether any text, attachment, history, or popup interaction has occurred.
    pub fn has_activity(&self) -> bool {
        !self.doc.text().is_empty()
            || !self.attachments.is_empty()
            || !self.history.is_empty()
            || self.popup_selected.is_some()
    }

    /// Replace the entire draft text and move the cursor to the end.
    pub fn set_text(&mut self, next: impl Into<String>) {
        self.record_undo();
        self.doc.set_plain_text(next.into());
        self.cursor_byte = self.doc.text().len();
        self.after_mutation(true);
    }

    /// Replace draft text from an external `$EDITOR` invocation, sanitizing terminal controls.
    pub fn apply_external_edit(&mut self, edited: impl AsRef<str>) {
        let normalized = edited.as_ref().replace("\r\n", "\n").replace('\r', "\n");
        let clean = sanitize_terminal_text(&normalized);
        self.set_text(clean);
    }

    /// Clear the current draft text, inline atoms, attachments, and close any active popup.
    pub fn clear(&mut self) {
        if !self.doc.text().is_empty() || !self.doc.atoms().is_empty() {
            self.record_undo();
        }
        self.doc.set_plain_text(String::new());
        self.cursor_byte = 0;
        self.attachments.clear();
        self.after_mutation(true);
    }

    /// Insert a single Unicode scalar at the cursor position.
    pub fn insert_char(&mut self, ch: char) {
        self.record_undo();
        let idx = self.cursor_byte();
        let mut buf = [0u8; 4];
        let slice = ch.encode_utf8(&mut buf);
        let (_, new_cursor, _) = self.doc.replace_plain_range(idx, idx, slice);
        self.cursor_byte = new_cursor;
        self.after_mutation(true);
    }

    /// Insert a UTF-8 string slice at the cursor position.
    pub fn insert_str(&mut self, fragment: &str) {
        if fragment.is_empty() {
            return;
        }
        self.record_undo();
        let idx = self.cursor_byte();
        let (_, new_cursor, _) = self.doc.replace_plain_range(idx, idx, fragment);
        self.cursor_byte = new_cursor;
        self.after_mutation(true);
    }

    /// Insert sanitized pasted text, auto-collapsing pastes `> 10` lines or `> 1,000` chars into
    /// an inline `[Paste #N]` atomic chip unless `raw` is `true` (or `Ctrl+Shift+V` was armed)
    /// or [`MAX_ATOMS_PER_DOCUMENT`] has already been reached.
    ///
    /// Returns `Some(paste_number)` when collapsed into a chip, or `None` when inserted verbatim.
    pub fn insert_pasted_text(&mut self, clean_text: &str, raw: bool) -> Option<usize> {
        if clean_text.is_empty() {
            return None;
        }
        let force_raw = raw || self.take_raw_paste_armed();
        if !force_raw
            && AtomDocument::should_collapse_paste(clean_text)
            && self.doc.atoms().len() < MAX_ATOMS_PER_DOCUMENT
        {
            self.record_undo();
            let idx = self.cursor_byte();
            let (new_cursor, paste_number) =
                self.doc.insert_collapsed_paste(idx, clean_text.to_owned());
            self.cursor_byte = new_cursor;
            self.after_mutation(true);
            return (paste_number > 0).then_some(paste_number);
        }
        self.insert_str(clean_text);
        None
    }

    /// Insert an inline atomic chip (paste or attachment reference) at the cursor.
    pub fn insert_atom(&mut self, label: impl Into<String>, kind: AtomKind) -> u64 {
        self.record_undo();
        let idx = self.cursor_byte();
        let (new_cursor, atom_id) = self.doc.insert_atom(idx, label, kind);
        self.cursor_byte = new_cursor;
        self.after_mutation(true);
        atom_id
    }

    /// Expand a collapsed `[Paste #N]` chip back into editable raw text.
    pub fn expand_paste_chip(&mut self, paste_number: usize) -> bool {
        self.expand_paste_with(|doc| doc.expand_paste_chip(paste_number))
    }

    /// Expand any collapsed `[Paste #N]` chip touching the cursor.
    pub fn expand_paste_at_cursor(&mut self) -> bool {
        let cur = self.cursor_byte();
        self.expand_paste_with(|doc| doc.expand_paste_at(cur))
    }

    /// Run `expand`, which returns the new cursor if it has expanded a chip.
    fn expand_paste_with(
        &mut self,
        expand: impl FnOnce(&mut AtomDocument) -> Option<usize>,
    ) -> bool {
        let snapshot = self.snapshot();
        let Some(new_cursor) = expand(&mut self.doc) else {
            return false;
        };
        self.undo_stack.record(snapshot);
        self.cursor_byte = new_cursor;
        self.after_mutation(true);
        true
    }

    /// Replace byte range `[start..end]` with `replacement`, placing cursor at end of replacement.
    pub fn replace_range(&mut self, start: usize, end: usize, replacement: &str) {
        self.record_undo();
        let (_, new_cursor, _) = self.doc.replace_plain_range(start, end, replacement);
        self.cursor_byte = new_cursor;
        self.after_mutation(true);
    }

    /// Insert a newline (`\n`) at the cursor position (`Shift+Enter` / `Alt+Enter` / `Ctrl+J`).
    pub fn insert_newline(&mut self) {
        self.insert_char('\n');
    }

    /// Delete the extended grapheme cluster (or atomic chip) immediately before the cursor
    /// (`Backspace` / `Ctrl+H`).
    pub fn backspace(&mut self) {
        let idx = self.cursor_byte();
        if idx == 0 {
            return;
        }
        let Some(before) = self.doc.text().get(..idx) else {
            return;
        };
        if let Some((prev_idx, _)) = before.grapheme_indices(true).next_back() {
            self.record_undo();
            let (start, _, _) = self.doc.replace_plain_range(prev_idx, idx, "");
            self.cursor_byte = start;
            self.after_mutation(true);
        }
    }

    /// Delete the extended grapheme cluster (or atomic chip) under the cursor (`Delete` / `Ctrl+D`).
    pub fn delete_char(&mut self) {
        let idx = self.cursor_byte();
        let Some(grapheme_len) = self
            .doc
            .text()
            .get(idx..)
            .and_then(|after| after.grapheme_indices(true).next())
            .map(|(_, grapheme)| grapheme.len())
        else {
            return;
        };
        self.record_undo();
        let end = idx.saturating_add(grapheme_len);
        let (start, _, _) = self.doc.replace_plain_range(idx, end, "");
        self.cursor_byte = start;
        self.after_mutation(true);
    }

    /// Delete the preceding word (or newline) before the cursor using Unicode grapheme clusters
    /// (`Ctrl+W` / `Ctrl+Backspace` / `Alt+Backspace`), pushing the killed text onto the kill ring.
    pub fn delete_word_backward(&mut self) {
        let idx = self.cursor_byte();
        if idx == 0 {
            return;
        }
        let Some(before) = self.doc.text().get(..idx) else {
            return;
        };
        let graphemes: Vec<(usize, &str)> = before.grapheme_indices(true).collect();
        let mut pos = graphemes.len();
        if pos
            .checked_sub(1)
            .and_then(|prev| graphemes.get(prev))
            .is_some_and(|(_, grapheme)| is_newline_grapheme(grapheme))
        {
            pos -= 1;
        } else {
            while let Some((_, grapheme)) = pos.checked_sub(1).and_then(|prev| graphemes.get(prev))
            {
                if !is_inline_whitespace(grapheme) {
                    break;
                }
                pos -= 1;
            }
            while let Some((_, grapheme)) = pos.checked_sub(1).and_then(|prev| graphemes.get(prev))
            {
                if is_newline_grapheme(grapheme) || is_inline_whitespace(grapheme) {
                    break;
                }
                pos -= 1;
            }
        }
        let start = graphemes.get(pos).map_or(idx, |(byte_off, _)| *byte_off);
        if start < idx {
            self.record_undo();
            let (snapped_start, _, killed) =
                self.doc.replace_range_extract_fragment(start, idx, "");
            self.cursor_byte = snapped_start;
            self.kill_ring
                .push_fragment(&killed, KillDirection::Backward);
            self.after_mutation(false);
        }
    }

    /// Delete the next word after the cursor (`Alt+D` / `Ctrl+Delete`), pushing onto the kill ring.
    pub fn delete_word_forward(&mut self) {
        let idx = self.cursor_byte();
        let end = word_right_byte(self.doc.text(), idx);
        if end > idx {
            self.record_undo();
            let (snapped_start, _, killed) = self.doc.replace_range_extract_fragment(idx, end, "");
            self.cursor_byte = snapped_start;
            self.kill_ring
                .push_fragment(&killed, KillDirection::Forward);
            self.after_mutation(false);
        }
    }

    /// Kill from the cursor to the start of the current line (`Ctrl+U`, GNU readline
    /// `unix-line-discard`), pushing the killed fragment onto the kill ring.
    pub fn kill_to_line_start(&mut self) {
        let idx = self.cursor_byte();
        if idx == 0 {
            return;
        }
        let Some(before) = self.doc.text().get(..idx) else {
            return;
        };
        let line_start = before.rfind('\n').map_or(0, |newline| newline + 1);
        if line_start < idx {
            self.record_undo();
            let (snapped_start, _, killed) =
                self.doc.replace_range_extract_fragment(line_start, idx, "");
            self.cursor_byte = snapped_start;
            self.kill_ring
                .push_fragment(&killed, KillDirection::Backward);
            self.after_mutation(false);
        }
    }

    /// Kill from the cursor to the end of the current line (or join with the next line if already
    /// positioned on a newline), matching readline `Ctrl+K` and pushing onto the kill ring.
    pub fn kill_to_end(&mut self) {
        let idx = self.cursor_byte();
        let Some(after) = self.doc.text().get(idx..) else {
            return;
        };
        if after.is_empty() {
            return;
        }
        let end = if after.starts_with('\n') {
            idx.saturating_add(1)
        } else {
            after
                .find('\n')
                .map_or(self.doc.text().len(), |rel| idx.saturating_add(rel))
        };
        if end > idx {
            self.record_undo();
            let (snapped_start, _, killed) = self.doc.replace_range_extract_fragment(idx, end, "");
            self.cursor_byte = snapped_start;
            self.kill_ring
                .push_fragment(&killed, KillDirection::Forward);
            self.after_mutation(false);
        }
    }

    /// Yank the most recently killed fragment (including collapsed chips) at the cursor (`Ctrl+Y`).
    pub fn yank(&mut self) -> bool {
        let idx = self.cursor_byte();
        let Some(fragment) = self.kill_ring.start_yank(idx) else {
            return false;
        };
        self.record_undo();
        let (snapped_start, new_cursor) = self.doc.replace_range_with_fragment(idx, idx, &fragment);
        self.kill_ring.update_yank_bounds(snapped_start, new_cursor);
        self.cursor_byte = new_cursor;
        self.after_mutation(false);
        true
    }

    /// Replace the immediately preceding `Ctrl+Y` yank with the next older kill-ring entry (`Alt+Y`).
    pub fn yank_pop(&mut self) -> bool {
        let Some((start, end, replacement)) = self.kill_ring.rotate_yank() else {
            return false;
        };
        if end > self.doc.text().len() || start > end {
            self.kill_ring.break_chain();
            return false;
        }
        self.record_undo();
        let (snapped_start, new_cursor) =
            self.doc
                .replace_range_with_fragment(start, end, &replacement);
        self.kill_ring.update_yank_bounds(snapped_start, new_cursor);
        self.cursor_byte = new_cursor;
        self.after_mutation(false);
        true
    }

    /// Undo the most recent composer mutation (`Ctrl+-`). Returns `true` if a snapshot was restored.
    pub fn undo(&mut self) -> bool {
        let current = self.snapshot();
        let Some(prev) = self.undo_stack.undo(current) else {
            return false;
        };
        self.doc.restore_snapshot(prev.text, prev.atoms);
        self.cursor_byte = self.clamped_grapheme_boundary(prev.cursor_byte);
        self.after_mutation(true);
        true
    }

    /// Execute the `#undo` prompt action: remove the typed `#...` token at `[token_start..token_end]`
    /// without recording it in undo history, discard intermediate snapshots pushed while typing the
    /// `#...` token, and undo the user's edit immediately preceding it.
    pub fn undo_prompt_action(&mut self, token_start: usize, token_end: usize) -> bool {
        let (start, _, _) = self.doc.replace_plain_range(token_start, token_end, "");
        self.cursor_byte = self.clamped_grapheme_boundary(start);
        let stripped = self.snapshot();
        let prefix = stripped.text.get(..start).unwrap_or("");
        let suffix = stripped.text.get(start..).unwrap_or("");

        // Discard intermediate undo snapshots pushed while typing the `#...` token itself.
        self.undo_stack.discard_trailing_while(|snap| {
            snap.text
                .strip_prefix(prefix)
                .and_then(|rest| rest.strip_suffix(suffix))
                .is_some_and(|mid| mid.starts_with('#') && !mid.chars().any(char::is_whitespace))
        });
        // Also drop the pre-`#` snapshot that equals the stripped state so undo steps to the edit before it.
        self.undo_stack
            .pop_back_if(|snap| snap.text == stripped.text && snap.atoms == stripped.atoms);

        let Some(prev) = self.undo_stack.undo(stripped) else {
            self.after_mutation(true);
            return false;
        };
        self.doc.restore_snapshot(prev.text, prev.atoms);
        self.cursor_byte = self.clamped_grapheme_boundary(prev.cursor_byte);
        self.after_mutation(true);
        true
    }

    /// Redo the most recently undone composer mutation (`Ctrl+^`). Returns `true` if restored.
    pub fn redo(&mut self) -> bool {
        let current = self.snapshot();
        let Some(next) = self.undo_stack.redo(current) else {
            return false;
        };
        self.doc.restore_snapshot(next.text, next.atoms);
        self.cursor_byte = self.clamped_grapheme_boundary(next.cursor_byte);
        self.after_mutation(true);
        true
    }

    /// Move the cursor left by one extended grapheme cluster (jumping over atomic chips).
    pub fn move_left(&mut self) {
        let idx = self.cursor_byte();
        if idx == 0 {
            return;
        }
        if let Some((prev_idx, _)) = self
            .doc
            .text()
            .get(..idx)
            .and_then(|before| before.grapheme_indices(true).next_back())
        {
            self.cursor_byte = self.doc.clamp_cursor(prev_idx, idx);
            self.preferred_col = None;
            self.kill_ring.break_chain();
            self.pending_char_jump = None;
        }
    }

    /// Move the cursor right by one extended grapheme cluster (jumping over atomic chips).
    pub fn move_right(&mut self) {
        let idx = self.cursor_byte();
        if let Some((_, grapheme)) = self
            .doc
            .text()
            .get(idx..)
            .and_then(|after| after.grapheme_indices(true).next())
        {
            let candidate = idx.saturating_add(grapheme.len());
            self.cursor_byte = self.doc.clamp_cursor(candidate, idx);
            self.preferred_col = None;
            self.kill_ring.break_chain();
            self.pending_char_jump = None;
        }
    }

    /// Move the cursor backward by one word (`Alt+Left` / `Ctrl+Left` / `Alt+B`).
    pub fn move_word_left(&mut self) {
        let idx = self.cursor_byte();
        let candidate = word_left_byte(self.doc.text(), idx);
        self.cursor_byte = self.doc.clamp_cursor(candidate, idx);
        self.preferred_col = None;
        self.kill_ring.break_chain();
        self.pending_char_jump = None;
    }

    /// Move the cursor forward by one word (`Alt+Right` / `Ctrl+Right` / `Alt+F`).
    pub fn move_word_right(&mut self) {
        let idx = self.cursor_byte();
        let candidate = word_right_byte(self.doc.text(), idx);
        self.cursor_byte = self.doc.clamp_cursor(candidate, idx);
        self.preferred_col = None;
        self.kill_ring.break_chain();
        self.pending_char_jump = None;
    }

    /// Move the cursor vertically upward inside a multi-line draft.
    ///
    /// Returns `true` if the caret moved to a previous line, or `false` if already on line 0
    /// (allowing the caller to step backward into prompt history).
    pub fn move_up(&mut self) -> bool {
        let idx = self.cursor_byte();
        let target_col = self
            .preferred_col
            .unwrap_or_else(|| line_display_col(self.doc.text(), idx));
        if let Some(candidate) = move_up_line(self.doc.text(), idx, target_col) {
            self.cursor_byte = self.doc.clamp_cursor(candidate, idx);
            self.preferred_col = Some(target_col);
            self.kill_ring.break_chain();
            self.pending_char_jump = None;
            true
        } else {
            false
        }
    }

    /// Move the cursor vertically downward inside a multi-line draft.
    ///
    /// Returns `true` if the caret moved to a subsequent line, or `false` if already on the last
    /// line (allowing the caller to step forward in prompt history).
    pub fn move_down(&mut self) -> bool {
        let idx = self.cursor_byte();
        let target_col = self
            .preferred_col
            .unwrap_or_else(|| line_display_col(self.doc.text(), idx));
        if let Some(candidate) = move_down_line(self.doc.text(), idx, target_col) {
            self.cursor_byte = self.doc.clamp_cursor(candidate, idx);
            self.preferred_col = Some(target_col);
            self.kill_ring.break_chain();
            self.pending_char_jump = None;
            true
        } else {
            false
        }
    }

    /// Move the cursor to the start of the current line (`Home` / `Ctrl+A`).
    pub fn move_home(&mut self) {
        let idx = self.cursor_byte();
        let line_start = self
            .doc
            .text()
            .get(..idx)
            .and_then(|before| before.rfind('\n'))
            .map_or(0, |newline| newline + 1);
        self.cursor_byte = self.doc.clamp_cursor(line_start, idx);
        self.preferred_col = None;
        self.kill_ring.break_chain();
        self.pending_char_jump = None;
    }

    /// Move the cursor to the end of the current line (`End` / `Ctrl+E`).
    pub fn move_end(&mut self) {
        let idx = self.cursor_byte();
        let line_end = self
            .doc
            .text()
            .get(idx..)
            .and_then(|after| after.find('\n'))
            .map_or(self.doc.text().len(), |rel| idx.saturating_add(rel));
        self.cursor_byte = self.doc.clamp_cursor(line_end, idx);
        self.preferred_col = None;
        self.kill_ring.break_chain();
        self.pending_char_jump = None;
    }

    /// Move the cursor to byte `0` of the entire draft (`Ctrl+Home`).
    pub fn move_doc_start(&mut self) {
        self.cursor_byte = 0;
        self.preferred_col = None;
        self.kill_ring.break_chain();
        self.pending_char_jump = None;
    }

    /// Move the cursor to the very end of the entire draft (`Ctrl+End`).
    pub fn move_doc_end(&mut self) {
        self.cursor_byte = self.doc.text().len();
        self.preferred_col = None;
        self.kill_ring.break_chain();
        self.pending_char_jump = None;
    }

    /// Navigate backward in submitted prompt history, preserving any unsent draft on first entry.
    pub fn history_prev(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let next_idx = match self.history_index {
            None => {
                self.saved_draft = Some((self.doc.clone(), self.cursor_byte()));
                self.history.len().saturating_sub(1)
            }
            Some(0) => 0,
            Some(idx) => idx - 1,
        };
        let Some(recalled) = self.history.get(next_idx).cloned() else {
            return;
        };
        self.history_index = Some(next_idx);
        self.doc.set_plain_text(recalled);
        self.cursor_byte = self.doc.text().len();
        self.preferred_col = None;
        self.popup_selected = None;
        self.popup_dismissed = false;
        self.kill_ring.break_chain();
        self.pending_char_jump = None;
    }

    /// Navigate forward in submitted prompt history, restoring the saved draft when walking
    /// past the newest history entry.
    pub fn history_next(&mut self) {
        let Some(curr) = self.history_index else {
            return;
        };
        if curr + 1 < self.history.len() {
            let next = curr + 1;
            if let Some(recalled) = self.history.get(next).cloned() {
                self.history_index = Some(next);
                self.doc.set_plain_text(recalled);
                self.cursor_byte = self.doc.text().len();
            }
        } else {
            self.history_index = None;
            if let Some((draft, cursor)) = self.saved_draft.take() {
                self.doc = draft;
                self.cursor_byte = self.clamped_grapheme_boundary(cursor);
            } else {
                self.doc.set_plain_text(String::new());
                self.cursor_byte = 0;
            }
        }
        self.preferred_col = None;
        self.popup_selected = None;
        self.popup_dismissed = false;
        self.kill_ring.break_chain();
        self.pending_char_jump = None;
    }

    /// Consume and clear the current draft, expanding collapsed paste chips and recording
    /// non-empty text in bounded prompt history.
    pub fn take_submission(&mut self) -> String {
        let submitted = self.doc.expand_for_submission();
        if !submitted.trim().is_empty() {
            self.push_history_entry(submitted.clone());
        }
        self.clear();
        self.undo_stack.clear();
        submitted
    }

    /// Dismiss the active completion popup (`Esc`).
    pub fn dismiss_popup(&mut self) {
        self.popup_dismissed = true;
    }

    /// Whether the popup was explicitly dismissed via `Esc`.
    pub const fn is_popup_dismissed(&self) -> bool {
        self.popup_dismissed
    }

    /// Compute all live-filtered `/` popup entries for the current draft.
    pub fn matching_popup_items(&self) -> Vec<PopupEntry> {
        let text = self.doc.text();
        if self.popup_dismissed || !text.starts_with('/') || text.contains('\n') {
            return Vec::new();
        }
        slash_popup_entries(text)
    }

    /// Whether the `/` slash-command completion popup is currently visible.
    pub fn is_slash_popup_open(&self) -> bool {
        !self.matching_popup_items().is_empty()
    }

    /// The entry that the popup highlights. `items` are the entries for the draft.
    ///
    /// The first one is highlighted without a key only if the draft needs it. If the draft is a
    /// complete command, `Enter` runs just that.
    pub(crate) fn highlighted(&self, items: &[PopupEntry]) -> Option<usize> {
        let last = items.len().checked_sub(1)?;
        match self.popup_selected {
            Some(selected) => Some(selected.min(last)),
            None => (!is_complete_without(self.doc.text(), items)).then_some(0),
        }
    }

    /// Move the highlight in the popup (`Up` and `Down`) across `items`.
    pub(crate) fn popup_step_items(
        &mut self,
        items: &[PopupEntry],
        step: SelectionStep,
        current: Option<&str>,
    ) {
        if items.is_empty() {
            return;
        }
        let next = if let Some(selected) = self.highlighted(items) {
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

    /// Move the highlight in the `/` popup (`Up` and `Down`). If there is none yet, a list of
    /// values starts at `current`, the value that is set now.
    pub fn popup_step(&mut self, step: SelectionStep, current: Option<&str>) {
        let items = self.matching_popup_items();
        self.popup_step_items(&items, step, current);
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
        self.popup_enter_accept_items(&items)
    }

    pub(crate) fn popup_enter_accept_items(&mut self, items: &[PopupEntry]) -> Option<String> {
        if items.is_empty() {
            return None;
        }
        let entry = self.highlighted(items).and_then(|index| items.get(index));
        if let Some(entry) = entry.filter(|entry| entry.opens_sub_options) {
            self.complete_draft(entry);
            return None;
        }
        // `Tab` leaves room for an argument that can be left out.
        let cmd = entry
            .map_or(self.doc.text(), |entry| entry.completion.as_str())
            .trim_end()
            .to_owned();
        self.push_history_entry(cmd.clone());
        self.clear();
        self.undo_stack.clear();
        Some(cmd)
    }

    pub(crate) fn complete_draft(&mut self, entry: &PopupEntry) {
        self.record_undo();
        self.doc.set_plain_text(entry.completion.clone());
        self.cursor_byte = self.doc.text().len();
        self.after_mutation(true);
    }

    /// Make the text that was submitted last the draft again, because it was refused.
    pub(crate) fn take_back_submission(&mut self) {
        if let Some(text) = self.history.pop() {
            self.set_text(text);
        }
    }

    /// Directly position the caret at `byte_pos`, snapped to a valid grapheme/atom boundary.
    pub(crate) fn set_cursor_byte(&mut self, byte_pos: usize) {
        let prev = self.cursor_byte();
        let snapped = self.clamped_grapheme_boundary(byte_pos);
        self.cursor_byte = self.doc.clamp_cursor(snapped, prev);
        self.preferred_col = None;
        self.kill_ring.break_chain();
        self.pending_char_jump = None;
    }

    /// Put `text` on lines of its own in front of the draft. What the user types meanwhile, its
    /// chips and the place of the cursor in it stay.
    pub(crate) fn insert_before_draft(&mut self, text: &str) {
        let mut inserted = sanitize_terminal_text(text);
        if !self.is_empty() {
            inserted.push('\n');
        }
        let cursor = self.cursor_byte();
        self.record_undo();
        self.doc.replace_plain_range(0, 0, &inserted);
        self.cursor_byte = cursor.saturating_add(inserted.len());
        self.after_mutation(true);
    }

    /// Insert `fragment` with its chips at the cursor.
    pub(crate) fn insert_fragment(&mut self, fragment: &AtomFragment) {
        self.record_undo();
        let idx = self.cursor_byte();
        let (_, new_cursor) = self.doc.replace_range_with_fragment(idx, idx, fragment);
        self.cursor_byte = new_cursor;
        self.after_mutation(true);
    }

    /// Copy `[start..end]` with its chips.
    pub(crate) fn copy_byte_range(&self, start: usize, end: usize) -> AtomFragment {
        self.doc.fragment(start, end)
    }

    /// Delete `[start..end]` and return what was removed with its chips, recording an undo snapshot.
    pub(crate) fn delete_byte_range(&mut self, start: usize, end: usize) -> AtomFragment {
        let len = self.doc.text().len();
        let clamped_start = self.clamped_grapheme_boundary(start.min(len));
        let clamped_end = self.clamped_grapheme_boundary(end.min(len));
        if clamped_start >= clamped_end {
            return AtomFragment::default();
        }
        self.record_undo();
        let (snapped_start, _, removed) =
            self.doc
                .replace_range_extract_fragment(clamped_start, clamped_end, "");
        self.cursor_byte = self.clamped_grapheme_boundary(snapped_start);
        self.after_mutation(true);
        removed
    }

    fn push_history_entry(&mut self, entry: String) {
        if self.history.len() >= MAX_HISTORY_ENTRIES {
            self.history.remove(0);
        }
        self.history.push(entry);
    }

    fn snapshot(&self) -> UndoSnapshot {
        UndoSnapshot {
            text: self.doc.text().to_owned(),
            cursor_byte: self.cursor_byte(),
            atoms: self.doc.atoms().to_vec(),
        }
    }

    fn record_undo(&mut self) {
        let snap = self.snapshot();
        self.undo_stack.record(snap);
    }

    fn after_mutation(&mut self, break_kill_chain: bool) {
        self.preferred_col = None;
        self.popup_selected = None;
        self.popup_dismissed = false;
        self.pending_char_jump = None;
        if break_kill_chain {
            self.kill_ring.break_chain();
        }
        self.detach_history();
    }

    fn detach_history(&mut self) {
        self.history_index = None;
        self.saved_draft = None;
    }

    /// The last border between two grapheme clusters that is not behind `idx`.
    fn clamped_grapheme_boundary(&self, idx: usize) -> usize {
        let text = self.doc.text();
        let mut clamped = idx.min(text.len());
        while clamped > 0 && !text.is_char_boundary(clamped) {
            clamped -= 1;
        }
        // Looks only at the text around the position, which can be far into a large paste.
        let mut cursor = GraphemeCursor::new(clamped, text.len(), true);
        let grapheme_pos = match cursor.is_boundary(text, 0) {
            Ok(true) => clamped,
            _ => cursor.prev_boundary(text, 0).ok().flatten().unwrap_or(0),
        };
        self.doc.clamp_cursor(grapheme_pos, grapheme_pos)
    }
}

pub(super) fn is_newline_grapheme(grapheme: &str) -> bool {
    grapheme == "\n" || grapheme == "\r\n" || grapheme == "\r"
}

fn is_inline_whitespace(grapheme: &str) -> bool {
    !is_newline_grapheme(grapheme) && grapheme.chars().all(char::is_whitespace)
}
