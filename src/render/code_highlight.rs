//! Grammar-based coloring and soft-wrapping of fenced code blocks using all 7 theme syntax colors (`P0-26`).

use ratatui::{
    style::Style,
    text::{Line, Span},
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::code_grammars::{CodeLanguage, LexerState, tokenize_code_line};
use crate::theme::OmsTheme;

/// Highlight and soft-wrap one line of fenced code using `lang` and multi-line `state`.
pub(super) fn highlight_code_lines_with_state(
    theme: &OmsTheme,
    line: &str,
    lang: CodeLanguage,
    state: &mut LexerState,
    inset: &str,
    width: usize,
) -> Vec<Line<'static>> {
    let term_bg = theme.terminal_bg.to_ratatui();
    let gutter_style = Style::default()
        .fg(theme.md_code_block_border.to_ratatui())
        .bg(term_bg);

    let border_v = theme.symbols().box_round.vertical;
    let gutter_text = format!("{inset}{border_v} ");
    let gutter_w = UnicodeWidthStr::width(gutter_text.as_str());
    let code_budget = width.saturating_sub(gutter_w).max(1);
    let gutter_span = Span::styled(gutter_text, gutter_style);

    let tokens = tokenize_code_line(line, lang, state);
    if tokens.is_empty() {
        return vec![Line::from(vec![gutter_span])];
    }

    let mut out_lines: Vec<Line<'static>> = Vec::new();
    let mut cur_spans: Vec<Span<'static>> = vec![gutter_span.clone()];
    let mut cur_w = 0usize;

    for (seg, token_kind) in tokens {
        let style = token_kind.style(theme);
        let mut buf = String::new();
        for grapheme in seg.graphemes(true) {
            let gw = UnicodeWidthStr::width(grapheme);
            if cur_w + gw > code_budget && cur_w > 0 {
                if !buf.is_empty() {
                    cur_spans.push(Span::styled(std::mem::take(&mut buf), style));
                }
                out_lines.push(Line::from(cur_spans));
                cur_spans = vec![gutter_span.clone()];
                cur_w = 0;
            }
            buf.push_str(grapheme);
            cur_w += gw;
        }
        if !buf.is_empty() {
            cur_spans.push(Span::styled(buf, style));
        }
    }

    out_lines.push(Line::from(cur_spans));
    out_lines
}
