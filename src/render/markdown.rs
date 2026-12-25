//! Rich block and inline Markdown renderer for assistant messages:
//! H1–H6 headings, fitted GFM tables (with streaming row hold), ordered & nested lists,
//! task checkboxes, blockquotes, diff fences, grammar-highlighted code blocks across 11 languages,
//! LaTeX inline & block math, OSC 8 links + `Alt+O` link hints, and ASCII box Mermaid diagrams.

use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

use super::{
    code_grammars::{CodeLanguage, LexerState},
    code_highlight::highlight_code_lines_with_state,
    markdown_inline::{
        EntryHyperlink, InlineLinkContext, LineHyperlink, parse_inline_markdown_with_links,
    },
    markdown_math::render_latex_block,
    markdown_mermaid::render_mermaid_diagram,
    markdown_table::{parse_markdown_table, render_markdown_table},
};
use crate::{
    text_layout::{display_width, expand_tabs, wrap_plain_text},
    theme::{OmsTheme, SymbolPreset},
};

/// Options controlling assistant Markdown layout and entry-scoped OSC 8 hyperlink IDs.
#[derive(Debug, Clone, Copy)]
pub(super) struct MarkdownRenderOptions {
    pub(super) entry_index: usize,
    pub(super) completed: bool,
    pub(super) show_link_hints: bool,
}

