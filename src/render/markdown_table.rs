//! Fitted GFM pipe-table parser & box-drawn renderer with streaming open-row hold.

use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

use crate::{
    text_layout::{clip_to_cols, display_width, wrap_plain_text},
    theme::{OmsTheme, SymbolPreset},
};

struct TableBox {
    top_left: &'static str,
    top_right: &'static str,
    bottom_left: &'static str,
    bottom_right: &'static str,
    horizontal: &'static str,
    vertical: &'static str,
    tee_down: &'static str,
    tee_up: &'static str,
    tee_left: &'static str,
    tee_right: &'static str,
    cross: &'static str,
}

const UNICODE_TABLE_BOX: TableBox = TableBox {
    top_left: "┌",
    top_right: "┐",
    bottom_left: "└",
    bottom_right: "┘",
    horizontal: "─",
    vertical: "│",
    tee_down: "┬",
    tee_up: "┴",
    tee_left: "┤",
    tee_right: "├",
    cross: "┼",
};

const ASCII_TABLE_BOX: TableBox = TableBox {
    top_left: "+",
    top_right: "+",
    bottom_left: "+",
    bottom_right: "+",
    horizontal: "-",
    vertical: "|",
    tee_down: "+",
    tee_up: "+",
    tee_left: "+",
    tee_right: "+",
    cross: "+",
};

