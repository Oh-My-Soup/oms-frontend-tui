//! R16-isolated dock dialog renderer for `oms_contracts::HostUiRequest` (`ask` dialogs).
//!
//! **CRITICAL SECURITY INVARIANT (`R16`)**:
//! This renderer NEVER renders [`crate::app::ApprovalModalState`] and NEVER shares code paths,
//! keybindings, or types with [`super::approval_dialog`]. When an approval prompt is active,
//! `frame.rs` strictly preempts this renderer.

use oms_contracts::HostUiRequest;
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::{
    app::TuiAppState,
    text_layout::{clip_to_cols, display_width, expand_tabs, wrap_plain_text},
    theme::{OmsTheme, SymbolPreset},
    tsp::{sanitize_single_line, sanitize_terminal_text},
};

/// Sanitize and split multi-line text at `\n` BEFORE wrapping each line to `max_cols`.
fn wrap_multiline_sanitized(raw: &str, max_cols: usize) -> Vec<String> {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let clean = sanitize_terminal_text(&normalized);
    let expanded = expand_tabs(&clean);
    let mut out = Vec::new();
    for raw_line in expanded.split('\n') {
        out.extend(wrap_plain_text(raw_line, max_cols));
    }
    out
}

/// Keep the trailing end of an active single-line input visible when it exceeds `max_cols`.
fn tail_to_cols(text: &str, max_cols: usize) -> String {
    if display_width(text) <= max_cols {
        return text.to_owned();
    }
    let prefix = if max_cols > 1 { "…" } else { "" };
    let budget = max_cols.saturating_sub(display_width(prefix));
    let mut kept = Vec::new();
    let mut used = 0usize;
    for grapheme in text.graphemes(true).rev() {
        let gw = UnicodeWidthStr::width(grapheme);
        if used.saturating_add(gw) > budget {
            break;
        }
        kept.push(grapheme);
        used = used.saturating_add(gw);
    }
    kept.reverse();
    let mut out = String::with_capacity(prefix.len().saturating_add(text.len()));
    out.push_str(prefix);
    for grapheme in kept {
        out.push_str(grapheme);
    }
    out
}

/// Outcome of rendering a scrollable text section within `budget` rows.
struct ScrollSection {
    /// Rendered lines (text rows plus optional overflow indicator row).
    rows: Vec<Line<'static>>,
    /// Compact range label for the dialog title when text overflows (e.g. `lines 1–14/40 · PgUp/PgDn`).
    title_badge: Option<String>,
}

/// Format an overflow/scroll indicator showing how many lines lie above/below the viewport.
fn overflow_indicator_label(start: usize, end: usize, total: usize, is_ascii: bool) -> String {
    let below = total.saturating_sub(end);
    let up = if is_ascii { "^" } else { "↑" };
    let down = if is_ascii { "v" } else { "↓" };
    let plural = |count| if count == 1 { "line" } else { "lines" };
    match (start > 0, below > 0) {
        (true, true) => {
            format!("{up} {start} above · {down} {below} below · PgUp/PgDn")
        }
        (false, true) => {
            format!("{down} {below} more {} below · PgUp/PgDn", plural(below))
        }
        (true, false) => {
            format!("{up} {start} more {} above · PgUp/PgDn", plural(start))
        }
        (false, false) => String::new(),
    }
}

/// Slice `lines` into at most `budget` rows using `state.host_ui_dialog.scroll_offset()`,
/// recording the layout scroll bounds onto `state` and appending a clear overflow indicator
/// whenever `lines.len() > budget`.
fn render_scrollable_text(
    state: &TuiAppState,
    lines: &[String],
    budget: usize,
    is_ascii: bool,
    text_style: Style,
    indicator_style: Style,
    boxed_row: &impl Fn(&str, Style) -> Line<'static>,
) -> ScrollSection {
    if budget == 0 {
        state.record_host_ui_layout(0, 0);
        return ScrollSection {
            rows: Vec::new(),
            title_badge: (!lines.is_empty()).then(|| format!("0/{} · PgUp/PgDn", lines.len())),
        };
    }

    let total = lines.len();
    if total <= budget {
        state.record_host_ui_layout(0, budget);
        let rows = lines
            .iter()
            .map(|line| boxed_row(line, text_style))
            .collect();
        return ScrollSection {
            rows,
            title_badge: None,
        };
    }

    let show_indicator_row = budget >= 2;
    let visible = budget
        .saturating_sub(usize::from(show_indicator_row))
        .max(1);
    let max_scroll = total.saturating_sub(visible);
    state.record_host_ui_layout(max_scroll, visible);

    let start = state.host_ui_dialog.scroll_offset().min(max_scroll);
    let end = start.saturating_add(visible).min(total);

    let mut rows = Vec::with_capacity(budget);
    for line in lines.iter().skip(start).take(visible) {
        rows.push(boxed_row(line, text_style));
    }
    if show_indicator_row {
        let label = overflow_indicator_label(start, end, total, is_ascii);
        rows.push(boxed_row(&label, indicator_style));
    }

    ScrollSection {
        rows,
        title_badge: Some(format!(
            "lines {}–{total_end}/{total} · PgUp/PgDn",
            start + 1,
            total_end = end
        )),
    }
}

