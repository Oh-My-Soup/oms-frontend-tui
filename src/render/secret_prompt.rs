//! Renderer for the pasted-secret confirmation prompt (`CS-54`: NEVER renders raw secret bytes).

use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

use super::panel::PanelRows;
use crate::{
    overlay::{SecretPasteChoice, SecretPasteOverlay},
    text_layout::{clip_to_cols, display_width},
    theme::{OmsTheme, SymbolPreset},
};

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
    // Without enough rows, the selected choice stays visible, because `Enter` confirms it.
    let selected_row = 2 + prompt.selected_index();
    let hidden_rows = (selected_row + 1).saturating_sub(max_height);
    lines.drain(..hidden_rows);
    lines.truncate(max_height);
    PanelRows {
        lines,
        cursor: None,
    }
}
