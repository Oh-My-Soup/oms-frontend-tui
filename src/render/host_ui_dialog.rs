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

use crate::{
    overlay::HostUiDialogState,
    text_layout::{clip_to_cols, display_width, wrap_plain_text},
    theme::{OmsTheme, SymbolPreset},
    tsp::sanitize_terminal_text,
};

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

    let (title, hint) = match request {
        HostUiRequest::SelectOption { .. } => (
            if is_ascii {
                " [?] Question "
            } else {
                " 💬 Question "
            },
            if dialog.is_editing_note() {
                "type note · enter save note · esc cancel note"
            } else {
                "↑/↓ choose · space toggle · n note · enter submit · alt+h hide · esc dismiss"
            },
        ),
        HostUiRequest::PromptInput { .. } => (
            if is_ascii {
                " [?] Input requested "
            } else {
                " ✎ Input requested "
            },
            "type response · enter submit · alt+h hide · esc dismiss",
        ),
        HostUiRequest::Notify { title, .. } => {
            let _ = title;
            (
                if is_ascii {
                    " [i] Notification "
                } else {
                    " ℹ Notification "
                },
                "enter acknowledge · alt+h hide · esc dismiss",
            )
        }
    };

    let lead = format!("{}{}", box_g.top_left, box_g.horizontal.repeat(2));
    let lead_w = display_width(&lead);
    let right_w = display_width(box_g.top_right);
    let title_clipped = clip_to_cols(title, width.saturating_sub(lead_w + right_w));
    let fill_top = width.saturating_sub(lead_w + display_width(&title_clipped) + right_w);
    let mut rows = vec![Line::from(vec![
        Span::styled(lead, border_style),
        Span::styled(title_clipped, title_style),
        Span::styled(
            format!("{}{}", box_g.horizontal.repeat(fill_top), box_g.top_right),
            border_style,
        ),
    ])];

    let body_budget = max_height.saturating_sub(4).max(1);
    let mut body_rows = Vec::new();
    match request {
        HostUiRequest::SelectOption {
            prompt, options, ..
        } => {
            let clean_prompt = sanitize_terminal_text(prompt);
            for line in wrap_plain_text(&clean_prompt, inner) {
                body_rows.push(boxed_row(&line, text_style));
            }
            let selected = dialog
                .selected_option()
                .min(options.len().saturating_sub(1));
            for (idx, opt) in options.iter().enumerate() {
                let is_sel = idx == selected;
                let marker = if is_sel { sym.nav_cursor } else { " " };
                let check = if dialog.is_multi_select() {
                    if dialog.multi_selected().contains(&idx) {
                        if is_ascii { "[x] " } else { "☑ " }
                    } else if is_ascii {
                        "[ ] "
                    } else {
                        "☐ "
                    }
                } else {
                    ""
                };
                let clean_opt = sanitize_terminal_text(opt);
                let note_suffix = dialog
                    .option_notes()
                    .get(&idx)
                    .map_or_else(String::new, |note| format!("  [note: {note}]"));
                let line = format!("{marker} {check}{clean_opt}{note_suffix}");
                let style = if is_sel { accent_style } else { text_style };
                body_rows.push(boxed_row(&line, style));
            }
            if dialog.is_editing_note() {
                let note_line = format!("Note: {}_", dialog.input_text());
                body_rows.push(boxed_row(&note_line, title_style));
            }
        }
        HostUiRequest::PromptInput {
            prompt,
            placeholder,
            ..
        } => {
            let clean_prompt = sanitize_terminal_text(prompt);
            for line in wrap_plain_text(&clean_prompt, inner) {
                body_rows.push(boxed_row(&line, text_style));
            }
            let field = if dialog.input_text().is_empty() {
                let ph = placeholder
                    .as_deref()
                    .map_or_else(|| "type answer…".to_owned(), sanitize_terminal_text);
                boxed_row(&format!("> {ph}"), dim_style)
            } else {
                boxed_row(&format!("> {}_", dialog.input_text()), title_style)
            };
            body_rows.push(field);
        }
        HostUiRequest::Notify { title, body, .. } => {
            let clean_title = sanitize_terminal_text(title);
            let clean_body = sanitize_terminal_text(body);
            if !clean_title.is_empty() {
                body_rows.push(boxed_row(&clean_title, title_style));
            }
            for line in wrap_plain_text(&clean_body, inner) {
                body_rows.push(boxed_row(&line, text_style));
            }
        }
    }

    rows.extend(body_rows.into_iter().take(body_budget));

    if max_height >= 3 {
        rows.push(Line::from(Span::styled(
            format!(
                "{}{}{}",
                box_g.tee_right,
                box_g.horizontal.repeat(width.saturating_sub(2)),
                box_g.tee_left
            ),
            border_style,
        )));
        rows.push(boxed_row(hint, dim_style));
    }
    if max_height >= 4 {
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
