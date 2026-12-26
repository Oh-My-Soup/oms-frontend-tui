//! Drawing of the composer: wrapped draft, visible window and caret.

use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::{ComposerEditor, ComposerShapeId, composer_border_color, editor::is_newline_grapheme};
use crate::{
    status_bar::{StatusAttachment, StatusBarInput, render_status_bar},
    status_presets::{
        StatusBarPreset, StatusSegmentMetadata, StatusSegmentRegistry,
        render_status_bar_with_preset,
    },
    theme::OmsTheme,
    tsp::sanitize_terminal_text,
};

/// Rendered composer lines plus optional `(col, row)` caret offset relative to the composer area.
#[derive(Debug, Clone)]
pub struct RenderedComposer {
    pub lines: Vec<Line<'static>>,
    pub cursor_pos: Option<(u16, u16)>,
}

/// Render the active composer shape (`Box`, `Band`, `Claude`, `Pi`, `Borderless`, `Rule`, `Field`, `Rail`)
/// along with its attached status bar and wrapped multi-line draft without height clipping.
pub fn render_composer(
    theme: &OmsTheme,
    shape: ComposerShapeId,
    editor: &ComposerEditor,
    status_input: &StatusBarInput<'_>,
    width: usize,
) -> RenderedComposer {
    render_composer_in_height(theme, shape, editor, status_input, width, None)
}

/// Render the active composer shape constrained to an optional `max_height` viewport.
///
/// Separates fixed top chrome lines, a caret-tracking scrollable window of wrapped draft body
/// rows, and fixed bottom chrome lines so tall multi-line drafts ALWAYS keep top/bottom chrome
/// visible and scroll the draft viewport to keep the caret visible with an accurately translated
/// `cursor_pos`.
pub fn render_composer_in_height(
    theme: &OmsTheme,
    shape: ComposerShapeId,
    editor: &ComposerEditor,
    status_input: &StatusBarInput<'_>,
    width: usize,
    max_height: Option<usize>,
) -> RenderedComposer {
    render_composer_in_height_with_status(
        theme,
        shape,
        editor,
        status_input,
        width,
        max_height,
        StatusBarPreset::Default,
        &StatusSegmentRegistry::default(),
        &StatusSegmentMetadata::default(),
        None,
    )
}

