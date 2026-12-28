//! Vim character-find motions (`f`/`F`/`t`/`T`, `;`/`,`), single-char replace ranges (`r`),
//! and text objects (`iw`/`aw`, `iW`/`aW`, quotes, and paired delimiters).

use unicode_segmentation::UnicodeSegmentation;

use super::vim_motions::{
    GraphemeClass, classify_grapheme, line_info_at, next_grapheme_in_line, prev_grapheme_in_line,
};

/// Direction and inclusiveness of a Vim inline character search (`f`, `F`, `t`, `T`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum CharFindKind {
    Forward,
    Backward,
    TillForward,
    TillBackward,
}

impl CharFindKind {
    pub(super) const fn as_char(self) -> char {
        match self {
            Self::Forward => 'f',
            Self::Backward => 'F',
            Self::TillForward => 't',
            Self::TillBackward => 'T',
        }
    }

    pub(super) const fn reversed(self) -> Self {
        match self {
            Self::Forward => Self::Backward,
            Self::Backward => Self::Forward,
            Self::TillForward => Self::TillBackward,
            Self::TillBackward => Self::TillForward,
        }
    }

    pub(super) const fn is_forward(self) -> bool {
        matches!(self, Self::Forward | Self::TillForward)
    }
}

/// Find the destination byte offset for `f<ch>`, `F<ch>`, `t<ch>`, or `T<ch>` on the current line.
///
/// When `repeat_skip_adjacent` is `true` (used by `;` and `,`), `t`/`T` skip an immediately
/// adjacent target character so repeated `;`/`,` advances across occurrences just like Vim.
pub(super) fn find_char_motion(
    text: &str,
    cursor: usize,
    kind: CharFindKind,
    target: char,
    count: usize,
    repeat_skip_adjacent: bool,
) -> Option<usize> {
    if count == 0 {
        return None;
    }
    let (_, line_start, line_end) = line_info_at(text, cursor.min(text.len()));
    let slice = text.get(line_start..line_end)?;
    let graphemes: Vec<(usize, &str)> = slice
        .grapheme_indices(true)
        .map(|(rel, grapheme)| (line_start.saturating_add(rel), grapheme))
        .collect();
    if graphemes.is_empty() {
        return None;
    }
    let cur_idx = graphemes
        .iter()
        .position(|&(off, _)| off >= cursor)
        .unwrap_or(graphemes.len());

    let mut remaining = count;
    match kind {
        CharFindKind::Forward | CharFindKind::TillForward => {
            let mut idx = cur_idx.saturating_add(1);
            if repeat_skip_adjacent
                && kind == CharFindKind::TillForward
                && graphemes
                    .get(idx)
                    .is_some_and(|&(_, grapheme)| grapheme_matches_char(grapheme, target))
            {
                idx = idx.saturating_add(1);
            }
            while let Some(&(off, grapheme)) = graphemes.get(idx) {
                if grapheme_matches_char(grapheme, target) {
                    remaining -= 1;
                    if remaining == 0 {
                        return Some(if kind == CharFindKind::TillForward {
                            prev_grapheme_in_line(text, off, line_start)
                        } else {
                            off
                        });
                    }
                }
                idx += 1;
            }
            None
        }
        CharFindKind::Backward | CharFindKind::TillBackward => {
            let mut idx = cur_idx;
            if repeat_skip_adjacent
                && kind == CharFindKind::TillBackward
                && idx > 0
                && graphemes
                    .get(idx - 1)
                    .is_some_and(|&(_, grapheme)| grapheme_matches_char(grapheme, target))
            {
                idx -= 1;
            }
            while idx > 0 {
                idx -= 1;
                if let Some(&(off, grapheme)) = graphemes.get(idx) {
                    if grapheme_matches_char(grapheme, target) {
                        remaining -= 1;
                        if remaining == 0 {
                            return Some(if kind == CharFindKind::TillBackward {
                                next_grapheme_in_line(text, off, line_end)
                            } else {
                                off
                            });
                        }
                    }
                }
            }
            None
        }
    }
}

fn grapheme_matches_char(grapheme: &str, target: char) -> bool {
    grapheme.starts_with(target)
}

/// Byte range covering `count` graphemes on the current line starting at `cursor` for `r<ch>`.
/// Returns `None` if fewer than `count` graphemes remain on the line.
pub(super) fn replace_graphemes_range(
    text: &str,
    cursor: usize,
    count: usize,
) -> Option<(usize, usize)> {
    if count == 0 {
        return None;
    }
    let (_, _, line_end) = line_info_at(text, cursor.min(text.len()));
    if cursor >= line_end {
        return None;
    }
    let slice = text.get(cursor..line_end)?;
    let mut end = cursor;
    let mut taken = 0usize;
    for (_, grapheme) in slice.grapheme_indices(true) {
        end = end.saturating_add(grapheme.len());
        taken += 1;
        if taken == count {
            return Some((cursor, end));
        }
    }
    None
}

/// Compute the byte range `[start..end)` for a Vim text object (`i<obj>` or `a<obj>`).
pub(super) fn text_object_range(
    text: &str,
    cursor: usize,
    around: bool,
    obj: char,
) -> Option<(usize, usize)> {
    match obj {
        'w' => word_text_object(text, cursor, around, false),
        'W' => word_text_object(text, cursor, around, true),
        '"' | '\'' | '`' => quote_text_object(text, cursor, around, obj),
        '(' | ')' | 'b' => paired_text_object(text, cursor, around, '(', ')'),
        '[' | ']' => paired_text_object(text, cursor, around, '[', ']'),
        '{' | '}' | 'B' => paired_text_object(text, cursor, around, '{', '}'),
        '<' | '>' => paired_text_object(text, cursor, around, '<', '>'),
        _ => None,
    }
}

