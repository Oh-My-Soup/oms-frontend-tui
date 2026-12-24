//! Renderers for the interactive PTY console overlay (`P0-25`) and the pasted-secret guard prompt (`P0-24`).

use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

use super::panel::PanelRows;
use crate::{
    overlay::{PtyConsoleOverlay, SecretPasteChoice, SecretPasteOverlay},
    text_layout::{clip_to_cols, display_width},
    theme::{OmsTheme, SymbolPreset},
};

/// Render the interactive PTY console overlay (`oms-tool-shell` `pty: true`).
pub(super) fn render_pty_console(
    theme: &OmsTheme,
    pty: &PtyConsoleOverlay,
    width: usize,
    max_height: usize,
) -> PanelRows {
    if width < 8 || max_height == 0 {
        return PanelRows {
            lines: Vec::new(),
            cursor: None,
        };
    }

    let sym = theme.symbols();
    let box_g = sym.box_round;
    let term_bg = theme.terminal_bg.to_ratatui();
    let border_style = Style::default()
        .fg(theme.bash_mode.to_ratatui())
        .bg(term_bg);
    let title_style = Style::default()
        .fg(theme.accent.to_ratatui())
        .bg(term_bg)
        .add_modifier(Modifier::BOLD);
    let text_style = Style::default().fg(theme.text.to_ratatui()).bg(term_bg);
    let dim_style = Style::default().fg(theme.dim.to_ratatui()).bg(term_bg);

    if pty.is_minimized() {
        let status = pty
            .exited()
            .map_or_else(|| "running".to_owned(), |code| format!("exit {code}"));
        let banner = format!(
            "  [PTY: {} ({status}) · press F12/Alt+B to restore]",
            pty.title()
        );
        return PanelRows {
            lines: vec![Line::from(Span::styled(
                clip_to_cols(&banner, width),
                title_style,
            ))],
            cursor: None,
        };
    }

    let inner = width.saturating_sub(4).max(1);
    let (cols, rows_n) = pty.size();
    let state_label = pty
        .exited()
        .map_or_else(|| "live".to_owned(), |code| format!("exited {code}"));
    let title = format!(" PTY {} [{cols}x{rows_n} · {state_label}] ", pty.title());
    let lead = format!("{}{}", box_g.top_left, box_g.horizontal.repeat(2));
    let title_clipped = clip_to_cols(&title, width.saturating_sub(display_width(&lead) + 1));
    let fill_top = width.saturating_sub(display_width(&lead) + display_width(&title_clipped) + 1);

    let mut lines = vec![Line::from(vec![
        Span::styled(lead, border_style),
        Span::styled(title_clipped, title_style),
        Span::styled(
            format!("{}{}", box_g.horizontal.repeat(fill_top), box_g.top_right),
            border_style,
        ),
    ])];

    let body_budget = max_height.saturating_sub(4).max(1);
    let total = pty.lines().len();
    let end = total.saturating_sub(pty.scroll_offset());
    let start = end.saturating_sub(body_budget);
    for idx in start..end {
        let raw = pty.lines().get(idx).map_or("", String::as_str);
        let clipped = clip_to_cols(raw, inner);
        let pad = " ".repeat(inner.saturating_sub(display_width(&clipped)));
        lines.push(Line::from(vec![
            Span::styled(format!("{} ", box_g.vertical), border_style),
            Span::styled(format!("{clipped}{pad}"), text_style),
            Span::styled(format!(" {}", box_g.vertical), border_style),
        ]));
    }

    if max_height >= 3 {
        let hint = "keys pass directly to PTY · pgup/pgdn scroll · f12/alt+b minimize · esc close";
        let clipped = clip_to_cols(hint, inner);
        let pad = " ".repeat(inner.saturating_sub(display_width(&clipped)));
        lines.push(Line::from(vec![
            Span::styled(format!("{} ", box_g.vertical), border_style),
            Span::styled(format!("{clipped}{pad}"), dim_style),
            Span::styled(format!(" {}", box_g.vertical), border_style),
        ]));
    }
    if max_height >= 4 {
        lines.push(Line::from(Span::styled(
            format!(
                "{}{}{}",
                box_g.bottom_left,
                box_g.horizontal.repeat(width.saturating_sub(2)),
                box_g.bottom_right
            ),
            border_style,
        )));
    }
    lines.truncate(max_height);
    PanelRows {
        lines,
        cursor: None,
    }
}