/// Render the active composer shape constrained to `max_height` while applying a customizable
/// [`StatusBarPreset`], [`StatusSegmentRegistry`], live [`StatusSegmentMetadata`], and optional
/// Vim Visual-mode byte selection highlight `(start, end)`.
#[expect(
    clippy::too_many_arguments,
    reason = "composer rendering requires theme, shape, editor, status inputs, dimensions, preset metadata, and visual selection"
)]
pub(crate) fn render_composer_in_height_with_status(
    theme: &OmsTheme,
    shape: ComposerShapeId,
    editor: &ComposerEditor,
    status_input: &StatusBarInput<'_>,
    width: usize,
    max_height: Option<usize>,
    preset: StatusBarPreset,
    registry: &StatusSegmentRegistry,
    meta: &StatusSegmentMetadata,
    visual_selection: Option<(usize, usize)>,
) -> RenderedComposer {
    if width < 6 || max_height == Some(0) {
        return RenderedComposer {
            lines: Vec::new(),
            cursor_pos: None,
        };
    }

    let sym = theme.symbols();
    let box_g = sym.box_round;
    let border_rgb = composer_border_color(theme, editor.text(), status_input.thinking_effort);
    let mut status_in = status_input.clone();
    status_in.unused_gauge_color = border_rgb;

    let term_bg = theme.terminal_bg.to_ratatui();
    let border_style = Style::default().fg(border_rgb.to_ratatui()).bg(term_bg);
    let accent_style = Style::default().fg(theme.accent.to_ratatui()).bg(term_bg);
    let text_style = Style::default().fg(theme.text.to_ratatui()).bg(term_bg);
    let filled_bg = theme.selected_bg.to_ratatui();
    let surface_style = Style::default().fg(theme.text.to_ratatui()).bg(filled_bg);
    let visual_style = Style::default()
        .fg(theme.text.to_ratatui())
        .bg(filled_bg)
        .add_modifier(Modifier::REVERSED);

    // Determine content width inside each shape's horizontal chrome (`shapes.ts`).
    let (content_width, text_col_offset): (usize, usize) = match shape {
        ComposerShapeId::Box => (width.saturating_sub(6).max(1), 3),
        ComposerShapeId::Band => (width.saturating_sub(3).max(1), 3),
        ComposerShapeId::Claude | ComposerShapeId::Borderless | ComposerShapeId::Rule => {
            (width.saturating_sub(2).max(1), 2)
        }
        ComposerShapeId::Pi => (width.saturating_sub(2).max(1), 1),
        ComposerShapeId::Field | ComposerShapeId::Rail => (width.saturating_sub(4).max(1), 2),
    };

    // 1. Fixed top chrome lines
    let mut top_lines: Vec<Line<'static>> = Vec::new();
    match shape {
        ComposerShapeId::Box => {
            let left_edge = format!("{}{}{}", box_g.top_left, box_g.horizontal, box_g.horizontal);
            let right_edge = format!(
                "{}{}{}",
                box_g.horizontal, box_g.horizontal, box_g.top_right
            );
            let fill = width.saturating_sub(6);
            let status = render_status_bar_with_preset(
                theme,
                &status_in,
                StatusAttachment::TopBorder,
                fill,
                preset,
                registry,
                meta,
            );
            let rem = fill.saturating_sub(status.width);

            let mut top_spans = Vec::with_capacity(status.spans.len() + 3);
            top_spans.push(Span::styled(left_edge, border_style));
            top_spans.extend(status.spans);
            if rem > 0 {
                top_spans.push(Span::styled(box_g.horizontal.repeat(rem), border_style));
            }
            top_spans.push(Span::styled(right_edge, border_style));
            top_lines.push(Line::from(top_spans));
        }
        ComposerShapeId::Band => {
            let status = render_status_bar_with_preset(
                theme,
                &status_in,
                StatusAttachment::TopBand,
                width,
                preset,
                registry,
                meta,
            );
            top_lines.push(Line::from(status.spans));
        }
        ComposerShapeId::Claude | ComposerShapeId::Rule => {
            top_lines.push(render_top_rule_with_chip(
                theme,
                &status_in,
                border_style,
                width,
            ));
        }
        ComposerShapeId::Pi => {
            top_lines.push(Line::from(Span::styled(
                box_g.horizontal.repeat(width),
                border_style,
            )));
        }
        ComposerShapeId::Borderless | ComposerShapeId::Field | ComposerShapeId::Rail => {}
    }

    let is_ascii = theme.symbol_preset == crate::theme::SymbolPreset::Ascii;
    if !editor.attachments().is_empty() {
        let chips: Vec<String> = editor
            .attachments()
            .iter()
            .map(|att| att.display_chip(is_ascii))
            .collect();
        let bar_text = crate::text_layout::clip_to_cols(&chips.join(" "), content_width);
        let bar_pad =
            " ".repeat(content_width.saturating_sub(UnicodeWidthStr::width(bar_text.as_str())));
        let chip_style = Style::default()
            .fg(theme.border_accent.to_ratatui())
            .bg(term_bg);
        let chip_line = match shape {
            ComposerShapeId::Box => Line::from(vec![
                Span::styled(format!("{}  ", box_g.vertical), border_style),
                Span::styled(format!("{bar_text}{bar_pad}"), chip_style),
                Span::styled(format!("  {}", box_g.vertical), border_style),
            ]),
            ComposerShapeId::Field => Line::from(vec![
                Span::styled("▐".to_owned(), accent_style),
                Span::styled(format!(" {bar_text}{bar_pad} "), surface_style),
                Span::styled("▌".to_owned(), accent_style),
            ]),
            ComposerShapeId::Rail => Line::from(vec![
                Span::styled(
                    "▎".to_owned(),
                    Style::default().fg(theme.accent.to_ratatui()).bg(filled_bg),
                ),
                Span::styled(format!(" {bar_text}{bar_pad}  "), surface_style),
            ]),
            ComposerShapeId::Band
            | ComposerShapeId::Claude
            | ComposerShapeId::Borderless
            | ComposerShapeId::Rule
            | ComposerShapeId::Pi => Line::from(vec![
                Span::styled(" ".repeat(text_col_offset), text_style),
                Span::styled(format!("{bar_text}{bar_pad}"), chip_style),
            ]),
        };
        top_lines.push(chip_line);
    }

    // 2. Fixed bottom chrome lines
    let mut bottom_lines: Vec<Line<'static>> = Vec::new();
    match shape {
        ComposerShapeId::Box | ComposerShapeId::Band => {}
        ComposerShapeId::Claude => {
            bottom_lines.push(Line::from(Span::styled(
                box_g.horizontal.repeat(width),
                border_style,
            )));
            let bottom = render_status_bar_with_preset(
                theme,
                &status_in,
                StatusAttachment::BottomLeft,
                width,
                preset,
                registry,
                meta,
            );
            bottom_lines.push(Line::from(bottom.spans));
        }
        ComposerShapeId::Pi => {
            bottom_lines.push(Line::from(Span::styled(
                box_g.horizontal.repeat(width),
                border_style,
            )));
            let bottom = render_status_bar_with_preset(
                theme,
                &status_in,
                StatusAttachment::BottomFull,
                width,
                preset,
                registry,
                meta,
            );
            bottom_lines.push(Line::from(bottom.spans));
        }
        ComposerShapeId::Borderless => {
            let bottom = render_status_bar_with_preset(
                theme,
                &status_in,
                StatusAttachment::BottomFull,
                width,
                preset,
                registry,
                meta,
            );
            bottom_lines.push(Line::from(bottom.spans));
        }
        ComposerShapeId::Rule => {
            bottom_lines.push(Line::from(Span::styled(" ".repeat(width), text_style)));
            let bottom = render_status_bar_with_preset(
                theme,
                &status_in,
                StatusAttachment::BottomLeft,
                width,
                preset,
                registry,
                meta,
            );
            bottom_lines.push(Line::from(bottom.spans));
        }
        ComposerShapeId::Field | ComposerShapeId::Rail => {
            bottom_lines.push(Line::from(Span::styled(" ".repeat(width), text_style)));
            let bottom = render_status_bar_with_preset(
                theme,
                &status_in,
                StatusAttachment::BottomFull,
                width,
                preset,
                registry,
                meta,
            );
            bottom_lines.push(Line::from(bottom.spans));
        }
    }

    // 3. Compute caret-tracking visible draft window inside available height budget
    let (kept_top, kept_bottom, body_budget) = match max_height {
        None => (top_lines, bottom_lines, usize::MAX),
        Some(limit) => {
            let full_chrome = top_lines.len() + bottom_lines.len();
            if limit > full_chrome {
                (top_lines, bottom_lines, limit - full_chrome)
            } else {
                // Always keep at least 1 body row so the caret stays visible, then allocate
                // remaining chrome budget to top chrome and bottom status bar.
                let chrome_budget = limit.saturating_sub(1);
                let keep_top_n = top_lines.len().min(chrome_budget);
                let keep_bottom_n = bottom_lines.len().min(chrome_budget - keep_top_n);
                let kept_top = top_lines.into_iter().take(keep_top_n).collect();
                let drop_bottom = bottom_lines.len().saturating_sub(keep_bottom_n);
                let kept_bottom = bottom_lines.into_iter().skip(drop_bottom).collect();
                (kept_top, kept_bottom, 1)
            }
        }
    };

    let (text, cursor_byte, window_selection) =
        draft_around_caret(editor, body_budget, visual_selection);
    let (wrapped_rows, caret_row, caret_col) =
        wrap_editor_lines_with_cursor(&text, cursor_byte, content_width);
    let total_wrapped = wrapped_rows.len();
    let visible_start = if total_wrapped <= body_budget || caret_row < body_budget {
        0
    } else {
        (caret_row + 1 - body_budget).min(total_wrapped - body_budget)
    };
    let visible_end = visible_start.saturating_add(body_budget).min(total_wrapped);
    #[expect(
        clippy::indexing_slicing,
        reason = "visible_start <= visible_end <= wrapped_rows.len() by the min() bounds above"
    )]
    let visible_slice = &wrapped_rows[visible_start..visible_end];
    let visible_count = visible_slice.len();

    let first_text_row_index = kept_top.len();
    let mut lines: Vec<Line<'static>> =
        Vec::with_capacity(kept_top.len() + visible_count + kept_bottom.len());
    lines.extend(kept_top);

    // 4. Render visible content rows (with Vim Visual selection highlight when active)
    for (rel_idx, row) in visible_slice.iter().enumerate() {
        let is_last_visible = rel_idx + 1 == visible_count;
        let pad = " ".repeat(content_width.saturating_sub(row.width));
        let is_surface = matches!(shape, ComposerShapeId::Field | ComposerShapeId::Rail);
        let row_base_style = if is_surface {
            surface_style
        } else {
            text_style
        };
        let content_spans =
            build_row_content_spans(row, pad, window_selection, row_base_style, visual_style);

        match shape {
            ComposerShapeId::Box => {
                let (left, right) = if is_last_visible {
                    // `shapes.ts` lines 234-239: merged bottom border `╰─ <text><pad> ─╯`
                    (
                        format!("{}{} ", box_g.bottom_left, box_g.horizontal),
                        format!(" {}{}", box_g.horizontal, box_g.bottom_right),
                    )
                } else {
                    (
                        format!("{}  ", box_g.vertical),
                        format!("  {}", box_g.vertical),
                    )
                };
                let mut spans = Vec::with_capacity(content_spans.len() + 2);
                spans.push(Span::styled(left, border_style));
                spans.extend(content_spans);
                spans.push(Span::styled(right, border_style));
                lines.push(Line::from(spans));
            }
            ComposerShapeId::Band => {
                let gutter = if rel_idx == 0 {
                    format!("{}{} ", box_g.bottom_left, box_g.horizontal)
                } else {
                    "   ".to_owned()
                };
                let mut spans = Vec::with_capacity(content_spans.len() + 1);
                spans.push(Span::styled(gutter, border_style));
                spans.extend(content_spans);
                lines.push(Line::from(spans));
            }
            ComposerShapeId::Claude | ComposerShapeId::Borderless | ComposerShapeId::Rule => {
                let gutter = if rel_idx == 0 {
                    format!("{} ", sym.nav_cursor)
                } else {
                    "  ".to_owned()
                };
                let mut spans = Vec::with_capacity(content_spans.len() + 1);
                spans.push(Span::styled(gutter, border_style));
                spans.extend(content_spans);
                lines.push(Line::from(spans));
            }
            ComposerShapeId::Pi => {
                let mut spans = Vec::with_capacity(content_spans.len() + 2);
                spans.push(Span::styled(" ".to_owned(), text_style));
                spans.extend(content_spans);
                spans.push(Span::styled(" ".to_owned(), text_style));
                lines.push(Line::from(spans));
            }
            ComposerShapeId::Field => {
                // `shapes.ts` line 339: `▐` + filled interior + `▌`
                let mut spans = Vec::with_capacity(content_spans.len() + 4);
                spans.push(Span::styled("▐".to_owned(), accent_style));
                spans.push(Span::styled(" ".to_owned(), surface_style));
                spans.extend(content_spans);
                spans.push(Span::styled(" ".to_owned(), surface_style));
                spans.push(Span::styled("▌".to_owned(), accent_style));
                lines.push(Line::from(spans));
            }
            ComposerShapeId::Rail => {
                // `shapes.ts` line 359: `▎` + filled interior
                let mut spans = Vec::with_capacity(content_spans.len() + 3);
                spans.push(Span::styled(
                    "▎".to_owned(),
                    Style::default().fg(theme.accent.to_ratatui()).bg(filled_bg),
                ));
                spans.push(Span::styled(" ".to_owned(), surface_style));
                spans.extend(content_spans);
                spans.push(Span::styled("  ".to_owned(), surface_style));
                lines.push(Line::from(spans));
            }
        }
    }

    lines.extend(kept_bottom);

    #[expect(
        clippy::cast_possible_truncation,
        reason = "capped below width, which callers take from a u16 terminal area"
    )]
    let cursor_x = (text_col_offset + caret_col).min(width.saturating_sub(1)) as u16;
    let visible_caret_row = caret_row.saturating_sub(visible_start);
    #[expect(
        clippy::cast_possible_truncation,
        reason = "exceeding u16 needs over 65k visual draft rows rendered without a height limit"
    )]
    let cursor_y = (first_text_row_index + visible_caret_row) as u16;

    RenderedComposer {
        lines,
        cursor_pos: Some((cursor_x, cursor_y)),
    }
}

