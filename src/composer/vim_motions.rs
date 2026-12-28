//! Pure UTF-8 / grapheme-safe Vim motion calculations over a composer text buffer.

use unicode_segmentation::UnicodeSegmentation;

use super::editor_motion::is_word_grapheme;

/// Line bounds `(start_byte, end_byte)` for every line in `text` (excluding trailing `\n`).
pub(super) fn line_spans(text: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut start = 0usize;
    for (byte_idx, ch) in text.char_indices() {
        if ch == '\n' {
            spans.push((start, byte_idx));
            start = byte_idx.saturating_add(1);
        }
    }
    spans.push((start, text.len()));
    spans
}

/// Find `(line_index, line_start, line_end)` containing `cursor`.
pub(super) fn line_info_at(text: &str, cursor: usize) -> (usize, usize, usize) {
    let spans = line_spans(text);
    for (idx, &(start, end)) in spans.iter().enumerate() {
        if cursor >= start && cursor <= end {
            return (idx, start, end);
        }
    }
    let last_idx = spans.len().saturating_sub(1);
    let (start, end) = spans.last().copied().unwrap_or((0, 0));
    (last_idx, start, end)
}

/// Start byte of the last grapheme on `[line_start..line_end]` (Normal-mode `$` position).
pub(super) fn last_grapheme_start_in(text: &str, line_start: usize, line_end: usize) -> usize {
    if line_start >= line_end {
        return line_start;
    }
    let slice = text.get(line_start..line_end).unwrap_or("");
    slice
        .grapheme_indices(true)
        .next_back()
        .map_or(line_start, |(rel, _)| line_start.saturating_add(rel))
}

/// Clamp a Normal-mode cursor so it rests on the last grapheme of a non-empty line rather than on `\n`.
pub(super) fn clamp_normal_cursor(text: &str, cursor: usize) -> usize {
    let (_, start, end) = line_info_at(text, cursor.min(text.len()));
    if start == end {
        return start;
    }
    let last_g = last_grapheme_start_in(text, start, end);
    cursor.min(last_g).max(start)
}

/// Byte offset after the grapheme starting at `pos` within `[line_start..line_end]`.
pub(super) fn next_grapheme_in_line(text: &str, pos: usize, line_end: usize) -> usize {
    if pos >= line_end {
        return line_end;
    }
    let slice = text.get(pos..line_end).unwrap_or("");
    slice
        .grapheme_indices(true)
        .next()
        .map_or(line_end, |(_, grapheme)| pos.saturating_add(grapheme.len()))
}

/// Byte offset of the grapheme preceding `pos` within `[line_start..line_end]`.
pub(super) fn prev_grapheme_in_line(text: &str, pos: usize, line_start: usize) -> usize {
    if pos <= line_start {
        return line_start;
    }
    let slice = text.get(line_start..pos).unwrap_or("");
    slice
        .grapheme_indices(true)
        .next_back()
        .map_or(line_start, |(rel, _)| line_start.saturating_add(rel))
}

/// Move `count` graphemes left on the current line (`h`).
pub(super) fn motion_h(text: &str, cursor: usize, count: usize) -> usize {
    let (_, start, _) = line_info_at(text, cursor);
    let mut pos = cursor;
    for _ in 0..count {
        let prev = prev_grapheme_in_line(text, pos, start);
        if prev == pos {
            break;
        }
        pos = prev;
    }
    pos
}

/// Move `count` graphemes right on the current line (`l`).
pub(super) fn motion_l(text: &str, cursor: usize, count: usize, inclusive_end: bool) -> usize {
    let (_, start, end) = line_info_at(text, cursor);
    let limit = if inclusive_end {
        end
    } else {
        last_grapheme_start_in(text, start, end)
    };
    let mut pos = cursor;
    for _ in 0..count {
        if pos >= limit {
            break;
        }
        let next = next_grapheme_in_line(text, pos, end);
        pos = next.min(limit);
    }
    pos
}

