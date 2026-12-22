//! Measuring, wrapping and clipping of text by display width.

use std::borrow::Cow;

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// The columns that `text` takes on the screen, where every grapheme cluster has its own cells.
///
/// The width of a whole string can be smaller. Two Arabic letters that join into one are an example.
pub(crate) fn display_width(text: &str) -> usize {
    text.graphemes(true).map(UnicodeWidthStr::width).sum()
}

/// Replace tabs by spaces. The screen buffer leaves tabs out, which would join the text around them.
pub(crate) fn expand_tabs(text: &str) -> Cow<'_, str> {
    if text.contains('\t') {
        Cow::Owned(text.replace('\t', "    "))
    } else {
        Cow::Borrowed(text)
    }
}

/// Soft-wrap text on whitespace boundaries, falling back to grapheme-cluster breaks for tokens
/// wider than the line budget so text never clips at the right viewport edge.
pub(crate) fn wrap_soft_words(text: &str, first_max: usize, cont_max: usize) -> Vec<String> {
    let first_limit = first_max.max(1);
    let cont_limit = cont_max.max(1);
    if text.is_empty() {
        return vec![String::new()];
    }

    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut cur_w = 0usize;
    let mut limit = first_limit;

    for word in text.split(' ') {
        let word_w = display_width(word);
        if cur.is_empty() {
            if word_w <= limit {
                cur.push_str(word);
                cur_w = word_w;
            } else {
                for grapheme in word.graphemes(true) {
                    let gw = UnicodeWidthStr::width(grapheme);
                    if cur_w + gw > limit && !cur.is_empty() {
                        lines.push(std::mem::take(&mut cur));
                        cur_w = 0;
                        limit = cont_limit;
                    }
                    cur.push_str(grapheme);
                    cur_w += gw;
                }
            }
        } else if cur_w + 1 + word_w <= limit {
            cur.push(' ');
            cur.push_str(word);
            cur_w += 1 + word_w;
        } else {
            lines.push(std::mem::take(&mut cur));
            cur_w = 0;
            limit = cont_limit;
            if word_w <= limit {
                cur.push_str(word);
                cur_w = word_w;
            } else {
                for grapheme in word.graphemes(true) {
                    let gw = UnicodeWidthStr::width(grapheme);
                    if cur_w + gw > limit && !cur.is_empty() {
                        lines.push(std::mem::take(&mut cur));
                        cur_w = 0;
                    }
                    cur.push_str(grapheme);
                    cur_w += gw;
                }
            }
        }
    }

    lines.push(cur);
    lines
}

pub(crate) fn wrap_plain_text(line: &str, max_cols: usize) -> Vec<String> {
    let limit = max_cols.max(1);
    if line.is_empty() {
        return vec![String::new()];
    }
    let mut rows = Vec::new();
    let mut cur = String::new();
    let mut cur_w = 0usize;

    for grapheme in line.graphemes(true) {
        let w = UnicodeWidthStr::width(grapheme);
        if cur_w + w > limit && !cur.is_empty() {
            rows.push(std::mem::take(&mut cur));
            cur_w = 0;
        }
        cur.push_str(grapheme);
        cur_w += w;
    }
    rows.push(cur);
    rows
}

pub(crate) fn clip_to_cols(text: &str, max_cols: usize) -> String {
    let mut out = String::new();
    let mut used = 0usize;
    for grapheme in text.graphemes(true) {
        let w = UnicodeWidthStr::width(grapheme);
        if used + w > max_cols {
            break;
        }
        out.push_str(grapheme);
        used += w;
    }
    out
}