/// Longest unbroken word a column insists on fitting (matches upstream `table.ts`).
const MAX_WORD_COLS: usize = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ColumnAlign {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ParsedTable {
    pub(super) headers: Vec<String>,
    pub(super) aligns: Vec<ColumnAlign>,
    pub(super) rows: Vec<Vec<String>>,
    /// Raw source lines used for narrow-viewport fallback.
    pub(super) raw_lines: Vec<String>,
    /// When streaming (`!completed`), whether the final body row is still open/partial.
    pub(super) has_streaming_open_row: bool,
}

/// Check whether `header_line` and `separator_line` start a valid GFM pipe table.
pub(super) fn starts_markdown_table(header_line: &str, separator_line: &str) -> bool {
    if !header_line.contains('|') || !separator_line.contains('|') {
        return false;
    }
    let header_cells = split_table_row(header_line);
    let Some(aligns) = parse_alignment_row(separator_line) else {
        return false;
    };
    !header_cells.is_empty() && header_cells.len() == aligns.len()
}

/// Consume a contiguous GFM pipe table starting at `lines[start_idx]`.
///
/// Returns `(parsed_table, next_line_index)`.
pub(super) fn parse_markdown_table(
    lines: &[&str],
    start_idx: usize,
    completed: bool,
) -> Option<(ParsedTable, usize)> {
    let header_line = *lines.get(start_idx)?;
    let sep_line = *lines.get(start_idx + 1)?;
    if !starts_markdown_table(header_line, sep_line) {
        return None;
    }
    let headers = split_table_row(header_line);
    let aligns = parse_alignment_row(sep_line)?;
    let col_count = headers.len();

    let mut raw_lines = vec![header_line.to_owned(), sep_line.to_owned()];
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut idx = start_idx + 2;

    while let Some(&raw) = lines.get(idx) {
        let trimmed = raw.trim();
        if trimmed.is_empty() || !trimmed.contains('|') {
            break;
        }
        raw_lines.push(raw.to_owned());
        let mut cells = split_table_row(raw);
        // Missing cells are drawn as empty ones. Storing them would let a small text with many
        // columns and rows take up a lot of memory.
        cells.truncate(col_count);
        rows.push(cells);
        idx += 1;
    }

    let at_stream_end = !completed && idx == lines.len();
    let last_row_incomplete = raw_lines
        .last()
        .is_some_and(|last| !last.trim_end().ends_with('|'));
    let has_streaming_open_row = at_stream_end && !rows.is_empty() && last_row_incomplete;

    Some((
        ParsedTable {
            headers,
            aligns,
            rows,
            raw_lines,
            has_streaming_open_row,
        },
        idx,
    ))
}

/// Render `table` fitted to `width` with box-drawn borders and optional streaming open-row hold.
pub(super) fn render_markdown_table(
    theme: &OmsTheme,
    table: &ParsedTable,
    inset: &str,
    width: usize,
) -> Vec<Line<'static>> {
    let col_count = table.headers.len();
    if col_count == 0 {
        return Vec::new();
    }
    let box_g = if theme.symbol_preset == SymbolPreset::Ascii {
        &ASCII_TABLE_BOX
    } else {
        &UNICODE_TABLE_BOX
    };
    let term_bg = theme.terminal_bg.to_ratatui();
    let border_style = Style::default()
        .fg(theme.md_code_block_border.to_ratatui())
        .bg(term_bg);
    let header_style = Style::default()
        .fg(theme.md_heading.to_ratatui())
        .bg(term_bg)
        .add_modifier(Modifier::BOLD);
    let cell_style = Style::default().fg(theme.text.to_ratatui()).bg(term_bg);
    let hold_style = Style::default().fg(theme.muted.to_ratatui()).bg(term_bg);

    let budget = width.saturating_sub(inset.len());
    let overhead = col_count.saturating_mul(3).saturating_add(1);
    if budget < overhead.saturating_add(col_count) {
        // Below 1 cell per column: wrap raw source lines cleanly.
        let mut fallback = Vec::new();
        for raw in &table.raw_lines {
            for part in wrap_plain_text(raw, budget.max(1)) {
                fallback.push(Line::from(Span::styled(
                    format!("{inset}{part}"),
                    cell_style,
                )));
            }
        }
        return fallback;
    }
    let available = budget - overhead;

    // Exclude an open streaming last row from sizing columns so rows above stay rock-steady!
    let sizing_rows_len = if table.has_streaming_open_row {
        table.rows.len().saturating_sub(1)
    } else {
        table.rows.len()
    };

    // An empty column still takes one cell.
    let mut natural: Vec<usize> = table
        .headers
        .iter()
        .map(|hdr| display_width(hdr).max(1))
        .collect();
    let mut words: Vec<usize> = table
        .headers
        .iter()
        .map(|hdr| longest_word(hdr).max(1))
        .collect();
    for row in table.rows.iter().take(sizing_rows_len) {
        for (col_idx, cell) in row.iter().enumerate() {
            if let Some(slot) = natural.get_mut(col_idx) {
                *slot = (*slot).max(display_width(cell));
            }
            if let Some(slot) = words.get_mut(col_idx) {
                *slot = (*slot).max(longest_word(cell));
            }
        }
    }

    let natural_total: usize = natural.iter().sum::<usize>().saturating_add(overhead);
    let col_widths = if natural_total <= budget {
        natural
            .iter()
            .zip(&words)
            .map(|(&nat, &word)| nat.max(word))
            .collect()
    } else {
        fit_columns(&natural, &words, available)
    };

    let horiz = box_g.horizontal;
    let make_rule = |left: &str, join: &str, right: &str| -> Line<'static> {
        let mid = col_widths
            .iter()
            .map(|&col_w| horiz.repeat(col_w))
            .collect::<Vec<_>>()
            .join(&format!("{horiz}{join}{horiz}"));
        Line::from(Span::styled(
            format!("{inset}{left}{horiz}{mid}{horiz}{right}"),
            border_style,
        ))
    };

    let mut out = Vec::new();
    out.push(make_rule(box_g.top_left, box_g.tee_down, box_g.top_right));

    push_table_row(
        &mut out,
        &table.headers,
        &table.aligns,
        &col_widths,
        inset,
        box_g.vertical,
        border_style,
        header_style,
        false,
    );

    let sep_rule = make_rule(box_g.tee_right, box_g.cross, box_g.tee_left);
    out.push(sep_rule.clone());

    for (row_idx, row) in table.rows.iter().enumerate() {
        let is_open_streaming = table.has_streaming_open_row && row_idx + 1 == table.rows.len();
        push_table_row(
            &mut out,
            row,
            &table.aligns,
            &col_widths,
            inset,
            box_g.vertical,
            border_style,
            if is_open_streaming {
                hold_style
            } else {
                cell_style
            },
            is_open_streaming,
        );
        if row_idx + 1 < table.rows.len() {
            out.push(sep_rule.clone());
        }
    }

    out.push(make_rule(
        box_g.bottom_left,
        box_g.tee_up,
        box_g.bottom_right,
    ));
    out
}