/// Move `count` lines down (`j`) or up (`k`), preserving grapheme column.
pub(super) fn motion_vertical(text: &str, cursor: usize, delta_lines: isize) -> usize {
    let spans = line_spans(text);
    let (cur_line, cur_start, _) = line_info_at(text, cursor);
    let col_graphemes = text
        .get(cur_start..cursor)
        .map_or(0, |prefix| prefix.graphemes(true).count());

    let target_line = if delta_lines < 0 {
        cur_line.saturating_sub(delta_lines.unsigned_abs())
    } else {
        cur_line
            .saturating_add(delta_lines.unsigned_abs())
            .min(spans.len().saturating_sub(1))
    };
    let (line_start, line_end) = spans.get(target_line).copied().unwrap_or((0, 0));
    grapheme_col_to_byte(text, line_start, line_end, col_graphemes)
}

/// Jump to 0-indexed line `target_line` at its first non-blank character (`gg`, `<N>G`, `G`).
pub(super) fn motion_goto_line(text: &str, target_line: usize) -> usize {
    let spans = line_spans(text);
    let idx = target_line.min(spans.len().saturating_sub(1));
    let (start, end) = spans.get(idx).copied().unwrap_or((0, 0));
    first_non_blank_in(text, start, end)
}

/// First non-whitespace byte in `[line_start..line_end]` (`^`).
pub(super) fn first_non_blank_in(text: &str, line_start: usize, line_end: usize) -> usize {
    let slice = text.get(line_start..line_end).unwrap_or("");
    for (rel, ch) in slice.char_indices() {
        if !ch.is_whitespace() {
            return line_start.saturating_add(rel);
        }
    }
    line_start
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GraphemeClass {
    Newline,
    Space,
    Word,
    Punct,
}

pub(super) fn classify_grapheme(grapheme: &str) -> GraphemeClass {
    if grapheme == "\n" || grapheme == "\r\n" || grapheme == "\r" {
        GraphemeClass::Newline
    } else if grapheme.chars().all(char::is_whitespace) {
        GraphemeClass::Space
    } else if is_word_grapheme(grapheme) {
        GraphemeClass::Word
    } else {
        GraphemeClass::Punct
    }
}

const fn is_any_whitespace(class: GraphemeClass) -> bool {
    matches!(class, GraphemeClass::Newline | GraphemeClass::Space)
}

/// Vim forward word start motion (`w`), repeated `count` times, using grapheme clusters so
/// combining marks remain part of their word (`CS-85`).
pub(super) fn motion_w(text: &str, cursor: usize, count: usize) -> usize {
    let graphemes: Vec<(usize, &str)> = text.grapheme_indices(true).collect();
    if graphemes.is_empty() {
        return 0;
    }
    let mut idx = graphemes
        .iter()
        .position(|&(off, _)| off >= cursor)
        .unwrap_or(graphemes.len());
    for _ in 0..count {
        if idx >= graphemes.len() {
            return text.len();
        }
        let start_class = graphemes
            .get(idx)
            .map_or(GraphemeClass::Space, |&(_, grapheme)| {
                classify_grapheme(grapheme)
            });
        if !is_any_whitespace(start_class) {
            while let Some(&(_, grapheme)) = graphemes.get(idx) {
                if classify_grapheme(grapheme) != start_class {
                    break;
                }
                idx += 1;
            }
        }
        while let Some(&(_, grapheme)) = graphemes.get(idx) {
            if !is_any_whitespace(classify_grapheme(grapheme)) {
                break;
            }
            idx += 1;
        }
    }
    graphemes.get(idx).map_or(text.len(), |&(off, _)| off)
}

/// Vim forward word motion for non-change operators (`dw`, `yw`): stops before `\n` on the
/// final word of a line so deleting/yanking the last word never joins lines.
pub(super) fn motion_w_for_operator(text: &str, cursor: usize, count: usize) -> usize {
    let graphemes: Vec<(usize, &str)> = text.grapheme_indices(true).collect();
    if graphemes.is_empty() || count == 0 {
        return cursor.min(text.len());
    }
    let mut idx = graphemes
        .iter()
        .position(|&(off, _)| off >= cursor)
        .unwrap_or(graphemes.len());
    for step in 0..count {
        if idx >= graphemes.len() {
            return text.len();
        }
        let is_last = step + 1 == count;
        let start_class = graphemes
            .get(idx)
            .map_or(GraphemeClass::Space, |&(_, grapheme)| {
                classify_grapheme(grapheme)
            });
        if start_class == GraphemeClass::Newline {
            if is_last {
                break;
            }
            idx += 1;
            continue;
        }
        if !is_any_whitespace(start_class) {
            while let Some(&(_, grapheme)) = graphemes.get(idx) {
                if classify_grapheme(grapheme) != start_class {
                    break;
                }
                idx += 1;
            }
        }
        while let Some(&(_, grapheme)) = graphemes.get(idx) {
            let class = classify_grapheme(grapheme);
            if is_last {
                // On the final word step, consume only horizontal trailing spaces; stop before `\n`.
                if class != GraphemeClass::Space {
                    break;
                }
            } else if !is_any_whitespace(class) {
                break;
            }
            idx += 1;
        }
    }
    graphemes.get(idx).map_or(text.len(), |&(off, _)| off)
}

/// Vim `cw` exclusive end offset: behaves like `ce` (stopping at the end of the word without
/// deleting trailing whitespace or newlines, and handling single-grapheme words like `"a b"`
/// without jumping to `"b"`).
pub(super) fn motion_cw_end(text: &str, cursor: usize, count: usize) -> usize {
    let graphemes: Vec<(usize, &str)> = text.grapheme_indices(true).collect();
    if graphemes.is_empty() || count == 0 {
        return cursor.min(text.len());
    }
    let Some(mut idx) = graphemes.iter().position(|&(off, _)| off >= cursor) else {
        return text.len();
    };
    let start_class = graphemes
        .get(idx)
        .map_or(GraphemeClass::Space, |&(_, grapheme)| {
            classify_grapheme(grapheme)
        });
    if start_class == GraphemeClass::Newline {
        return graphemes.get(idx).map_or(text.len(), |&(off, _)| off);
    }
    if start_class == GraphemeClass::Space {
        // On spaces, `cw` deletes the horizontal spaces on the current line up to the next word.
        while let Some(&(_, grapheme)) = graphemes.get(idx) {
            if classify_grapheme(grapheme) != GraphemeClass::Space {
                break;
            }
            idx += 1;
        }
        if count == 1 {
            return graphemes.get(idx).map_or(text.len(), |&(off, _)| off);
        }
    }

    let remaining = if start_class == GraphemeClass::Space {
        count.saturating_sub(1)
    } else {
        // Advance through the rest of the current word on step 0 without skipping past a 1-char word.
        let word_class = graphemes
            .get(idx)
            .map_or(GraphemeClass::Space, |&(_, grapheme)| {
                classify_grapheme(grapheme)
            });
        while let Some(&(_, grapheme)) = graphemes.get(idx) {
            if classify_grapheme(grapheme) != word_class {
                break;
            }
            idx += 1;
        }
        count.saturating_sub(1)
    };

    for _ in 0..remaining {
        while let Some(&(_, grapheme)) = graphemes.get(idx) {
            if !is_any_whitespace(classify_grapheme(grapheme)) {
                break;
            }
            idx += 1;
        }
        let Some(&(_, first_grapheme)) = graphemes.get(idx) else {
            return text.len();
        };
        let word_class = classify_grapheme(first_grapheme);
        while let Some(&(_, grapheme)) = graphemes.get(idx) {
            if classify_grapheme(grapheme) != word_class {
                break;
            }
            idx += 1;
        }
    }
    graphemes.get(idx).map_or(text.len(), |&(off, _)| off)
}

/// Vim backward word start motion (`b`), repeated `count` times (grapheme-aware).
pub(super) fn motion_b(text: &str, cursor: usize, count: usize) -> usize {
    let graphemes: Vec<(usize, &str)> = text.grapheme_indices(true).collect();
    if graphemes.is_empty() || cursor == 0 {
        return 0;
    }
    let mut idx = graphemes
        .iter()
        .position(|&(off, _)| off >= cursor)
        .unwrap_or(graphemes.len());
    for _ in 0..count {
        if idx == 0 {
            return 0;
        }
        idx -= 1;
        while idx > 0 {
            if graphemes
                .get(idx)
                .is_some_and(|&(_, grapheme)| !is_any_whitespace(classify_grapheme(grapheme)))
            {
                break;
            }
            idx -= 1;
        }
        let word_class = graphemes
            .get(idx)
            .map_or(GraphemeClass::Space, |&(_, grapheme)| {
                classify_grapheme(grapheme)
            });
        while idx > 0 {
            let prev_class = graphemes
                .get(idx - 1)
                .map_or(GraphemeClass::Space, |&(_, grapheme)| {
                    classify_grapheme(grapheme)
                });
            if prev_class != word_class {
                break;
            }
            idx -= 1;
        }
    }
    graphemes.get(idx).map_or(0, |&(off, _)| off)
}

/// Vim forward word end motion (`e`), repeated `count` times (grapheme-aware).
/// Returns the byte offset of the last grapheme of the destination word.
pub(super) fn motion_e(text: &str, cursor: usize, count: usize) -> usize {
    let graphemes: Vec<(usize, &str)> = text.grapheme_indices(true).collect();
    if graphemes.is_empty() {
        return 0;
    }
    let last_idx = graphemes.len().saturating_sub(1);
    let mut idx = graphemes
        .iter()
        .position(|&(off, _)| off >= cursor)
        .unwrap_or(last_idx);
    for _ in 0..count {
        if idx >= last_idx {
            break;
        }
        idx += 1;
        while idx < last_idx {
            if graphemes
                .get(idx)
                .is_some_and(|&(_, grapheme)| !is_any_whitespace(classify_grapheme(grapheme)))
            {
                break;
            }
            idx += 1;
        }
        let word_class = graphemes
            .get(idx)
            .map_or(GraphemeClass::Space, |&(_, grapheme)| {
                classify_grapheme(grapheme)
            });
        while idx < last_idx {
            let next_class = graphemes
                .get(idx + 1)
                .map_or(GraphemeClass::Space, |&(_, grapheme)| {
                    classify_grapheme(grapheme)
                });
            if next_class != word_class {
                break;
            }
            idx += 1;
        }
    }
    graphemes.get(idx).map_or(text.len(), |&(off, _)| off)
}

/// Linewise byte range covering lines `first_line..=last_line` (inclusive of trailing `\n` when present,
/// or leading `\n` when deleting the final line of a multi-line buffer).
pub(super) fn linewise_range(
    text: &str,
    first_line: usize,
    last_line: usize,
    for_delete: bool,
) -> (usize, usize) {
    let spans = line_spans(text);
    let max_idx = spans.len().saturating_sub(1);
    let start_idx = first_line.min(max_idx);
    let end_idx = last_line.min(max_idx).max(start_idx);
    let (start_byte, _) = spans.get(start_idx).copied().unwrap_or((0, 0));
    let (_, end_byte) = spans.get(end_idx).copied().unwrap_or((0, text.len()));

    if end_byte < text.len() {
        // Include trailing newline.
        (start_byte, end_byte.saturating_add(1))
    } else if for_delete && start_byte > 0 {
        // Deleting final line: consume preceding newline so no dangling empty line remains.
        (start_byte.saturating_sub(1), end_byte)
    } else {
        (start_byte, end_byte)
    }
}

fn grapheme_col_to_byte(
    text: &str,
    line_start: usize,
    line_end: usize,
    target_col: usize,
) -> usize {
    if line_start >= line_end {
        return line_start;
    }
    let slice = text.get(line_start..line_end).unwrap_or("");
    let mut last_start = line_start;
    for (col_idx, (rel, _)) in slice.grapheme_indices(true).enumerate() {
        let abs = line_start.saturating_add(rel);
        last_start = abs;
        if col_idx == target_col {
            return abs;
        }
    }
    last_start
}