fn render_top_rule_with_chip(
    theme: &OmsTheme,
    status_in: &StatusBarInput<'_>,
    border_style: Style,
    width: usize,
) -> Line<'static> {
    let horiz = theme.symbols().box_round.horizontal;
    if width <= 4 {
        return Line::from(Span::styled(horiz.repeat(width), border_style));
    }
    let chip = render_status_bar(
        theme,
        status_in,
        StatusAttachment::TopRuleChip,
        width.saturating_sub(2),
    );
    if chip.width == 0 || chip.width + 1 > width {
        return Line::from(Span::styled(horiz.repeat(width), border_style));
    }
    let lead = width.saturating_sub(chip.width + 1);
    let mut spans = Vec::with_capacity(chip.spans.len() + 2);
    spans.push(Span::styled(horiz.repeat(lead), border_style));
    spans.extend(chip.spans);
    spans.push(Span::styled(horiz.to_owned(), border_style));
    Line::from(spans)
}

/// One soft-wrapped composer row paired with its byte range inside the sanitized draft window.
struct WrappedRow {
    text: String,
    width: usize,
    byte_start: usize,
    byte_end: usize,
}

fn build_row_content_spans(
    row: &WrappedRow,
    pad: String,
    selection: Option<(usize, usize)>,
    base_style: Style,
    visual_style: Style,
) -> Vec<Span<'static>> {
    let Some((sel_start, sel_end)) = selection else {
        return vec![Span::styled(format!("{}{pad}", row.text), base_style)];
    };
    if sel_start >= sel_end {
        return vec![Span::styled(format!("{}{pad}", row.text), base_style)];
    }

    // Highlight one padding cell on an empty line included in a VisualLine selection.
    if row.text.is_empty() {
        if sel_start <= row.byte_start && sel_end > row.byte_start && !pad.is_empty() {
            let rest = pad.get(1..).unwrap_or("");
            let mut spans = vec![Span::styled(" ".to_owned(), visual_style)];
            if !rest.is_empty() {
                spans.push(Span::styled(rest.to_owned(), base_style));
            }
            return spans;
        }
        return vec![Span::styled(pad, base_style)];
    }

    if sel_end <= row.byte_start || sel_start >= row.byte_end {
        return vec![Span::styled(format!("{}{pad}", row.text), base_style)];
    }

    let raw_lo = sel_start.saturating_sub(row.byte_start).min(row.text.len());
    let raw_hi = sel_end.saturating_sub(row.byte_start).min(row.text.len());
    let lo = row.text.floor_char_boundary(raw_lo);
    let hi = row.text.ceil_char_boundary(raw_hi).min(row.text.len());
    if lo >= hi {
        return vec![Span::styled(format!("{}{pad}", row.text), base_style)];
    }

    let mut spans = Vec::with_capacity(4);
    if lo > 0 {
        if let Some(prefix) = row.text.get(..lo) {
            spans.push(Span::styled(prefix.to_owned(), base_style));
        }
    }
    if let Some(selected) = row.text.get(lo..hi) {
        spans.push(Span::styled(selected.to_owned(), visual_style));
    }
    if hi < row.text.len() {
        if let Some(suffix) = row.text.get(hi..) {
            spans.push(Span::styled(format!("{suffix}{pad}"), base_style));
            return spans;
        }
    }
    if !pad.is_empty() {
        spans.push(Span::styled(pad, base_style));
    }
    spans
}

