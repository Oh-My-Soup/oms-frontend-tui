//! Drawing of the composer: wrapped draft, visible window and caret.

use ratatui::{
    style::Style,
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
    )
}

/// Render the active composer shape constrained to `max_height` while applying a customizable
/// [`StatusBarPreset`], [`StatusSegmentRegistry`], and live [`StatusSegmentMetadata`].
#[expect(
    clippy::too_many_arguments,
    reason = "composer rendering requires theme, shape, editor, status inputs, dimensions, and preset metadata"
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

    let (text, cursor_byte) = draft_around_caret(editor, body_budget);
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

    // 4. Render visible content rows
    for (rel_idx, (row_str, row_w)) in visible_slice.iter().enumerate() {
        let is_last_visible = rel_idx + 1 == visible_count;
        let pad = " ".repeat(content_width.saturating_sub(*row_w));

        match shape {
            ComposerShapeId::Box => {
                if is_last_visible {
                    // `shapes.ts` lines 234-239: merged bottom border `╰─ <text><pad> ─╯`
                    let left = format!("{}{} ", box_g.bottom_left, box_g.horizontal);
                    let right = format!(" {}{}", box_g.horizontal, box_g.bottom_right);
                    lines.push(Line::from(vec![
                        Span::styled(left, border_style),
                        Span::styled(format!("{row_str}{pad}"), text_style),
                        Span::styled(right, border_style),
                    ]));
                } else {
                    let left = format!("{}  ", box_g.vertical);
                    let right = format!("  {}", box_g.vertical);
                    lines.push(Line::from(vec![
                        Span::styled(left, border_style),
                        Span::styled(format!("{row_str}{pad}"), text_style),
                        Span::styled(right, border_style),
                    ]));
                }
            }
            ComposerShapeId::Band => {
                let gutter = if rel_idx == 0 {
                    format!("{}{} ", box_g.bottom_left, box_g.horizontal)
                } else {
                    "   ".to_owned()
                };
                lines.push(Line::from(vec![
                    Span::styled(gutter, border_style),
                    Span::styled(format!("{row_str}{pad}"), text_style),
                ]));
            }
            ComposerShapeId::Claude | ComposerShapeId::Borderless | ComposerShapeId::Rule => {
                let gutter = if rel_idx == 0 {
                    format!("{} ", sym.nav_cursor)
                } else {
                    "  ".to_owned()
                };
                lines.push(Line::from(vec![
                    Span::styled(gutter, border_style),
                    Span::styled(format!("{row_str}{pad}"), text_style),
                ]));
            }
            ComposerShapeId::Pi => {
                lines.push(Line::from(vec![Span::styled(
                    format!(" {row_str}{pad} "),
                    text_style,
                )]));
            }
            ComposerShapeId::Field => {
                // `shapes.ts` line 339: `▐` + filled interior + `▌`
                lines.push(Line::from(vec![
                    Span::styled("▐".to_owned(), accent_style),
                    Span::styled(format!(" {row_str}{pad} "), surface_style),
                    Span::styled("▌".to_owned(), accent_style),
                ]));
            }
            ComposerShapeId::Rail => {
                // `shapes.ts` line 359: `▎` + filled interior
                lines.push(Line::from(vec![
                    Span::styled(
                        "▎".to_owned(),
                        Style::default().fg(theme.accent.to_ratatui()).bg(filled_bg),
                    ),
                    Span::styled(format!(" {row_str}{pad}  "), surface_style),
                ]));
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

/// The lines of the draft that can be among the `rows` rows around the caret, and the position of
/// the caret in them. A line takes at least one row, so `rows` lines in each direction are enough.
///
/// The rest of a large paste would otherwise be wrapped again for every frame.
fn draft_around_caret(editor: &ComposerEditor, rows: usize) -> (String, usize) {
    let (before, after) = editor
        .text()
        .split_at_checked(editor.cursor_byte())
        .unwrap_or((editor.text(), ""));
    let start = before
        .rmatch_indices('\n')
        .nth(rows)
        .map_or(0, |(newline, _)| newline + 1);
    let end = after
        .match_indices('\n')
        .nth(rows)
        .map_or(after.len(), |(newline, _)| newline);
    let before = before.get(start..).unwrap_or(before);
    let after = after.get(..end).unwrap_or(after);
    let text = sanitize_terminal_text(&format!("{before}{after}"));
    let cursor_byte = sanitize_terminal_text(before).len().min(text.len());
    (text, cursor_byte)
}

fn wrap_editor_lines_with_cursor(
    text: &str,
    cursor_byte: usize,
    max_width: usize,
) -> (Vec<(String, usize)>, usize, usize) {
    let width = max_width.max(1);
    let mut rows: Vec<(String, usize)> = Vec::new();
    let mut current = String::new();
    let mut current_w = 0usize;

    let mut caret_row = 0usize;
    let mut caret_col = 0usize;
    let mut caret_recorded = false;

    for (byte_idx, grapheme) in text.grapheme_indices(true) {
        if is_newline_grapheme(grapheme) {
            if !caret_recorded && byte_idx >= cursor_byte {
                if current_w >= width && !current.is_empty() {
                    rows.push((std::mem::take(&mut current), current_w));
                    current_w = 0;
                }
                caret_row = rows.len();
                caret_col = current_w;
                caret_recorded = true;
            }
            rows.push((std::mem::take(&mut current), current_w));
            current_w = 0;
            continue;
        }

        let g_w = UnicodeWidthStr::width(grapheme);
        // Perform soft-wrap check BEFORE recording the caret for this grapheme!
        if current_w + g_w > width && !current.is_empty() {
            rows.push((std::mem::take(&mut current), current_w));
            current_w = 0;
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
            rows.push((std::mem::take(&mut current), current_w));
            current_w = 0;
        }
        caret_row = rows.len();
        caret_col = current_w;
    }
    rows.push((current, current_w));

    (rows, caret_row, caret_col)
}
