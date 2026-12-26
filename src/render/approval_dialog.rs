//! The trusted approval dialog in the dock (`R16`).

use oms_contracts::wide_authority_notice;
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};
use unicode_width::UnicodeWidthStr;

use crate::{
    app::{ApprovalModalSelection, ApprovalModalState, TuiAppState},
    text_layout::{clip_to_cols, display_width, wrap_plain_text},
    theme::OmsTheme,
    tsp::{sanitize_approval_single_line, sanitize_approval_text},
};

/// The keys that the dialog names, by the room that it has.
struct KeyHints {
    full: &'static str,
    compact: &'static str,
    short: &'static str,
    tiny: &'static str,
}

const LETTER_HINTS: KeyHints = KeyHints {
    full: "↑/↓ choose · enter select · y approve · esc deny",
    compact: "y approve · s scope · esc deny",
    short: "y/s/esc",
    tiny: "y/n?",
};

/// While there is a draft, letters approve nothing: somebody may still be typing.
const DRAFT_HINTS: KeyHints = KeyHints {
    full: "↑/↓ choose · enter select · esc deny",
    compact: "enter select · esc deny",
    short: "enter/esc",
    tiny: "⏎/n?",
};

/// Render the dock `ApprovalDialog` rounded card (`styles/panels/approval-dialog.ts` + `common.ts`).
///
/// Always renders a visible, actionable approval prompt even on ultra-small terminals (e.g. `4×4`)
/// so active `R16` approval keybindings are never hidden from the operator. Request text that does
/// not fit is replaced by a count of the hidden lines, and `Page Up` / `Page Down` scroll it.
pub(super) fn render_dock_approval_dialog(
    theme: &OmsTheme,
    state: &TuiAppState,
    width: usize,
    max_height: usize,
) -> Vec<Line<'static>> {
    let Some(modal) = &state.approval_modal else {
        return Vec::new();
    };
    if width == 0 || max_height == 0 {
        return Vec::new();
    }

    let sym = theme.symbols();
    let box_g = sym.box_round;
    let term_bg = theme.terminal_bg.to_ratatui();
    let border_style = Style::default().fg(theme.border.to_ratatui()).bg(term_bg);
    let title_style = Style::default()
        .fg(theme.accent.to_ratatui())
        .bg(term_bg)
        .add_modifier(Modifier::BOLD);
    let accent_style = Style::default().fg(theme.accent.to_ratatui()).bg(term_bg);
    let cap_style = Style::default()
        .fg(theme.border_accent.to_ratatui())
        .bg(term_bg);
    let muted_style = Style::default().fg(theme.muted.to_ratatui()).bg(term_bg);
    let text_style = Style::default().fg(theme.text.to_ratatui()).bg(term_bg);
    let dim_style = Style::default().fg(theme.dim.to_ratatui()).bg(term_bg);
    let deny_style = Style::default()
        .fg(theme.error.to_ratatui())
        .bg(term_bg)
        .add_modifier(Modifier::BOLD);
    let hidden_style = Style::default().fg(theme.warning.to_ratatui()).bg(term_bg);

    let hints = if state.composer.is_empty() {
        &LETTER_HINTS
    } else {
        &DRAFT_HINTS
    };
    let req = &modal.request;
    let clean_tool = sanitize_approval_single_line(&req.binding.tool_id);
    let clean_id = sanitize_approval_single_line(&req.approval_id);
    // Part of the title, because the text scrolls and the capabilities row is cut.
    let notice = wide_authority_notice(&req.requested_capabilities);
    let header_style = if notice.is_some() {
        deny_style
    } else {
        title_style
    };

    // Ultra-narrow fallback (`width < 12`, e.g. `4×4` terminal)
    if width < 12 {
        let text = approval_text_rows(&req.summary, width);
        let body = max_height.saturating_sub(3);
        let overflow = text.len() > body;
        let visible = body.saturating_sub(usize::from(overflow));
        let hidden = text.len().saturating_sub(visible);

        let mut compact = Vec::new();
        let name = notice.unwrap_or("APPR");
        let header = if body == 0 {
            format!("{name} +{hidden}")
        } else {
            format!("{name} {clean_tool}")
        };
        compact.push(Line::from(Span::styled(
            clip_to_cols(&header, width),
            header_style,
        )));
        compact.extend(
            visible_approval_rows(state, modal, &text, visible)
                .map(|row| Line::from(Span::styled(clip_to_cols(row, width), text_style))),
        );
        if overflow && body > 0 {
            // A clipped number would be wrong, so fall back to a shorter label instead.
            let label = [format!("+{hidden} pgdn"), format!("+{hidden}")]
                .into_iter()
                .find(|label| UnicodeWidthStr::width(label.as_str()) <= width)
                .unwrap_or_else(|| "+…".to_owned());
            compact.push(Line::from(Span::styled(
                clip_to_cols(&label, width),
                hidden_style,
            )));
        }
        if max_height >= 3 {
            let (sel_txt, sel_style) = match modal.selected {
                ApprovalModalSelection::ApproveOnce => (">YES", title_style),
                ApprovalModalSelection::ApproveForScope => (">SES", title_style),
                ApprovalModalSelection::Deny => (">NO", deny_style),
            };
            compact.push(Line::from(Span::styled(
                clip_to_cols(sel_txt, width),
                sel_style,
            )));
        }
        if max_height >= 2 {
            compact.push(Line::from(Span::styled(
                clip_to_cols(hints.tiny, width),
                dim_style,
            )));
        }
        return compact;
    }

    let inner = width.saturating_sub(4).max(1);
    let text = approval_text_rows(&req.summary, inner);

    // The full dialog has nine rows around the text. When that leaves only a few rows for text
    // that does not fit, the compact dialog shows more of it.
    let full_text_rows = max_height.saturating_sub(9);
    let show_full = max_height >= 10 && (text.len() <= full_text_rows || full_text_rows >= 5);

    // Top border: `╭─── 🛡 Approve <tool_id> (<approval_id>) ──────╮`
    let lead = format!("{}{}", box_g.top_left, box_g.horizontal.repeat(3));
    let lead_w = UnicodeWidthStr::width(lead.as_str());
    let right_w = UnicodeWidthStr::width(box_g.top_right);
    let notice_part = notice.map_or_else(String::new, |notice| format!("{notice} · "));
    let title_raw = if max_height <= 2 {
        // No room for the text itself.
        format!(
            " {} {notice_part}{} · Approve {} ",
            sym.shield,
            hidden_lines_label(text.len()),
            clean_tool
        )
    } else {
        format!(
            " {} {notice_part}Approve {} ({}) ",
            sym.shield, clean_tool, clean_id
        )
    };
    let title_clipped = clip_to_cols(&title_raw, width.saturating_sub(lead_w + right_w));
    let title_w = display_width(&title_clipped);
    let fill_top = width.saturating_sub(lead_w + title_w + right_w);

    let top_row = Line::from(vec![
        Span::styled(lead, border_style),
        Span::styled(title_clipped, header_style),
        Span::styled(
            format!("{}{}", box_g.horizontal.repeat(fill_top), box_g.top_right),
            border_style,
        ),
    ]);

    let boxed_row = |content: &str, style: Style| -> Line<'static> {
        let clipped = clip_to_cols(content, inner);
        let cw = display_width(&clipped);
        let pad = " ".repeat(inner.saturating_sub(cw));
        Line::from(vec![
            Span::styled(format!("{} ", box_g.vertical), border_style),
            Span::styled(format!("{clipped}{pad}"), style),
            Span::styled(format!(" {}", box_g.vertical), border_style),
        ])
    };

    let scroll_row = |hidden: usize| -> Line<'static> {
        boxed_row(
            &format!("{} · pgup/pgdn scroll", hidden_lines_label(hidden)),
            hidden_style,
        )
    };

    // Height-constrained compact fallback
    if !show_full {
        let body = match max_height {
            0..=2 => 0,
            3 => 1,
            more => more - 3,
        };
        let overflow = text.len() > body;
        // With a single text row, the hidden line count goes into the key hint row instead.
        let own_scroll_row = overflow && body > 1;
        let visible = body - usize::from(own_scroll_row);
        let hidden = text.len().saturating_sub(visible);

        let mut rows = Vec::with_capacity(max_height);
        // Three rows fit the text, the choice and the keys, but not the title.
        if max_height != 3 {
            rows.push(top_row);
        }
        rows.extend(
            visible_approval_rows(state, modal, &text, visible)
                .map(|row| boxed_row(row, accent_style)),
        );
        if own_scroll_row {
            rows.push(scroll_row(hidden));
        }
        if max_height >= 2 {
            let (sel_label, sel_style) = match modal.selected {
                ApprovalModalSelection::ApproveOnce => ("Allow once", title_style),
                ApprovalModalSelection::ApproveForScope => ("Allow for session", title_style),
                ApprovalModalSelection::Deny => ("Deny", deny_style),
            };
            let untitled_notice = if max_height == 3 {
                notice_part.as_str()
            } else {
                ""
            };
            rows.push(boxed_row(
                &format!("{} {untitled_notice}{sel_label}", sym.nav_cursor),
                sel_style,
            ));
        }
        if max_height >= 3 {
            rows.push(if overflow && !own_scroll_row {
                boxed_row(
                    &format!("{hidden} hidden · pgup/pgdn · {}", hints.short),
                    hidden_style,
                )
            } else {
                boxed_row(hints.compact, dim_style)
            });
        }
        return rows;
    }

    let mut rows = vec![top_row];

    // Accented summary & binding details
    let overflow = text.len() > full_text_rows;
    let visible = full_text_rows - usize::from(overflow);
    rows.extend(
        visible_approval_rows(state, modal, &text, visible).map(|row| boxed_row(row, accent_style)),
    );
    if overflow {
        rows.push(scroll_row(text.len() - visible));
    }

    let caps_summary = if req.requested_capabilities.is_empty() {
        "none".to_owned()
    } else {
        req.requested_capabilities
            .iter()
            .map(|capability| sanitize_approval_single_line(&format!("{capability:?}")))
            .collect::<Vec<_>>()
            .join(", ")
    };
    rows.push(boxed_row(
        &format!("Capabilities: {caps_summary}"),
        cap_style,
    ));
    rows.push(boxed_row(
        &format!(
            "Severity: {:?} · Lease: {} · Policy: {} · Cap: {}",
            req.severity,
            req.binding.lease_epoch.as_u64(),
            req.binding.policy_epoch.as_u64(),
            req.binding.capability_epoch.as_u64()
        ),
        muted_style,
    ));

    // Cursor choice rows (`❯ Allow once` / `  Allow for session` / `  Deny`)
    let choices = [
        (ApprovalModalSelection::ApproveOnce, "Allow once", false),
        (
            ApprovalModalSelection::ApproveForScope,
            "Allow for session",
            false,
        ),
        (ApprovalModalSelection::Deny, "Deny", true),
    ];
    for (choice_id, label, is_deny) in choices {
        if modal.selected == choice_id {
            let tone = if is_deny { deny_style } else { title_style };
            rows.push(boxed_row(&format!("{} {label}", sym.nav_cursor), tone));
        } else {
            rows.push(boxed_row(&format!("  {label}"), text_style));
        }
    }

    // Divider `├───────┤` (`approval-dialog.ts` line 104)
    rows.push(Line::from(Span::styled(
        format!(
            "{}{}{}",
            box_g.tee_right,
            box_g.horizontal.repeat(width.saturating_sub(2)),
            box_g.tee_left
        ),
        border_style,
    )));

    // Key hints footer
    rows.push(boxed_row(hints.full, dim_style));

    // Bottom border `╰───────╯`
    rows.push(Line::from(Span::styled(
        format!(
            "{}{}{}",
            box_g.bottom_left,
            box_g.horizontal.repeat(width.saturating_sub(2)),
            box_g.bottom_right
        ),
        border_style,
    )));

    rows
}

