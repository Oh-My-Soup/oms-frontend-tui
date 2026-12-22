//! The progress row in the dock while a turn runs.

use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};
use unicode_width::UnicodeWidthStr;

use crate::{app::TuiAppState, theme::OmsTheme};

/// Render the dock `Working…` shimmer row + right-docked `⚡ XX.X tok/s` trailer (`styles/dock/working.ts`).
pub(super) fn render_dock_working_row(
    theme: &OmsTheme,
    state: &TuiAppState,
    width: usize,
) -> Vec<Line<'static>> {
    let sym = theme.symbols();
    let term_bg = theme.terminal_bg.to_ratatui();
    let muted_style = Style::default().fg(theme.muted.to_ratatui()).bg(term_bg);
    let low_style = Style::default().fg(theme.dim.to_ratatui()).bg(term_bg);
    let mid_style = Style::default().fg(theme.accent.to_ratatui()).bg(term_bg);
    let high_style = mid_style.add_modifier(Modifier::BOLD);

    let lead = if state.run_cancelled_by_esc().is_some() {
        format!("  {} esc to cancel  ", sym.esc)
    } else {
        format!("  {} esc ", sym.esc)
    };
    let mut used = UnicodeWidthStr::width(lead.as_str());
    let mut spans = vec![Span::styled(lead, muted_style)];

    let label = "Working…";
    let chars: Vec<char> = label.chars().collect();
    let wave_center = ((state.chrome.now_ms / 90) as usize) % chars.len().max(1);

    for (idx, ch) in chars.into_iter().enumerate() {
        let dist = idx.abs_diff(wave_center);
        let tier_style = match dist {
            0 => high_style,
            1 => mid_style,
            _ => low_style,
        };
        let glyph = ch.to_string();
        used += UnicodeWidthStr::width(glyph.as_str());
        spans.push(Span::styled(glyph, tier_style));
    }

    if let Some(rate) = state.chrome.tok_per_sec.filter(|&speed| speed > 0.0) {
        let rate_str = format!(" {rate:.1} tok/s");
        let trailer_w =
            UnicodeWidthStr::width(sym.throughput) + UnicodeWidthStr::width(rate_str.as_str());
        if width >= used + trailer_w + 2 {
            let gap = width - used - trailer_w;
            spans.push(Span::styled(" ".repeat(gap), muted_style));
            spans.push(Span::styled(sym.throughput.to_owned(), mid_style));
            let share = (rate.min(200.0) / 200.0).sqrt();
            let rate_rgb = theme.dim.mix(theme.accent, share);
            spans.push(Span::styled(
                rate_str,
                Style::default().fg(rate_rgb.to_ratatui()).bg(term_bg),
            ));
        }
    }

    vec![Line::from(""), Line::from(spans)]
}