/// The lines of the draft that can be among the `rows` rows around the caret, plus the caret byte
/// offset and optional Vim Visual selection range translated into that sanitized window.
///
/// The rest of a large paste would otherwise be wrapped again for every frame.
fn draft_around_caret(
    editor: &ComposerEditor,
    rows: usize,
    visual_selection: Option<(usize, usize)>,
) -> (String, usize, Option<(usize, usize)>) {
    let full = editor.text();
    let (before, after) = full
        .split_at_checked(editor.cursor_byte())
        .unwrap_or((full, ""));
    let window_start = before
        .rmatch_indices('\n')
        .nth(rows)
        .map_or(0, |(newline, _)| newline + 1);
    let after_end = after
        .match_indices('\n')
        .nth(rows)
        .map_or(after.len(), |(newline, _)| newline);
    let window_end = before.len().saturating_add(after_end).min(full.len());
    let before_win = before.get(window_start..).unwrap_or(before);
    let after_win = after.get(..after_end).unwrap_or(after);
    let raw_window = format!("{before_win}{after_win}");
    let text = sanitize_terminal_text(&raw_window);
    let cursor_byte = sanitize_terminal_text(before_win).len().min(text.len());

    let mapped_sel = visual_selection.and_then(|(sel_start, sel_end)| {
        if sel_start >= sel_end || sel_end <= window_start || sel_start >= window_end {
            return None;
        }
        let rel_start = sel_start
            .max(window_start)
            .saturating_sub(window_start)
            .min(raw_window.len());
        let rel_end = sel_end
            .min(window_end)
            .saturating_sub(window_start)
            .min(raw_window.len());
        let clean_start = sanitize_terminal_text(
            raw_window
                .get(..raw_window.floor_char_boundary(rel_start))
                .unwrap_or(""),
        )
        .len()
        .min(text.len());
        let clean_end = sanitize_terminal_text(
            raw_window
                .get(..raw_window.floor_char_boundary(rel_end))
                .unwrap_or(""),
        )
        .len()
        .min(text.len());
        (clean_start < clean_end).then_some((clean_start, clean_end))
    });

    (text, cursor_byte, mapped_sel)
}