/// Render the pasted-secret confirmation prompt (`CS-54`: NEVER renders raw secret bytes).
pub(super) fn render_secret_paste_prompt(
    theme: &OmsTheme,
    prompt: &SecretPasteOverlay,
    width: usize,
    max_height: usize,
) -> PanelRows {
    if width < 8 || max_height == 0 {
        return PanelRows {
            lines: Vec::new(),
            cursor: None,
        };
    }

    let sym = theme.symbols();
    let box_g = sym.box_round;
    let term_bg = theme.terminal_bg.to_ratatui();
    let warn_style = Style::default()
        .fg(theme.warning.to_ratatui())
        .bg(term_bg)
        .add_modifier(Modifier::BOLD);
    let border_style = Style::default().fg(theme.warning.to_ratatui()).bg(term_bg);
    let text_style = Style::default().fg(theme.text.to_ratatui()).bg(term_bg);
    let sel_style = Style::default()
        .fg(theme.accent.to_ratatui())
        .bg(theme.selected_bg.to_ratatui())
        .add_modifier(Modifier::BOLD);
    let dim_style = Style::default().fg(theme.dim.to_ratatui()).bg(term_bg);
    let is_ascii = theme.symbol_preset == SymbolPreset::Ascii;

    let inner = width.saturating_sub(4).max(1);
    let boxed = |text: &str, st: Style| -> Line<'static> {
        let clipped = clip_to_cols(text, inner);
        let pad = " ".repeat(inner.saturating_sub(display_width(&clipped)));
        Line::from(vec![
            Span::styled(format!("{} ", box_g.vertical), border_style),
            Span::styled(format!("{clipped}{pad}"), st),
            Span::styled(format!(" {}", box_g.vertical), border_style),
        ])
    };

    let title = if is_ascii {
        " [!] Potential secret detected in paste "
    } else {
        " ⚠ Potential secret detected in paste "
    };
    let lead = format!("{}{}", box_g.top_left, box_g.horizontal.repeat(2));
    let title_clipped = clip_to_cols(title, width.saturating_sub(display_width(&lead) + 1));
    let fill = width.saturating_sub(display_width(&lead) + display_width(&title_clipped) + 1);
    let mut lines = vec![Line::from(vec![
        Span::styled(lead, border_style),
        Span::styled(title_clipped, warn_style),
        Span::styled(
            format!("{}{}", box_g.horizontal.repeat(fill), box_g.top_right),
            border_style,
        ),
    ])];

    let kinds = prompt.pending().detected_kinds().join(", ");
    lines.push(boxed(
        &format!(
            "Detected: {kinds} ({} bytes, value hidden)",
            prompt.pending().byte_len()
        ),
        text_style,
    ));

    for (idx, choice) in SecretPasteChoice::ALL.into_iter().enumerate() {
        let is_sel = idx == prompt.selected_index();
        let marker = if is_sel { sym.nav_cursor } else { " " };
        lines.push(boxed(
            &format!("{marker} {}", choice.label()),
            if is_sel { sel_style } else { text_style },
        ));
    }

    lines.push(boxed("↑/↓ choose · enter confirm · esc discard", dim_style));
    lines.push(Line::from(Span::styled(
        format!(
            "{}{}{}",
            box_g.bottom_left,
            box_g.horizontal.repeat(width.saturating_sub(2)),
            box_g.bottom_right
        ),
        border_style,
    )));
    lines.truncate(max_height);
    PanelRows {
        lines,
        cursor: None,
    }
}