#[expect(
    clippy::too_many_arguments,
    reason = "internal table row painter taking layout vectors and styles"
)]
fn push_table_row(
    out: &mut Vec<Line<'static>>,
    cells: &[String],
    aligns: &[ColumnAlign],
    col_widths: &[usize],
    inset: &str,
    vert: &str,
    border_style: Style,
    text_style: Style,
    hold_single_line: bool,
) {
    let wrapped: Vec<Vec<String>> = col_widths
        .iter()
        .enumerate()
        .map(|(col_idx, &col_w)| {
            let text = cells.get(col_idx).map_or("", String::as_str);
            let lines = wrap_plain_text(text, col_w.max(1));
            if hold_single_line && lines.len() > 1 {
                let first = lines.first().map_or("", String::as_str);
                let clipped = clip_to_cols(first, col_w.saturating_sub(1));
                vec![format!("{clipped}…")]
            } else {
                lines
            }
        })
        .collect();
    let row_height = if hold_single_line {
        1
    } else {
        wrapped.iter().map(Vec::len).max().unwrap_or(1).max(1)
    };

    for line_idx in 0..row_height {
        let mut spans = vec![
            Span::raw(inset.to_owned()),
            Span::styled(format!("{vert} "), border_style),
        ];
        for (col_idx, &col_w) in col_widths.iter().enumerate() {
            if col_idx > 0 {
                spans.push(Span::styled(format!(" {vert} "), border_style));
            }
            let raw = wrapped
                .get(col_idx)
                .and_then(|col_lines| col_lines.get(line_idx))
                .map_or("", String::as_str);
            let align = aligns.get(col_idx).copied().unwrap_or(ColumnAlign::Left);
            spans.push(Span::styled(align_cell(raw, col_w, align), text_style));
        }
        spans.push(Span::styled(format!(" {vert}"), border_style));
        out.push(Line::from(spans));
    }
}

fn align_cell(text: &str, width: usize, align: ColumnAlign) -> String {
    let clipped = clip_to_cols(text, width);
    let gap = width.saturating_sub(display_width(&clipped));
    if gap == 0 {
        return clipped;
    }
    match align {
        ColumnAlign::Left => format!("{clipped}{}", " ".repeat(gap)),
        ColumnAlign::Right => format!("{}{clipped}", " ".repeat(gap)),
        ColumnAlign::Center => {
            let left = gap / 2;
            let right = gap - left;
            format!("{}{clipped}{}", " ".repeat(left), " ".repeat(right))
        }
    }
}

fn longest_word(text: &str) -> usize {
    text.split_whitespace()
        .map(display_width)
        .max()
        .unwrap_or(1)
        .min(MAX_WORD_COLS)
}