fn wrap_editor_lines_with_cursor(
    text: &str,
    cursor_byte: usize,
    max_width: usize,
) -> (Vec<WrappedRow>, usize, usize) {
    let width = max_width.max(1);
    let mut rows: Vec<WrappedRow> = Vec::new();
    let mut current = String::new();
    let mut current_w = 0usize;
    let mut row_byte_start = 0usize;

    let mut caret_row = 0usize;
    let mut caret_col = 0usize;
    let mut caret_recorded = false;

    for (byte_idx, grapheme) in text.grapheme_indices(true) {
        if is_newline_grapheme(grapheme) {
            if !caret_recorded && byte_idx >= cursor_byte {
                if current_w >= width && !current.is_empty() {
                    rows.push(WrappedRow {
                        text: std::mem::take(&mut current),
                        width: current_w,
                        byte_start: row_byte_start,
                        byte_end: byte_idx,
                    });
                    current_w = 0;
                    row_byte_start = byte_idx;
                }
                caret_row = rows.len();
                caret_col = current_w;
                caret_recorded = true;
            }
            rows.push(WrappedRow {
                text: std::mem::take(&mut current),
                width: current_w,
                byte_start: row_byte_start,
                byte_end: byte_idx,
            });
            current_w = 0;
            row_byte_start = byte_idx.saturating_add(grapheme.len());
            continue;
        }

        let g_w = UnicodeWidthStr::width(grapheme);
        // Perform soft-wrap check BEFORE recording the caret for this grapheme!
        if current_w + g_w > width && !current.is_empty() {
            rows.push(WrappedRow {
                text: std::mem::take(&mut current),
                width: current_w,
                byte_start: row_byte_start,
                byte_end: byte_idx,
            });
            current_w = 0;
            row_byte_start = byte_idx;
        }

        if !caret_recorded && byte_idx >= cursor_byte {
            caret_row = rows.len();
            caret_col = current_w;
            caret_recorded = true;
        }

        current.push_str(grapheme);
        current_w += g_w;
    }

    if !caret_recorded {
        // When caret sits right after an exactly full visual row, open a real subsequent
        // visual row `(row + 1, 0)` instead of clamping onto the preceding character/border.
        if current_w >= width && !current.is_empty() {
            rows.push(WrappedRow {
                text: std::mem::take(&mut current),
                width: current_w,
                byte_start: row_byte_start,
                byte_end: text.len(),
            });
            current_w = 0;
            row_byte_start = text.len();
        }
        caret_row = rows.len();
        caret_col = current_w;
    }
    rows.push(WrappedRow {
        text: current,
        width: current_w,
        byte_start: row_byte_start,
        byte_end: text.len(),
    });

    (rows, caret_row, caret_col)
}