/// Render assistant Markdown prose with explicit streaming completion, link-hints flags, and
/// transcript entry identity, returning both styled lines and entry-scoped OSC 8 hyperlinks.
pub(super) fn render_assistant_markdown_with_options(
    theme: &OmsTheme,
    text: &str,
    width: usize,
    options: MarkdownRenderOptions,
) -> (Vec<Line<'static>>, Vec<EntryHyperlink>) {
    let sym = theme.symbols();
    let is_ascii = theme.symbol_preset == SymbolPreset::Ascii;
    let term_bg = theme.terminal_bg.to_ratatui();
    let inset = "  ";
    let inner = width.saturating_sub(4).max(1);

    let heading_style = Style::default()
        .fg(theme.md_heading.to_ratatui())
        .bg(term_bg)
        .add_modifier(Modifier::BOLD);
    let sub_heading_style = Style::default()
        .fg(theme.border_accent.to_ratatui())
        .bg(term_bg)
        .add_modifier(Modifier::BOLD);
    let border_muted_style = Style::default()
        .fg(theme.md_code_block_border.to_ratatui())
        .bg(term_bg);
    let hr_style = Style::default().fg(theme.md_hr.to_ratatui()).bg(term_bg);
    let bullet_style = Style::default()
        .fg(theme.md_list_bullet.to_ratatui())
        .bg(term_bg);
    let check_done_style = Style::default().fg(theme.success.to_ratatui()).bg(term_bg);
    let quote_border_style = Style::default()
        .fg(theme.md_quote_border.to_ratatui())
        .bg(term_bg);
    let quote_text_style = Style::default()
        .fg(theme.md_quote.to_ratatui())
        .bg(term_bg)
        .add_modifier(Modifier::ITALIC);

    let expanded = expand_tabs(text);
    let raw_lines: Vec<&str> = expanded.split('\n').collect();
    let mut out: Vec<Line<'static>> = Vec::new();
    let mut entry_links: Vec<EntryHyperlink> = Vec::new();
    let mut links = InlineLinkContext::new(options.show_link_hints, options.entry_index);

    let push_links =
        |dest: &mut Vec<EntryHyperlink>, line_idx: usize, found: Vec<LineHyperlink>| {
            for link in found {
                dest.push(EntryHyperlink {
                    line_idx,
                    col: link.col,
                    label: link.label,
                    url: link.url,
                    id: link.id,
                    osc8: link.osc8,
                });
            }
        };

    let mut idx = 0usize;
    let mut in_fence = false;
    let mut fence_lang_raw = String::new();
    let mut fence_lang = CodeLanguage::Plain;
    let mut lexer_state = LexerState::default();
    let mut mermaid_buf: Vec<String> = Vec::new();
    let mut in_math_block = false;
    let mut math_buf: Vec<String> = Vec::new();

    while let Some(&raw_line) = raw_lines.get(idx) {
        let trimmed = raw_line.trim_start();

        // 1. Block LaTeX math `$$ ... $$`
        if !in_fence && trimmed.starts_with("$$") {
            let after_open = trimmed.strip_prefix("$$").unwrap_or("").trim();
            if in_math_block {
                in_math_block = false;
                out.extend(render_latex_block(theme, &math_buf, inset, width));
                math_buf.clear();
            } else if let Some(inline_body) = after_open.strip_suffix("$$") {
                if !inline_body.trim().is_empty() {
                    out.extend(render_latex_block(
                        theme,
                        &[inline_body.trim().to_owned()],
                        inset,
                        width,
                    ));
                }
            } else {
                in_math_block = true;
                if !after_open.is_empty() {
                    math_buf.push(after_open.to_owned());
                }
            }
            idx += 1;
            continue;
        }
        if in_math_block {
            math_buf.push(raw_line.to_owned());
            idx += 1;
            continue;
        }

        // 2. Code / Diff / Mermaid fences
        if let Some(after_ticks) = trimmed.strip_prefix("```") {
            if in_fence {
                if fence_lang_raw.eq_ignore_ascii_case("mermaid") {
                    out.extend(render_mermaid_diagram(theme, &mermaid_buf, inset, width));
                    mermaid_buf.clear();
                } else {
                    out.push(Line::from(Span::styled(
                        format!(
                            "{inset}{}{}",
                            sym.box_round.bottom_left,
                            sym.box_round.horizontal.repeat(12)
                        ),
                        border_muted_style,
                    )));
                }
                in_fence = false;
                fence_lang_raw.clear();
                fence_lang = CodeLanguage::Plain;
                lexer_state = LexerState::default();
            } else {
                in_fence = true;
                after_ticks.trim().clone_into(&mut fence_lang_raw);
                fence_lang = CodeLanguage::parse(&fence_lang_raw);
                lexer_state = LexerState::default();
                if !fence_lang_raw.eq_ignore_ascii_case("mermaid") {
                    let badge = if fence_lang_raw.is_empty() {
                        format!(
                            "{}{} code",
                            sym.box_round.top_left, sym.box_round.horizontal
                        )
                    } else {
                        let head_lang = fence_lang_raw
                            .split_whitespace()
                            .next()
                            .unwrap_or(&fence_lang_raw);
                        let icon = sym.language_icon(head_lang, theme.symbol_preset);
                        format!(
                            "{}{} {icon} {fence_lang_raw}",
                            sym.box_round.top_left, sym.box_round.horizontal
                        )
                    };
                    out.push(Line::from(Span::styled(
                        format!("{inset}{badge}"),
                        border_muted_style,
                    )));
                }
            }
            idx += 1;
            continue;
        }

        if in_fence {
            if fence_lang_raw.eq_ignore_ascii_case("mermaid") {
                mermaid_buf.push(raw_line.to_owned());
            } else {
                out.extend(highlight_code_lines_with_state(
                    theme,
                    raw_line,
                    fence_lang,
                    &mut lexer_state,
                    inset,
                    width,
                ));
            }
            idx += 1;
            continue;
        }

        // 3. Fitted GFM tables (with streaming row hold when `!options.completed`)
        if let Some((table, next_idx)) = parse_markdown_table(&raw_lines, idx, options.completed) {
            out.extend(render_markdown_table(theme, &table, inset, width));
            idx = next_idx;
            continue;
        }

        // 4. Horizontal rule
        if trimmed == "---" || trimmed == "***" || trimmed == "___" {
            out.push(Line::from(Span::styled(
                format!("{inset}{}", sym.box_round.horizontal.repeat(inner)),
                hr_style,
            )));
            idx += 1;
            continue;
        }

        // 5. Headings H1–H6
        if let Some((level, heading)) = parse_heading(trimmed) {
            let style = if level <= 3 {
                heading_style
            } else {
                sub_heading_style
            };
            for part in wrap_plain_text(heading, inner) {
                out.push(Line::from(Span::styled(format!("{inset}{part}"), style)));
            }
            idx += 1;
            continue;
        }

        // 6. Blockquotes (including nested `> > `)
        if let Some((quote_depth, quote_text)) = parse_blockquote(trimmed) {
            let bar_prefix = format!("{} ", sym.quote_border).repeat(quote_depth.min(4));
            let text_budget = inner.saturating_sub(display_width(&bar_prefix)).max(1);
            for part in wrap_plain_text(quote_text, text_budget) {
                out.push(Line::from(vec![
                    Span::styled(format!("{inset}{bar_prefix}"), quote_border_style),
                    Span::styled(part, quote_text_style),
                ]));
            }
            idx += 1;
            continue;
        }

        // 7. Task checkboxes (`- [ ] `, `- [x] `, `* [X] `, with nesting)
        if let Some((indent_spaces, checked, item_text)) = parse_task_item(raw_line) {
            let depth = (indent_spaces / 2).min(4);
            let pad = "  ".repeat(depth);
            let glyph = match (checked, is_ascii) {
                (true, true) => "[x] ",
                (true, false) => "☑ ",
                (false, true) => "[ ] ",
                (false, false) => "☐ ",
            };
            let marker_style = if checked {
                check_done_style
            } else {
                bullet_style
            };
            let item_budget = inner
                .saturating_sub(pad.len() + display_width(glyph))
                .max(1);
            for (wrap_idx, part) in wrap_plain_text(item_text, item_budget)
                .into_iter()
                .enumerate()
            {
                let prefix = if wrap_idx == 0 {
                    format!("{inset}{pad}{glyph}")
                } else {
                    format!("{inset}{pad}  ")
                };
                let prefix_cols = display_width(&prefix);
                let mut row_spans = vec![if wrap_idx == 0 {
                    Span::styled(prefix, marker_style)
                } else {
                    Span::raw(prefix)
                }];
                let (inline_spans, line_links) =
                    parse_inline_markdown_with_links(theme, &part, prefix_cols, &mut links);
                row_spans.extend(inline_spans);
                let line_idx = out.len();
                out.push(Line::from(row_spans));
                push_links(&mut entry_links, line_idx, line_links);
            }
            idx += 1;
            continue;
        }

        // 8. Unordered nested lists (`- `, `* `, `+ `)
        if let Some((indent_spaces, item_text)) = parse_unordered_item(raw_line) {
            let depth = (indent_spaces / 2).min(4);
            let pad = "  ".repeat(depth);
            let bullet = match (depth, is_ascii) {
                (0, _) => sym.bullet,
                (1, false) => "◦",
                (_, false) => "▪",
                (_, true) => "-",
            };
            let item_budget = inner.saturating_sub(pad.len() + 2).max(1);
            for (wrap_idx, part) in wrap_plain_text(item_text, item_budget)
                .into_iter()
                .enumerate()
            {
                let prefix = if wrap_idx == 0 {
                    format!("{inset}{pad}{bullet} ")
                } else {
                    format!("{inset}{pad}  ")
                };
                let prefix_cols = display_width(&prefix);
                let mut row_spans = vec![if wrap_idx == 0 {
                    Span::styled(prefix, bullet_style)
                } else {
                    Span::raw(prefix)
                }];
                let (inline_spans, line_links) =
                    parse_inline_markdown_with_links(theme, &part, prefix_cols, &mut links);
                row_spans.extend(inline_spans);
                let line_idx = out.len();
                out.push(Line::from(row_spans));
                push_links(&mut entry_links, line_idx, line_links);
            }
            idx += 1;
            continue;
        }

        // 9. Ordered nested lists (`1. `, `2) `)
        if let Some((indent_spaces, number_prefix, item_text)) = parse_ordered_item(raw_line) {
            let depth = (indent_spaces / 2).min(4);
            let pad = "  ".repeat(depth);
            let marker = format!("{number_prefix}. ");
            let cont_pad = " ".repeat(marker.len());
            let item_budget = inner.saturating_sub(pad.len() + marker.len()).max(1);
            for (wrap_idx, part) in wrap_plain_text(item_text, item_budget)
                .into_iter()
                .enumerate()
            {
                let prefix = if wrap_idx == 0 {
                    format!("{inset}{pad}{marker}")
                } else {
                    format!("{inset}{pad}{cont_pad}")
                };
                let prefix_cols = display_width(&prefix);
                let mut row_spans = vec![if wrap_idx == 0 {
                    Span::styled(prefix, bullet_style)
                } else {
                    Span::raw(prefix)
                }];
                let (inline_spans, line_links) =
                    parse_inline_markdown_with_links(theme, &part, prefix_cols, &mut links);
                row_spans.extend(inline_spans);
                let line_idx = out.len();
                out.push(Line::from(row_spans));
                push_links(&mut entry_links, line_idx, line_links);
            }
            idx += 1;
            continue;
        }

        // 10. Blank line or normal paragraph
        if raw_line.trim().is_empty() {
            out.push(Line::from(""));
            idx += 1;
            continue;
        }

        let inset_cols = display_width(inset);
        for part in wrap_plain_text(raw_line, inner) {
            let mut row_spans = vec![Span::raw(inset.to_owned())];
            let (inline_spans, line_links) =
                parse_inline_markdown_with_links(theme, &part, inset_cols, &mut links);
            row_spans.extend(inline_spans);
            let line_idx = out.len();
            out.push(Line::from(row_spans));
            push_links(&mut entry_links, line_idx, line_links);
        }
        idx += 1;
    }

    // Flush any unclosed streaming mermaid or math block gracefully.
    if in_fence && fence_lang_raw.eq_ignore_ascii_case("mermaid") && !mermaid_buf.is_empty() {
        out.extend(render_mermaid_diagram(theme, &mermaid_buf, inset, width));
    }
    if in_math_block && !math_buf.is_empty() {
        out.extend(render_latex_block(theme, &math_buf, inset, width));
    }

    (out, entry_links)
}

