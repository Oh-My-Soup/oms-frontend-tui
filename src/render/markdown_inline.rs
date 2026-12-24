//! Rich inline Markdown parser (`code`, `**bold**`, `*italic*`, `~~strike~~`, `[link](url)`,
//! inline `$math$`) and safe OSC 8 hyperlink codec (`P0-26`).

use ratatui::{
    style::{Modifier, Style},
    text::Span,
};

use super::markdown_math::format_latex_math;
use crate::theme::OmsTheme;

const OSC8_PREFIX: &str = "\x1b]8;";
const OSC_ST: &str = "\x1b\\";

/// Encode `text` as an ST-terminated OSC 8 terminal hyperlink (`ESC ] 8 ; id=<id> ; <uri> ESC \`).
///
/// Rejects URIs or IDs containing unsafe C0/C1 control bytes fail-closed by returning plain `text`.
pub fn encode_osc8_hyperlink(text: &str, uri: &str, id: Option<&str>) -> String {
    if text.contains(OSC8_PREFIX) || has_unsafe_osc_bytes(uri) {
        return text.to_owned();
    }
    if let Some(link_id) = id {
        if has_unsafe_osc_bytes(link_id) || link_id.contains(':') || link_id.contains(';') {
            return text.to_owned();
        }
    }
    let params = id.map_or_else(String::new, |link_id| format!("id={link_id}"));
    format!("{OSC8_PREFIX}{params};{uri}{OSC_ST}{text}{OSC8_PREFIX};{OSC_ST}")
}

/// Strip all OSC 8 hyperlink markers from `text`, keeping the visible linked text intact.
pub fn strip_osc8_hyperlinks(text: &str) -> String {
    if !text.contains(OSC8_PREFIX) {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(OSC8_PREFIX) {
        if let Some(before) = rest.get(..start) {
            out.push_str(before);
        }
        let after = rest.get(start + OSC8_PREFIX.len()..).unwrap_or("");
        if let Some(st_pos) = after.find(OSC_ST) {
            rest = after.get(st_pos + OSC_ST.len()..).unwrap_or("");
        } else if let Some(bel_pos) = after.find('\x07') {
            rest = after.get(bel_pos + 1..).unwrap_or("");
        } else {
            return out;
        }
    }
    out.push_str(rest);
    out
}

fn has_unsafe_osc_bytes(text: &str) -> bool {
    text.chars().any(|ch| {
        let code = ch as u32;
        code < 0x20 || code == 0x7f || (0x80..=0x9f).contains(&code)
    })
}

/// Counter tracking inline link indices (`[1]`, `[2]`, …) when `Alt+O` link hints are active.
#[derive(Debug, Default)]
pub(super) struct InlineLinkContext {
    pub(super) show_hints: bool,
    next_index: usize,
}

impl InlineLinkContext {
    pub(super) const fn new(show_hints: bool) -> Self {
        Self {
            show_hints,
            next_index: 0,
        }
    }

    fn next_hint(&mut self) -> usize {
        self.next_index = self.next_index.saturating_add(1);
        self.next_index
    }
}

/// Parse inline Markdown formatting into themed ratatui spans.
pub(super) fn parse_inline_markdown_spans(
    theme: &OmsTheme,
    line: &str,
    links: &mut InlineLinkContext,
) -> Vec<Span<'static>> {
    let term_bg = theme.terminal_bg.to_ratatui();
    let base_style = Style::default().fg(theme.text.to_ratatui()).bg(term_bg);
    let code_style = Style::default().fg(theme.md_code.to_ratatui()).bg(term_bg);
    let bold_style = base_style.add_modifier(Modifier::BOLD);
    let italic_style = base_style.add_modifier(Modifier::ITALIC);
    let strike_style = Style::default()
        .fg(theme.muted.to_ratatui())
        .bg(term_bg)
        .add_modifier(Modifier::CROSSED_OUT);
    let link_style = Style::default()
        .fg(theme.md_link.to_ratatui())
        .bg(term_bg)
        .add_modifier(Modifier::UNDERLINED);
    let link_url_style = Style::default()
        .fg(theme.md_link_url.to_ratatui())
        .bg(term_bg);
    let hint_style = Style::default()
        .fg(theme.accent.to_ratatui())
        .bg(term_bg)
        .add_modifier(Modifier::BOLD);
    let math_style = Style::default()
        .fg(theme.md_code.to_ratatui())
        .bg(term_bg)
        .add_modifier(Modifier::ITALIC);

    let mut spans = Vec::new();
    let mut plain_buf = String::new();
    let bytes = line.as_bytes();
    let mut pos = 0usize;

    let flush_plain = |buf: &mut String, out: &mut Vec<Span<'static>>| {
        if !buf.is_empty() {
            out.push(Span::styled(std::mem::take(buf), base_style));
        }
    };

    while pos < bytes.len() {
        let rest = line.get(pos..).unwrap_or("");

        // 1. Inline code `` `...` ``
        if let Some(after) = rest.strip_prefix('`') {
            if let Some(end_rel) = after.find('`') {
                flush_plain(&mut plain_buf, &mut spans);
                let inner = after.get(..end_rel).unwrap_or("");
                spans.push(Span::styled(inner.to_owned(), code_style));
                pos += 1 + end_rel + 1;
                continue;
            }
        }

        // 2. Markdown link `[label](url)`
        if rest.starts_with('[') {
            if let Some((label, url, consumed)) = parse_markdown_link(rest) {
                flush_plain(&mut plain_buf, &mut spans);
                spans.push(Span::styled(label.to_owned(), link_style));
                if links.show_hints {
                    let hint_num = links.next_hint();
                    spans.push(Span::styled(format!(" [{hint_num}]"), hint_style));
                    if !url.is_empty() && url != label {
                        spans.push(Span::styled(format!(" ({url})"), link_url_style));
                    }
                }
                pos += consumed;
                continue;
            }
        }

        // 3. Bold `**...**`
        if let Some(after) = rest.strip_prefix("**") {
            if let Some(end_rel) = after.find("**") {
                if end_rel > 0 {
                    flush_plain(&mut plain_buf, &mut spans);
                    let inner = after.get(..end_rel).unwrap_or("");
                    spans.push(Span::styled(inner.to_owned(), bold_style));
                    pos += 2 + end_rel + 2;
                    continue;
                }
            }
        }

        // 4. Strikethrough `~~...~~`
        if let Some(after) = rest.strip_prefix("~~") {
            if let Some(end_rel) = after.find("~~") {
                if end_rel > 0 {
                    flush_plain(&mut plain_buf, &mut spans);
                    let inner = after.get(..end_rel).unwrap_or("");
                    spans.push(Span::styled(inner.to_owned(), strike_style));
                    pos += 2 + end_rel + 2;
                    continue;
                }
            }
        }

        // 5. Italic `*...*` (skipping `**` and leading/trailing spaces inside `*`)
        if let Some(after) = rest
            .strip_prefix('*')
            .filter(|tail| !tail.starts_with('*') && !tail.starts_with(' '))
        {
            if let Some(end_rel) = after.find('*') {
                let inner = after.get(..end_rel).unwrap_or("");
                if !inner.is_empty() && !inner.ends_with(' ') {
                    flush_plain(&mut plain_buf, &mut spans);
                    spans.push(Span::styled(inner.to_owned(), italic_style));
                    pos += 1 + end_rel + 1;
                    continue;
                }
            }
        }

        // 6. Inline LaTeX math `$...$` (not `$$`, non-empty, no leading/trailing space, not `$10` currency)
        if let Some(after) = rest
            .strip_prefix('$')
            .filter(|tail| !tail.starts_with('$') && !tail.starts_with(' '))
        {
            if let Some(end_rel) = after.find('$') {
                let inner = after.get(..end_rel).unwrap_or("");
                let looks_like_math = !inner.is_empty()
                    && !inner.ends_with(' ')
                    && (inner.contains('\\')
                        || inner.contains('^')
                        || inner.contains('_')
                        || inner.chars().any(|ch| ch.is_ascii_alphabetic()));
                if looks_like_math {
                    flush_plain(&mut plain_buf, &mut spans);
                    spans.push(Span::styled(format_latex_math(inner), math_style));
                    pos += 1 + end_rel + 1;
                    continue;
                }
            }
        }

        // Advance one UTF-8 scalar cleanly.
        if let Some(ch) = rest.chars().next() {
            plain_buf.push(ch);
            pos += ch.len_utf8();
        } else {
            break;
        }
    }

    flush_plain(&mut plain_buf, &mut spans);
    spans
}