/// Split approval request text into display rows, wrapping each line at `max_cols`.
///
/// Wrapped rows are indented, because a row that starts in the first column would look like
/// another argument.
pub(super) fn approval_text_rows(text: &str, max_cols: usize) -> Vec<String> {
    const INDENT: &str = "    ";
    let clean = sanitize_approval_text(text).replace('\t', INDENT);
    let mut rows = Vec::new();
    for line in clean.lines() {
        let full_width = wrap_plain_text(line, max_cols);
        if full_width.len() == 1 || max_cols < 3 * INDENT.len() {
            rows.extend(full_width);
            continue;
        }
        let indented = wrap_plain_text(line, max_cols - INDENT.len());
        rows.extend(indented.into_iter().enumerate().map(|(index, row)| {
            if index == 0 {
                row
            } else {
                format!("{INDENT}{row}")
            }
        }));
    }
    rows
}

/// Select the approval text rows to draw in `visible` rows, and record the layout for scrolling.
pub(super) fn visible_approval_rows<'a>(
    state: &TuiAppState,
    modal: &ApprovalModalState,
    text: &'a [String],
    visible: usize,
) -> impl Iterator<Item = &'a str> {
    let max_scroll = if visible == 0 {
        0
    } else {
        text.len().saturating_sub(visible)
    };
    state.record_approval_layout(max_scroll, visible);
    text.iter()
        .skip(modal.scroll.min(max_scroll))
        .take(visible)
        .map(String::as_str)
}

pub(super) fn hidden_lines_label(hidden: usize) -> String {
    let noun = if hidden == 1 { "line" } else { "lines" };
    format!("{hidden} {noun} hidden")
}