fn parse_heading(trimmed: &str) -> Option<(usize, &str)> {
    for (level, prefix) in [
        (6, "###### "),
        (5, "##### "),
        (4, "#### "),
        (3, "### "),
        (2, "## "),
        (1, "# "),
    ] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            return Some((level, rest));
        }
    }
    None
}

fn parse_blockquote(trimmed: &str) -> Option<(usize, &str)> {
    let mut depth = 0usize;
    let mut rest = trimmed;
    loop {
        if let Some(after) = rest.strip_prefix("> ") {
            depth += 1;
            rest = after;
        } else if rest == ">" {
            depth += 1;
            rest = "";
            break;
        } else {
            break;
        }
    }
    (depth > 0).then_some((depth, rest))
}

fn parse_task_item(raw_line: &str) -> Option<(usize, bool, &str)> {
    let trimmed = raw_line.trim_start_matches(' ');
    let indent = raw_line.len().saturating_sub(trimmed.len());
    let after_bullet = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
        .or_else(|| trimmed.strip_prefix("+ "))?;
    if let Some(rest) = after_bullet
        .strip_prefix("[x] ")
        .or_else(|| after_bullet.strip_prefix("[X] "))
    {
        return Some((indent, true, rest));
    }
    if let Some(rest) = after_bullet.strip_prefix("[ ] ") {
        return Some((indent, false, rest));
    }
    None
}