/// Render the active non-security `HostUiRequest` (`SelectOption`, `PromptInput`, `Notify`)
/// in the dock region, or a compact muted notice row when hidden via `Alt+H`.
pub(super) fn render_host_ui_dialog(
    theme: &OmsTheme,
    state: &TuiAppState,
    request: &HostUiRequest,
    width: usize,
    max_height: usize,
) -> Vec<Line<'static>> {
    if width < 8 || max_height == 0 {
        return Vec::new();
    }

    let dialog = &state.host_ui_dialog;
    let sym = theme.symbols();
    let box_g = sym.box_round;
    let term_bg = theme.terminal_bg.to_ratatui();
    let border_style = Style::default()
        .fg(theme.border_accent.to_ratatui())
        .bg(term_bg);
    let title_style = Style::default()
        .fg(theme.border_accent.to_ratatui())
        .bg(term_bg)
        .add_modifier(Modifier::BOLD);
    let text_style = Style::default().fg(theme.text.to_ratatui()).bg(term_bg);
    let accent_style = Style::default()
        .fg(theme.accent.to_ratatui())
        .bg(theme.selected_bg.to_ratatui())
        .add_modifier(Modifier::BOLD);
    let indicator_style = Style::default().fg(theme.warning.to_ratatui()).bg(term_bg);
    let muted_style = Style::default().fg(theme.muted.to_ratatui()).bg(term_bg);
    let dim_style = Style::default().fg(theme.dim.to_ratatui()).bg(term_bg);
    let is_ascii = theme.symbol_preset == SymbolPreset::Ascii;

    if dialog.is_hidden() {
        let label = format!(
            "  {} Host UI prompt hidden · press Alt+H to show ",
            if is_ascii { "[?]" } else { "💬" }
        );
        return vec![Line::from(Span::styled(
            clip_to_cols(&label, width),
            muted_style,
        ))];
    }

    let inner = width.saturating_sub(4).max(1);
    let boxed_row = |content: &str, style: Style| -> Line<'static> {
        let clipped = clip_to_cols(content, inner);
        let pad = " ".repeat(inner.saturating_sub(display_width(&clipped)));
        Line::from(vec![
            Span::styled(format!("{} ", box_g.vertical), border_style),
            Span::styled(format!("{clipped}{pad}"), style),
            Span::styled(format!(" {}", box_g.vertical), border_style),
        ])
    };

    let (base_title, hint) = match request {
        HostUiRequest::SelectOption { .. } => (
            if is_ascii {
                " [?] Question "
            } else {
                " 💬 Question "
            },
            "↑/↓ choose · pgup/pgdn scroll · enter submit · alt+h hide · esc dismiss",
        ),
        HostUiRequest::PromptInput { .. } => (
            if is_ascii {
                " [?] Input requested "
            } else {
                " ✎ Input requested "
            },
            "type response · pgup/pgdn scroll · enter submit · alt+h hide · esc dismiss",
        ),
        HostUiRequest::Notify { .. } => (
            if is_ascii {
                " [i] Notification "
            } else {
                " ℹ Notification "
            },
            "↑/↓/pgup/pgdn scroll · enter acknowledge · alt+h hide · esc dismiss",
        ),
    };

    let body_budget = match max_height {
        1..=4 => 1,
        height => height.saturating_sub(4),
    };

    let mut title_parts: Vec<String> = Vec::new();
    let mut body_rows = Vec::new();
    match request {
        HostUiRequest::SelectOption {
            prompt, options, ..
        } => {
            let prompt_lines = wrap_multiline_sanitized(prompt, inner);
            if options.is_empty() {
                let section = render_scrollable_text(
                    state,
                    &prompt_lines,
                    body_budget,
                    is_ascii,
                    text_style,
                    indicator_style,
                    &boxed_row,
                );
                body_rows.extend(section.rows);
                if let Some(badge) = section.title_badge {
                    title_parts.push(badge);
                }
            } else {
                let selected = dialog.selected_option().min(options.len() - 1);
                let min_opt_rows = options.len().min(body_budget.div_ceil(2).max(1));
                let prompt_cap = body_budget.saturating_sub(min_opt_rows);
                let section = render_scrollable_text(
                    state,
                    &prompt_lines,
                    prompt_cap,
                    is_ascii,
                    text_style,
                    indicator_style,
                    &boxed_row,
                );
                let prompt_used = section.rows.len();
                body_rows.extend(section.rows);
                if let Some(badge) = section.title_badge {
                    title_parts.push(badge);
                }

                let option_budget = body_budget.saturating_sub(prompt_used).max(1);
                let win_start = if options.len() <= option_budget {
                    0
                } else {
                    selected
                        .saturating_sub(option_budget / 2)
                        .min(options.len().saturating_sub(option_budget))
                };
                let win_end = (win_start + option_budget).min(options.len());
                if win_start > 0 || win_end < options.len() {
                    title_parts.push(format!(
                        "opts {}–{}/{}",
                        win_start + 1,
                        win_end,
                        options.len()
                    ));
                }

                for (idx, opt) in options
                    .iter()
                    .enumerate()
                    .skip(win_start)
                    .take(win_end.saturating_sub(win_start))
                {
                    let is_sel = idx == selected;
                    let marker = if is_sel { sym.nav_cursor } else { " " };
                    let clean_opt = sanitize_single_line(opt);
                    let line = format!("{marker} {clean_opt}");
                    let style = if is_sel { accent_style } else { text_style };
                    body_rows.push(boxed_row(&line, style));
                }
            }
        }
        HostUiRequest::PromptInput {
            prompt,
            placeholder,
            ..
        } => {
            // Always reserve the last body row for the input field so the user sees what they type.
            let prompt_budget = body_budget.saturating_sub(1);
            let prompt_lines = wrap_multiline_sanitized(prompt, inner);
            let section = render_scrollable_text(
                state,
                &prompt_lines,
                prompt_budget,
                is_ascii,
                text_style,
                indicator_style,
                &boxed_row,
            );
            body_rows.extend(section.rows);
            if let Some(badge) = section.title_badge {
                title_parts.push(badge);
            }
            let field = if dialog.input_text().is_empty() {
                let ph = placeholder
                    .as_deref()
                    .map_or_else(|| "type answer…".to_owned(), sanitize_single_line);
                boxed_row(&format!("> {ph}"), dim_style)
            } else {
                let visible_input =
                    tail_to_cols(dialog.input_text(), inner.saturating_sub(3).max(1));
                boxed_row(&format!("> {visible_input}_"), title_style)
            };
            body_rows.push(field);
        }
        HostUiRequest::Notify { title, body, .. } => {
            let clean_title = sanitize_single_line(title);
            if !clean_title.is_empty() && body_rows.len() < body_budget {
                body_rows.push(boxed_row(&clean_title, title_style));
            }
            let remaining = body_budget.saturating_sub(body_rows.len());
            let body_lines = wrap_multiline_sanitized(body, inner);
            let section = render_scrollable_text(
                state,
                &body_lines,
                remaining,
                is_ascii,
                text_style,
                indicator_style,
                &boxed_row,
            );
            body_rows.extend(section.rows);
            if let Some(badge) = section.title_badge {
                title_parts.push(badge);
            }
        }
    }

    if max_height == 1 {
        return body_rows.into_iter().take(1).collect();
    }

    let title = if title_parts.is_empty() {
        base_title.to_owned()
    } else {
        format!("{base_title}({}) ", title_parts.join(" · "))
    };
    let lead = format!("{}{}", box_g.top_left, box_g.horizontal.repeat(2));
    let lead_w = display_width(&lead);
    let right_w = display_width(box_g.top_right);
    let title_clipped = clip_to_cols(&title, width.saturating_sub(lead_w + right_w));
    let fill_top = width.saturating_sub(lead_w + display_width(&title_clipped) + right_w);
    let mut rows = vec![Line::from(vec![
        Span::styled(lead, border_style),
        Span::styled(title_clipped, title_style),
        Span::styled(
            format!("{}{}", box_g.horizontal.repeat(fill_top), box_g.top_right),
            border_style,
        ),
    ])];

    rows.extend(body_rows.into_iter().take(body_budget));

    if max_height >= 5 {
        rows.push(Line::from(Span::styled(
            format!(
                "{}{}{}",
                box_g.tee_right,
                box_g.horizontal.repeat(width.saturating_sub(2)),
                box_g.tee_left
            ),
            border_style,
        )));
    }
    if max_height >= 4 {
        rows.push(boxed_row(hint, dim_style));
    }
    if max_height >= 3 {
        rows.push(Line::from(Span::styled(
            format!(
                "{}{}{}",
                box_g.bottom_left,
                box_g.horizontal.repeat(width.saturating_sub(2)),
                box_g.bottom_right
            ),
            border_style,
        )));
    }
    rows.truncate(max_height);
    rows
}
