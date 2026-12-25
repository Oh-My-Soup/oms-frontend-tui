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
    overlay::HostUiDialogState,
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

/// Render the active non-security `HostUiRequest` (`SelectOption`, `PromptInput`, `Notify`)
/// in the dock region, or a compact muted notice row when hidden via `Alt+H`.
pub(super) fn render_host_ui_dialog(
    theme: &OmsTheme,
    request: &HostUiRequest,
    dialog: &HostUiDialogState,
    width: usize,
    max_height: usize,
) -> Vec<Line<'static>> {
    if width < 8 || max_height == 0 {
        return Vec::new();
    }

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
            "↑/↓ choose · enter submit · alt+h hide · esc dismiss",
        ),
        HostUiRequest::PromptInput { .. } => (
            if is_ascii {
                " [?] Input requested "
            } else {
                " ✎ Input requested "
            },
            "type response · enter submit · alt+h hide · esc dismiss",
        ),
        HostUiRequest::Notify { .. } => (
            if is_ascii {
                " [i] Notification "
            } else {
                " ℹ Notification "
            },
            "enter acknowledge · alt+h hide · esc dismiss",
        ),
    };

    let body_budget = match max_height {
        1..=4 => 1,
        height => height.saturating_sub(4),
    };

    let mut title_suffix = String::new();
    let mut body_rows = Vec::new();
    match request {
        HostUiRequest::SelectOption {
            prompt, options, ..
        } => {
            let prompt_lines = wrap_multiline_sanitized(prompt, inner);
            if options.is_empty() {
                for line in prompt_lines.into_iter().take(body_budget) {
                    body_rows.push(boxed_row(&line, text_style));
                }
            } else {
                let selected = dialog.selected_option().min(options.len() - 1);
                let min_opt_rows = options.len().min(body_budget.div_ceil(2).max(1));
                let prompt_cap = body_budget.saturating_sub(min_opt_rows);
                let prompt_shown = prompt_lines.len().min(prompt_cap);
                let prompt_truncated = prompt_lines.len() > prompt_shown;
                for (idx, line) in prompt_lines.into_iter().take(prompt_shown).enumerate() {
                    if prompt_truncated && idx + 1 == prompt_shown {
                        let ellip = if is_ascii { "..." } else { "…" };
                        let clipped =
                            clip_to_cols(&line, inner.saturating_sub(display_width(ellip)));
                        body_rows.push(boxed_row(&format!("{clipped}{ellip}"), text_style));
                    } else {
                        body_rows.push(boxed_row(&line, text_style));
                    }
                }

                let option_budget = body_budget.saturating_sub(prompt_shown).max(1);
                let win_start = if options.len() <= option_budget {
                    0
                } else {
                    selected
                        .saturating_sub(option_budget / 2)
                        .min(options.len().saturating_sub(option_budget))
                };
                let win_end = (win_start + option_budget).min(options.len());
                if win_start > 0 || win_end < options.len() {
                    title_suffix = format!("({}–{}/{}) ", win_start + 1, win_end, options.len());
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
            let prompt_truncated = prompt_lines.len() > prompt_budget;
            for (idx, line) in prompt_lines.into_iter().take(prompt_budget).enumerate() {
                if prompt_truncated && idx + 1 == prompt_budget {
                    let ellip = if is_ascii { "..." } else { "…" };
                    let clipped = clip_to_cols(&line, inner.saturating_sub(display_width(ellip)));
                    body_rows.push(boxed_row(&format!("{clipped}{ellip}"), text_style));
                } else {
                    body_rows.push(boxed_row(&line, text_style));
                }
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
            for line in wrap_multiline_sanitized(body, inner)
                .into_iter()
                .take(remaining)
            {
                body_rows.push(boxed_row(&line, text_style));
            }
        }
    }

    if max_height == 1 {
        return body_rows.into_iter().take(1).collect();
    }

    let title = if title_suffix.is_empty() {
        base_title.to_owned()
    } else {
        format!("{base_title}{title_suffix}")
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