fn parse_unordered_item(raw_line: &str) -> Option<(usize, &str)> {
    let trimmed = raw_line.trim_start_matches(' ');
    let indent = raw_line.len().saturating_sub(trimmed.len());
    let rest = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
        .or_else(|| trimmed.strip_prefix("+ "))?;
    Some((indent, rest))
}

fn parse_ordered_item(raw_line: &str) -> Option<(usize, &str, &str)> {
    let trimmed = raw_line.trim_start_matches(' ');
    let indent = raw_line.len().saturating_sub(trimmed.len());
    let digit_end = trimmed.bytes().take_while(u8::is_ascii_digit).count();
    if digit_end == 0 || digit_end > 4 {
        return None;
    }
    let digits = trimmed.get(..digit_end)?;
    let after = trimmed.get(digit_end..)?;
    let rest = after
        .strip_prefix(". ")
        .or_else(|| after.strip_prefix(") "))?;
    Some((indent, digits, rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_and_tasks_use_the_whole_width() {
        let options = MarkdownRenderOptions {
            entry_index: 0,
            completed: true,
            show_link_hints: false,
        };
        // Both markers are two columns wide, next to a margin of two columns on each side.
        let text = "x".repeat(30 - 4 - 2);
        for marker in ["> ", "- [x] "] {
            let source = format!("{marker}{text}");
            let (lines, _) =
                render_assistant_markdown_with_options(&OmsTheme::dark(), &source, 30, options);
            assert_eq!(lines.len(), 1, "{marker}: {lines:?}");
        }
    }
}
