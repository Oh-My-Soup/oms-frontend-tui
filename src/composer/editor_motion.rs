//! Grapheme-aware vertical caret motion, word motion/deletion, and char jump helpers.

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// Direction of a `Ctrl+]` character jump.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CharJumpDirection {
    Forward,
    Backward,
}

/// Display column (in terminal cells) of `cursor_byte` on its logical line.
pub(super) fn line_display_col(text: &str, cursor_byte: usize) -> usize {
    let clamped = cursor_byte.min(text.len());
    let before = text.get(..clamped).unwrap_or("");
    let line_start = before.rfind('\n').map_or(0, |newline| newline + 1);
    let prefix = before.get(line_start..).unwrap_or("");
    UnicodeWidthStr::width(prefix)
}

/// Move one logical line upward inside `text` targeting `target_col` display cells.
/// Returns `None` when the cursor is already on the first line.
pub(super) fn move_up_line(text: &str, cursor_byte: usize, target_col: usize) -> Option<usize> {
    let clamped = cursor_byte.min(text.len());
    let before = text.get(..clamped)?;
    let curr_line_start = before.rfind('\n')?;
    let prev_prefix = before.get(..curr_line_start)?;
    let prev_line_start = prev_prefix.rfind('\n').map_or(0, |newline| newline + 1);
    let prev_line = text.get(prev_line_start..curr_line_start)?;
    Some(prev_line_start.saturating_add(byte_offset_at_col(prev_line, target_col)))
}

/// Move one logical line downward inside `text` targeting `target_col` display cells.
/// Returns `None` when the cursor is already on the last line.
pub(super) fn move_down_line(text: &str, cursor_byte: usize, target_col: usize) -> Option<usize> {
    let clamped = cursor_byte.min(text.len());
    let after = text.get(clamped..)?;
    let rel_newline = after.find('\n')?;
    let next_line_start = clamped.saturating_add(rel_newline).saturating_add(1);
    let rest = text.get(next_line_start..)?;
    let next_line_end = rest
        .find('\n')
        .map_or(text.len(), |rel| next_line_start.saturating_add(rel));
    let next_line = text.get(next_line_start..next_line_end)?;
    Some(next_line_start.saturating_add(byte_offset_at_col(next_line, target_col)))
}

/// Byte offset within a single line closest to `target_col` display cells without overshooting.
fn byte_offset_at_col(line: &str, target_col: usize) -> usize {
    let mut col = 0usize;
    for (byte_idx, grapheme) in line.grapheme_indices(true) {
        let width = UnicodeWidthStr::width(grapheme);
        if col.saturating_add(width) > target_col {
            return byte_idx;
        }
        col = col.saturating_add(width);
        if col == target_col {
            return byte_idx.saturating_add(grapheme.len());
        }
    }
    line.len()
}

/// Start byte of the previous word before `cursor_byte` (`Alt+B` / `Ctrl+Left`).
pub(super) fn word_left_byte(text: &str, cursor_byte: usize) -> usize {
    let clamped = cursor_byte.min(text.len());
    let Some(before) = text.get(..clamped) else {
        return 0;
    };
    let graphemes: Vec<(usize, &str)> = before.grapheme_indices(true).collect();
    let mut pos = graphemes.len();
    while let Some((_, grapheme)) = pos.checked_sub(1).and_then(|idx| graphemes.get(idx)) {
        if is_word_grapheme(grapheme) {
            break;
        }
        pos -= 1;
    }
    while let Some((_, grapheme)) = pos.checked_sub(1).and_then(|idx| graphemes.get(idx)) {
        if !is_word_grapheme(grapheme) {
            break;
        }
        pos -= 1;
    }
    graphemes.get(pos).map_or(0, |(byte_off, _)| *byte_off)
}

/// End byte of the next word after `cursor_byte` (`Alt+F` / `Ctrl+Right` / `Alt+D`).
pub(super) fn word_right_byte(text: &str, cursor_byte: usize) -> usize {
    let clamped = cursor_byte.min(text.len());
    let Some(after) = text.get(clamped..) else {
        return text.len();
    };
    let graphemes: Vec<(usize, &str)> = after.grapheme_indices(true).collect();
    let mut pos = 0usize;
    while let Some((_, grapheme)) = graphemes.get(pos) {
        if is_word_grapheme(grapheme) {
            break;
        }
        pos += 1;
    }
    while let Some((_, grapheme)) = graphemes.get(pos) {
        if !is_word_grapheme(grapheme) {
            break;
        }
        pos += 1;
    }
    graphemes
        .get(pos)
        .map_or(text.len(), |(rel_off, _)| clamped.saturating_add(*rel_off))
}

/// Find the next occurrence of `target` strictly after `cursor_byte` (`Ctrl+]`).
pub(super) fn find_char_forward(text: &str, cursor_byte: usize, target: char) -> Option<usize> {
    let clamped = cursor_byte.min(text.len());
    let after = text.get(clamped..)?;
    let mut chars = after.char_indices();
    // Skip character currently under the cursor so repeated jumps advance cleanly.
    let _ = chars.next();
    for (rel_off, ch) in chars {
        if ch == target {
            return Some(clamped.saturating_add(rel_off));
        }
    }
    None
}

/// Find the previous occurrence of `target` strictly before `cursor_byte` (`Alt+Ctrl+]`).
pub(super) fn find_char_backward(text: &str, cursor_byte: usize, target: char) -> Option<usize> {
    let clamped = cursor_byte.min(text.len());
    let before = text.get(..clamped)?;
    before
        .char_indices()
        .rev()
        .find(|(_, ch)| *ch == target)
        .map(|(byte_off, _)| byte_off)
}

pub(super) fn is_word_grapheme(grapheme: &str) -> bool {
    grapheme.chars().any(|ch| ch.is_alphanumeric() || ch == '_')
}
