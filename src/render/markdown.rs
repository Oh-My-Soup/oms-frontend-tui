//! Block and inline Markdown of assistant messages.

use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

use super::code_highlight::highlight_code_lines;
use crate::{
    text_layout::{expand_tabs, wrap_plain_text},
    theme::OmsTheme,
};

/// Render assistant Markdown prose (`#`, `##`, `###` headings, `` `inline code` ``,
/// fenced code blocks with language badges & keyword coloring, `•` bullets, and `▏` blockquotes).
pub(super) fn render_assistant_markdown(
    theme: &OmsTheme,
    text: &str,
    width: usize,
) -> Vec<Line<'static>> {
    let sym = theme.symbols();
    let term_bg = theme.terminal_bg.to_ratatui();
    let inset = "  ";
    let inner = width.saturating_sub(4).max(1);

    let heading_style = Style::default()
        .fg(theme.md_heading.to_ratatui())
        .bg(term_bg)
        .add_modifier(Modifier::BOLD);
    let border_muted_style = Style::default()
        .fg(theme.md_code_block_border.to_ratatui())
        .bg(term_bg);
    let hr_style = Style::default().fg(theme.md_hr.to_ratatui()).bg(term_bg);
    let bullet_style = Style::default()
        .fg(theme.md_list_bullet.to_ratatui())
        .bg(term_bg);
    let quote_border_style = Style::default()
        .fg(theme.md_quote_border.to_ratatui())
        .bg(term_bg);
    let quote_text_style = Style::default()
        .fg(theme.md_quote.to_ratatui())
        .bg(term_bg)
        .add_modifier(Modifier::ITALIC);

    let mut out: Vec<Line<'static>> = Vec::new();
    let mut in_fence = false;
    let mut fence_lang = String::new();

    for raw_line in expand_tabs(text).split('\n') {
        let trimmed = raw_line.trim_start();
        if let Some(after_ticks) = trimmed.strip_prefix("```") {
            if in_fence {
                in_fence = false;
                out.push(Line::from(Span::styled(
                    format!(
                        "{inset}{}{}",
                        sym.box_round.bottom_left,
                        sym.box_round.horizontal.repeat(12)
                    ),
                    border_muted_style,
                )));
                fence_lang.clear();
            } else {
                in_fence = true;
                after_ticks.trim().clone_into(&mut fence_lang);
                let badge = if fence_lang.is_empty() {
                    format!(
                        "{}{} code",
                        sym.box_round.top_left, sym.box_round.horizontal
                    )
                } else {
                    let icon = sym.language_icon(&fence_lang, theme.symbol_preset);
                    format!(
                        "{}{} {icon} {fence_lang}",
                        sym.box_round.top_left, sym.box_round.horizontal
                    )
                };
                out.push(Line::from(Span::styled(
                    format!("{inset}{badge}"),
                    border_muted_style,
                )));
            }
            continue;
        }

        if in_fence {
            out.extend(highlight_code_lines(
                theme,
                raw_line,
                &fence_lang,
                inset,
                width,
            ));
            continue;
        }

        if trimmed == "---" || trimmed == "***" {
            out.push(Line::from(Span::styled(
                format!("{inset}{}", sym.box_round.horizontal.repeat(inner)),
                hr_style,
            )));
            continue;
        }

        if let Some(heading) = trimmed
            .strip_prefix("### ")
            .or_else(|| trimmed.strip_prefix("## "))
            .or_else(|| trimmed.strip_prefix("# "))
        {
            for part in wrap_plain_text(heading, inner) {
                out.push(Line::from(Span::styled(
                    format!("{inset}{part}"),
                    heading_style,
                )));
            }
            continue;
        }

        if let Some(quote) = trimmed
            .strip_prefix("> ")
            .or_else(|| (trimmed == ">").then_some(""))
        {
            for part in wrap_plain_text(quote, inner.saturating_sub(2).max(1)) {
                out.push(Line::from(vec![
                    Span::styled(format!("{inset}{} ", sym.quote_border), quote_border_style),
                    Span::styled(part, quote_text_style),
                ]));
            }
            continue;
        }

        if let Some(item) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            let wrapped = wrap_plain_text(item, inner.saturating_sub(2).max(1));
            for (idx, part) in wrapped.into_iter().enumerate() {
                let mut row_spans = Vec::new();
                if idx == 0 {
                    row_spans.push(Span::styled(
                        format!("{inset}{} ", sym.bullet),
                        bullet_style,
                    ));
                } else {
                    row_spans.push(Span::raw(format!("{inset}  ")));
                }
                row_spans.extend(parse_inline_markdown_spans(theme, &part));
                out.push(Line::from(row_spans));
            }
            continue;
        }

        if raw_line.trim().is_empty() {
            out.push(Line::from(""));
            continue;
        }

        for part in wrap_plain_text(raw_line, inner) {
            let mut row_spans = vec![Span::raw(inset.to_owned())];
            row_spans.extend(parse_inline_markdown_spans(theme, &part));
            out.push(Line::from(row_spans));
        }
    }

    out
}

fn parse_inline_markdown_spans(theme: &OmsTheme, line: &str) -> Vec<Span<'static>> {
    let term_bg = theme.terminal_bg.to_ratatui();
    let base_style = Style::default().fg(theme.text.to_ratatui()).bg(term_bg);
    let code_style = Style::default().fg(theme.md_code.to_ratatui()).bg(term_bg);
    let bold_style = base_style.add_modifier(Modifier::BOLD);

    let mut spans = Vec::new();
    let mut rest = line;

    while !rest.is_empty() {
        let tick = rest.split_once('`');
        let bold = rest.split_once("**");
        let (before, after, marker, marker_style) = match (tick, bold) {
            (Some((before, after)), bold)
                if bold.is_none_or(|(lead, _)| before.len() <= lead.len()) =>
            {
                (before, after, "`", code_style)
            }
            (_, Some((before, after))) => (before, after, "**", bold_style),
            (_, None) => {
                spans.push(Span::styled(rest.to_owned(), base_style));
                break;
            }
        };

        if !before.is_empty() {
            spans.push(Span::styled(before.to_owned(), base_style));
        }
        if let Some((inner, tail)) = after.split_once(marker) {
            spans.push(Span::styled(inner.to_owned(), marker_style));
            rest = tail;
        } else {
            let unmatched = rest.strip_prefix(before).unwrap_or(rest);
            spans.push(Span::styled(unmatched.to_owned(), base_style));
            break;
        }
    }

    spans
}