/// Shrink columns proportionally to fit `available` interior cells (`table.ts` algorithm).
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "non-negative proportional column width distribution bounded by available"
)]
pub(super) fn fit_columns(natural: &[usize], words: &[usize], available: usize) -> Vec<usize> {
    let count = natural.len();
    let mut mins: Vec<usize> = words.to_vec();
    let mut min_total: usize = mins.iter().sum();
    if min_total > available {
        mins = vec![1; count];
        let spare = available.saturating_sub(count);
        if spare > 0 {
            let weight: usize = words.iter().map(|w| w.saturating_sub(1)).sum();
            let mut given = 0usize;
            for (slot, &word) in mins.iter_mut().zip(words) {
                let grow = if weight > 0 {
                    ((word.saturating_sub(1) as f64 / weight as f64) * spare as f64).floor()
                        as usize
                } else {
                    0
                };
                *slot = slot.saturating_add(grow);
                given = given.saturating_add(grow);
            }
            for slot in &mut mins {
                if given >= spare {
                    break;
                }
                *slot = slot.saturating_add(1);
                given += 1;
            }
        }
        min_total = mins.iter().sum();
    }

    let potential: usize = natural
        .iter()
        .zip(&mins)
        .map(|(&nat, &min_w)| nat.saturating_sub(min_w))
        .sum();
    let extra = available.saturating_sub(min_total);
    let mut widths: Vec<usize> = mins
        .iter()
        .zip(natural)
        .map(|(&min_w, &nat)| {
            if potential > 0 {
                let add = ((nat.saturating_sub(min_w) as f64 / potential as f64) * extra as f64)
                    .floor() as usize;
                min_w.saturating_add(add)
            } else {
                min_w
            }
        })
        .collect();

    let mut remaining = available.saturating_sub(widths.iter().sum::<usize>());
    while remaining > 0 {
        let mut grew = false;
        for (slot, &nat) in widths.iter_mut().zip(natural) {
            if remaining == 0 {
                break;
            }
            if *slot < nat {
                *slot += 1;
                remaining -= 1;
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
    widths
}

/// The cells of a row. A pipe behind a backslash is part of the text.
fn split_table_row(line: &str) -> Vec<String> {
    let trimmed = line.trim();
    let mut chars = trimmed
        .strip_prefix('|')
        .unwrap_or(trimmed)
        .chars()
        .peekable();
    let mut cells = Vec::new();
    let mut cell = String::new();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' if chars.next_if_eq(&'|').is_some() => cell.push('|'),
            '|' => cells.push(std::mem::take(&mut cell).trim().to_owned()),
            other => cell.push(other),
        }
    }
    // The last pipe only ends the row.
    if !cell.is_empty() || cells.is_empty() {
        cells.push(cell.trim().to_owned());
    }
    cells
}

fn parse_alignment_row(line: &str) -> Option<Vec<ColumnAlign>> {
    let cells = split_table_row(line);
    if cells.is_empty() {
        return None;
    }
    let mut aligns = Vec::with_capacity(cells.len());
    for cell in cells {
        let trimmed = cell.trim();
        let left = trimmed.starts_with(':');
        let right = trimmed.ends_with(':');
        let core = trimmed.trim_matches(':');
        if core.len() < 3 || !core.bytes().all(|byte| byte == b'-') {
            return None;
        }
        aligns.push(match (left, right) {
            (true, true) => ColumnAlign::Center,
            (false, true) => ColumnAlign::Right,
            _ => ColumnAlign::Left,
        });
    }
    Some(aligns)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_fitted_gfm_table_and_holds_streaming_open_row() {
        let theme = OmsTheme::dark();
        let lines = vec![
            "| Name | Role | Notes |",
            "|:-----|:----:|------:|",
            "| Rust | Core | Fast |",
            "| Partial | Streaming | very long unfinished cell text",
        ];
        let (table, consumed) = parse_markdown_table(&lines, 0, false).expect("table");
        assert_eq!(consumed, 4);
        assert!(table.has_streaming_open_row);

        let rendered = render_markdown_table(&theme, &table, "  ", 48);
        let text: String = rendered
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("┌"), "{text}");
        assert!(text.contains("Name"), "{text}");
        assert!(text.contains("Rust"), "{text}");
        assert!(
            text.contains("…"),
            "streaming row should hold with ellipsis:\n{text}"
        );
    }

    #[test]
    fn empty_columns_do_not_make_a_table_wider_than_its_space() {
        let lines = vec!["| Name |  |  |", "|---|---|---|", "| Rust |  |  |"];
        let (table, _) = parse_markdown_table(&lines, 0, true).expect("table");
        for width in 15..24 {
            for line in render_markdown_table(&OmsTheme::dark(), &table, "  ", width) {
                assert!(line.width() <= width, "{width}: {line}");
            }
        }
    }

    #[test]
    fn an_escaped_pipe_is_part_of_its_cell() {
        assert_eq!(split_table_row(r"| x\|y | z |"), ["x|y", "z"]);
        assert_eq!(split_table_row(r"a | b\|"), ["a", "b|"]);
        assert_eq!(split_table_row("| a | |"), ["a", ""]);
        assert_eq!(split_table_row("|"), [""]);
    }

    /// A wide table with many short rows would take up memory for each missing cell.
    #[test]
    fn missing_cells_are_not_stored() {
        let lines = vec![
            "| A | B | C |",
            "|---|---|---|",
            "| 1 |",
            "| 1 | 2 | 3 | 4 |",
        ];
        let (table, _) = parse_markdown_table(&lines, 0, true).expect("table");
        let lengths: Vec<_> = table.rows.iter().map(Vec::len).collect();
        assert_eq!(lengths, [1, 3]);
        let rendered = render_markdown_table(&OmsTheme::dark(), &table, "", 40);
        assert!(rendered.iter().all(|line| line.width() == 13));
    }
}