fn parse_markdown_link(rest: &str) -> Option<(&str, &str, usize)> {
    let after_open = rest.strip_prefix('[')?;
    let close_bracket = after_open.find("](")?;
    let label = after_open.get(..close_bracket)?;
    if label.is_empty() || label.contains('[') || label.contains(']') {
        return None;
    }
    let after_paren = after_open.get(close_bracket + 2..)?;
    let close_paren = after_paren.find(')')?;
    let url = after_paren.get(..close_paren)?;
    if url.is_empty() || has_unsafe_osc_bytes(url) {
        return None;
    }
    let consumed = 1 + close_bracket + 2 + close_paren + 1;
    Some((label, url, consumed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn osc8_hyperlink_encodes_safely_and_rejects_control_injection() {
        let link = encode_osc8_hyperlink("docs", "https://example.com", Some("k1"));
        assert_eq!(
            link,
            "\x1b]8;id=k1;https://example.com\x1b\\docs\x1b]8;;\x1b\\"
        );
        assert_eq!(strip_osc8_hyperlinks(&link), "docs");
        // Rejects control bytes in URI
        assert_eq!(
            encode_osc8_hyperlink("docs", "https://evil\x07.com", None),
            "docs"
        );
    }

    #[test]
    fn inline_markdown_parses_italic_strike_links_and_inline_math() {
        let theme = OmsTheme::dark();
        let mut ctx = InlineLinkContext::new(true);
        let spans = parse_inline_markdown_spans(
            &theme,
            "See *italic*, ~~old~~, [OMS](https://oms.dev), and $\\alpha^2$",
            &mut ctx,
        );
        let joined: String = spans.iter().map(|span| span.content.as_ref()).collect();
        assert!(joined.contains("italic"), "{joined}");
        assert!(joined.contains("old"), "{joined}");
        assert!(joined.contains("OMS [1] (https://oms.dev)"), "{joined}");
        assert!(joined.contains("α²"), "{joined}");
        assert!(
            spans
                .iter()
                .any(|span| span.style.add_modifier.contains(Modifier::ITALIC))
        );
        assert!(
            spans
                .iter()
                .any(|span| span.style.add_modifier.contains(Modifier::CROSSED_OUT))
        );
        assert!(
            spans
                .iter()
                .any(|span| span.style.add_modifier.contains(Modifier::UNDERLINED))
        );
    }
}