fn word_text_object(
    text: &str,
    cursor: usize,
    around: bool,
    big_word: bool,
) -> Option<(usize, usize)> {
    let (_, line_start, line_end) = line_info_at(text, cursor.min(text.len()));
    let slice = text.get(line_start..line_end)?;
    let graphemes: Vec<(usize, usize, &str)> = slice
        .grapheme_indices(true)
        .map(|(rel, grapheme)| {
            let start = line_start.saturating_add(rel);
            (start, start.saturating_add(grapheme.len()), grapheme)
        })
        .collect();
    if graphemes.is_empty() {
        return None;
    }
    let cur_idx = graphemes
        .iter()
        .position(|&(start, end, _)| cursor >= start && cursor < end)
        .unwrap_or(graphemes.len().saturating_sub(1));

    let bucket = |grapheme: &str| -> u8 {
        let class = classify_grapheme(grapheme);
        if big_word {
            u8::from(class != GraphemeClass::Space && class != GraphemeClass::Newline)
        } else {
            match class {
                GraphemeClass::Space | GraphemeClass::Newline => 0,
                GraphemeClass::Word => 1,
                GraphemeClass::Punct => 2,
            }
        }
    };

    let target_bucket = bucket(graphemes.get(cur_idx)?.2);
    let mut left = cur_idx;
    while left > 0
        && graphemes
            .get(left - 1)
            .is_some_and(|(_, _, grapheme)| bucket(grapheme) == target_bucket)
    {
        left -= 1;
    }
    let mut right = cur_idx;
    while right + 1 < graphemes.len()
        && graphemes
            .get(right + 1)
            .is_some_and(|(_, _, grapheme)| bucket(grapheme) == target_bucket)
    {
        right += 1;
    }

    if around {
        if target_bucket == 0 {
            // Cursor is on whitespace: include the following word if present.
            if right + 1 < graphemes.len() {
                let next_bucket = bucket(graphemes.get(right + 1)?.2);
                while right + 1 < graphemes.len()
                    && graphemes
                        .get(right + 1)
                        .is_some_and(|(_, _, grapheme)| bucket(grapheme) == next_bucket)
                {
                    right += 1;
                }
            }
        } else {
            // Cursor is on a word/punct: include trailing spaces, else leading spaces.
            let mut trailing = right;
            while trailing + 1 < graphemes.len()
                && graphemes
                    .get(trailing + 1)
                    .is_some_and(|(_, _, grapheme)| bucket(grapheme) == 0)
            {
                trailing += 1;
            }
            if trailing > right {
                right = trailing;
            } else {
                while left > 0
                    && graphemes
                        .get(left - 1)
                        .is_some_and(|(_, _, grapheme)| bucket(grapheme) == 0)
                {
                    left -= 1;
                }
            }
        }
    }

    let start = graphemes.get(left)?.0;
    let end = graphemes.get(right)?.1;
    Some((start, end))
}

fn quote_text_object(
    text: &str,
    cursor: usize,
    around: bool,
    quote: char,
) -> Option<(usize, usize)> {
    let (_, line_start, line_end) = line_info_at(text, cursor.min(text.len()));
    let slice = text.get(line_start..line_end)?;
    let positions: Vec<usize> = slice
        .char_indices()
        .filter(|&(_, ch)| ch == quote)
        .map(|(rel, _)| line_start.saturating_add(rel))
        .collect();
    let pairs: Vec<(usize, usize)> = positions
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&[open, close]| (open, close))
        .collect();
    if pairs.is_empty() {
        return None;
    }
    let chosen = pairs
        .iter()
        .copied()
        .find(|&(open, close)| cursor >= open && cursor <= close)
        .or_else(|| pairs.iter().copied().find(|&(open, _)| open > cursor))?;
    let q_len = quote.len_utf8();
    if around {
        Some((chosen.0, chosen.1.saturating_add(q_len)))
    } else {
        Some((chosen.0.saturating_add(q_len), chosen.1))
    }
}

fn paired_text_object(
    text: &str,
    cursor: usize,
    around: bool,
    open_ch: char,
    close_ch: char,
) -> Option<(usize, usize)> {
    let mut stack: Vec<usize> = Vec::new();
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    for (idx, ch) in text.char_indices() {
        if ch == open_ch {
            stack.push(idx);
        } else if ch == close_ch {
            if let Some(open_idx) = stack.pop() {
                pairs.push((open_idx, idx));
            }
        }
    }
    let cur = cursor.min(text.len());
    // Innermost pair enclosing `cur` (smallest span).
    let enclosing = pairs
        .iter()
        .copied()
        .filter(|&(open, close)| cur >= open && cur <= close)
        .min_by_key(|&(open, close)| close.saturating_sub(open));
    let chosen = enclosing.or_else(|| {
        let (_, _, line_end) = line_info_at(text, cur);
        pairs
            .iter()
            .copied()
            .filter(|&(open, _)| open > cur && open < line_end)
            .min_by_key(|&(open, _)| open)
    })?;
    if around {
        Some((chosen.0, chosen.1.saturating_add(close_ch.len_utf8())))
    } else {
        Some((chosen.0.saturating_add(open_ch.len_utf8()), chosen.1))
    }
}
