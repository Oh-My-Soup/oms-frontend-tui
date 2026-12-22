//! Coloring and wrapping of fenced code.

use ratatui::{
    style::Style,
    text::{Line, Span},
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::theme::OmsTheme;

pub(super) fn highlight_code_lines(
    theme: &OmsTheme,
    line: &str,
    lang: &str,
    inset: &str,
    width: usize,
) -> Vec<Line<'static>> {
    let term_bg = theme.terminal_bg.to_ratatui();
    let gutter_style = Style::default()
        .fg(theme.md_code_block_border.to_ratatui())
        .bg(term_bg);
    let comment_style = Style::default()
        .fg(theme.syntax_comment.to_ratatui())
        .bg(term_bg);
    let kw_style = Style::default()
        .fg(theme.syntax_keyword.to_ratatui())
        .bg(term_bg);
    let str_style = Style::default()
        .fg(theme.syntax_string.to_ratatui())
        .bg(term_bg);
    let code_style = Style::default()
        .fg(theme.md_code_block.to_ratatui())
        .bg(term_bg);

    let border_v = theme.symbols().box_round.vertical;
    let gutter_text = format!("{inset}{border_v} ");
    let gutter_w = UnicodeWidthStr::width(gutter_text.as_str());
    let code_budget = width.saturating_sub(gutter_w).max(1);
    let gutter_span = Span::styled(gutter_text, gutter_style);

    let mut code_spans: Vec<(String, Style)> = Vec::new();
    let trimmed = line.trim_start();
    let is_hash_comment = matches!(
        lang.to_ascii_lowercase().as_str(),
        "py" | "python" | "sh" | "bash" | "zsh" | "shell" | "toml" | "yaml"
    ) && trimmed.starts_with('#');

    if trimmed.starts_with("//") || is_hash_comment {
        code_spans.push((line.to_owned(), comment_style));
    } else {
        const KEYWORDS: &[&str] = &[
            "fn",
            "let",
            "mut",
            "pub",
            "struct",
            "enum",
            "impl",
            "trait",
            "use",
            "mod",
            "match",
            "if",
            "else",
            "for",
            "while",
            "loop",
            "return",
            "async",
            "await",
            "const",
            "static",
            "type",
            "where",
            "function",
            "export",
            "import",
            "from",
            "class",
            "interface",
            "def",
        ];

        let chars: Vec<char> = line.chars().collect();
        let mut i = 0usize;
        while let Some(&ch) = chars.get(i) {
            if ch == '"' || ch == '\'' {
                let quote = ch;
                let mut lit = String::from(quote);
                i += 1;
                while let Some(&next) = chars.get(i) {
                    lit.push(next);
                    i += 1;
                    if let Some(&escaped) = chars.get(i).filter(|_| next == '\\') {
                        lit.push(escaped);
                        i += 1;
                        continue;
                    }
                    if next == quote {
                        break;
                    }
                }
                code_spans.push((lit, str_style));
            } else if ch.is_ascii_alphabetic() || ch == '_' {
                let mut ident = String::new();
                while let Some(&next) = chars
                    .get(i)
                    .filter(|candidate| candidate.is_ascii_alphanumeric() || **candidate == '_')
                {
                    ident.push(next);
                    i += 1;
                }
                if KEYWORDS.contains(&ident.as_str()) {
                    code_spans.push((ident, kw_style));
                } else {
                    code_spans.push((ident, code_style));
                }
            } else if ch == '/' && chars.get(i + 1) == Some(&'/') {
                let rest: String = chars.iter().skip(i).collect();
                code_spans.push((rest, comment_style));
                break;
            } else {
                let mut punct = String::new();
                while let Some(&next) = chars.get(i) {
                    let starts_token = next == '"'
                        || next == '\''
                        || next.is_ascii_alphabetic()
                        || next == '_'
                        || (next == '/' && chars.get(i + 1) == Some(&'/'));
                    if starts_token {
                        break;
                    }
                    punct.push(next);
                    i += 1;
                }
                code_spans.push((punct, code_style));
            }
        }
    }

    if code_spans.is_empty() {
        return vec![Line::from(vec![gutter_span])];
    }

    let mut out_lines: Vec<Line<'static>> = Vec::new();
    let mut cur_spans: Vec<Span<'static>> = vec![gutter_span.clone()];
    let mut cur_w = 0usize;

    for (seg, style) in code_spans {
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
