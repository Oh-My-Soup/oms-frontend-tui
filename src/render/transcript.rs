//! The transcript: welcome card, messages, thinking, tool cards and notices.

use std::sync::PoisonError;

use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

use super::{
    cache::{
        ensure_cached, fingerprint_assistant, fingerprint_notice, fingerprint_theme,
        fingerprint_tool, fingerprint_user,
    },
    markdown::{MarkdownRenderOptions, render_assistant_markdown_with_options},
    markdown_inline::EntryHyperlink,
    tool_card::{render_read_group_card, render_tool_card},
};
use crate::{
    app::{NoticeLevel, TranscriptEntry, TranscriptRenderCacheInner, TuiAppState},
    overlay::Overlay,
    status_bar::format_context_window,
    text_layout::{display_width, expand_tabs, wrap_plain_text, wrap_soft_words},
    theme::OmsTheme,
    tool_presenters::{TranscriptGroupItem, collapse_consecutive_reads},
    tsp::sanitize_terminal_text,
    welcome::{WelcomeCardSpec, render_welcome_card},
};

/// Rows of the transcript, from top to bottom.
enum Section {
    /// Rows that change with the time, optionally covering an inclusive transcript entry range.
    Fresh {
        entry_span: Option<(usize, usize)>,
        lines: Vec<Line<'static>>,
    },
    /// The cached rows of the entry with this index.
    Cached(usize),
}

impl Section {
    const fn entry_span(&self) -> Option<(usize, usize)> {
        match self {
            Self::Fresh { entry_span, .. } => *entry_span,
            Self::Cached(index) => Some((*index, *index)),
        }
    }
}

/// Lay out the transcript and take the `height` rows that are visible alongside their visible
/// viewport-relative OSC 8 hyperlinks. `state` learns how far it can scroll and where each
/// transcript entry begins.
///
/// Only visible rows are copied, because the transcript of a long session has many thousand rows
/// and this runs for every frame.
pub(super) fn render_visible_transcript(
    theme: &OmsTheme,
    state: &TuiAppState,
    width: usize,
    height: usize,
) -> (Vec<Line<'static>>, Vec<EntryHyperlink>) {
    // A panic while the cache was locked leaves entries that are missing, but none that are wrong.
    let mut guard = state
        .render_cache
        .inner
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let cache = &mut *guard;
    let has_same_rows = keep_valid_rows(theme, state, width, cache);
    let sections = lay_out_sections(theme, state, width, cache);
    let rows_of = |section: &Section| -> usize {
        match section {
            Section::Fresh { lines, .. } => lines.len(),
            Section::Cached(index) => cache
                .entries
                .get(index)
                .map_or(0, |entry| entry.lines.len()),
        }
    };

    let mut entry_starts: Vec<Option<usize>> = vec![None; state.transcript.len()];
    let mut total = 0usize;
    for section in &sections {
        let count = rows_of(section);
        if let Some((start_idx, end_idx)) = section.entry_span() {
            for entry_idx in start_idx..=end_idx {
                if let Some(slot) = entry_starts.get_mut(entry_idx) {
                    if slot.is_none() {
                        *slot = Some(total);
                    }
                }
            }
        }
        total = total.saturating_add(count);
    }
    let entry_start_rows: Vec<usize> = entry_starts
        .into_iter()
        .map(|opt| opt.unwrap_or(total))
        .collect();

    let max_scroll = total.saturating_sub(height);
    let offset = state.record_transcript_layout(max_scroll, has_same_rows, &entry_start_rows);
    let mut skip = max_scroll.saturating_sub(offset);
    let mut lines = Vec::with_capacity(height.min(total));
    let mut visible_links = Vec::new();
    for section in &sections {
        let (rows, section_links): (&[Line<'static>], &[EntryHyperlink]) = match section {
            Section::Fresh { lines: rows, .. } => (rows.as_slice(), &[]),
            Section::Cached(index) => cache
                .entries
                .get(index)
                .map_or((&[][..], &[][..]), |entry| {
                    (entry.lines.as_slice(), entry.hyperlinks.as_slice())
                }),
        };
        let row_offset = lines.len();
        let take_count = height.saturating_sub(row_offset);
        let taken = rows.len().saturating_sub(skip).min(take_count);
        if taken > 0 {
            let section_end = skip.saturating_add(taken);
            for link in section_links {
                if link.line_idx >= skip && link.line_idx < section_end {
                    visible_links.push(EntryHyperlink {
                        line_idx: row_offset.saturating_add(link.line_idx.saturating_sub(skip)),
                        col: link.col,
                        label: link.label.clone(),
                        url: link.url.clone(),
                        id: link.id.clone(),
                        osc8: link.osc8.clone(),
                    });
                }
            }
            lines.extend(rows.iter().skip(skip).take(taken).cloned());
        }
        skip = skip.saturating_sub(rows.len());
        if lines.len() == height {
            break;
        }
    }
    let active_search_query = match state.overlay() {
        Some(Overlay::TranscriptSearch(search)) if !search.active_query().is_empty() => {
            Some(search.active_query().to_owned())
        }
        _ => None,
    };
    if let Some(query) = active_search_query {
        lines = lines
            .into_iter()
            .map(|line| highlight_search_line(line, &query, theme))
            .collect();
    }
    (lines, visible_links)
}

fn highlight_search_line(line: Line<'static>, query: &str, theme: &OmsTheme) -> Line<'static> {
    let needle = query.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return line;
    }
    let match_style = Style::default()
        .fg(theme.terminal_bg.to_ratatui())
        .bg(theme.accent.to_ratatui())
        .add_modifier(Modifier::BOLD | Modifier::REVERSED);
    let mut new_spans = Vec::with_capacity(line.spans.len());
    for span in line.spans {
        let content = span.content.as_ref();
        let lower = content.to_ascii_lowercase();
        if !lower.contains(&needle) {
            new_spans.push(span);
            continue;
        }
        // Only split when ASCII-safe byte indices match cleanly to avoid slicing inside UTF-8 chars.
        if lower.len() != content.len() {
            new_spans.push(Span::styled(content.to_owned(), match_style));
            continue;
        }
        let mut cursor = 0usize;
        while let Some(rel) = lower.get(cursor..).and_then(|rest| rest.find(&needle)) {
            let start = cursor.saturating_add(rel);
            let end = start.saturating_add(needle.len());
            if start > cursor {
                if let Some(before) = content.get(cursor..start) {
                    new_spans.push(Span::styled(before.to_owned(), span.style));
                }
            }
            if let Some(matched) = content.get(start..end) {
                new_spans.push(Span::styled(matched.to_owned(), match_style));
            }
            cursor = end;
        }
        if let Some(tail) = content.get(cursor..).filter(|rest| !rest.is_empty()) {
            new_spans.push(Span::styled(tail.to_owned(), span.style));
        }
    }
    Line::from(new_spans)
}

/// Drop the rows of entries that are gone, or all rows if the layout has changed. Returns whether it is
/// the same.
fn keep_valid_rows(
    theme: &OmsTheme,
    state: &TuiAppState,
    width: usize,
    cache: &mut TranscriptRenderCacheInner,
) -> bool {
    let theme_fingerprint = fingerprint_theme(theme);
    let is_same = cache.width == width
        && cache.theme_fingerprint == theme_fingerprint
        && cache.expanded == state.chrome.expanded
        && cache.show_thinking == state.chrome.show_thinking
        && cache.tool_visibility == state.chrome.tool_visibility
        && cache.show_link_hints == state.chrome.show_link_hints
        && cache.collapse_read_groups == state.chrome.collapse_read_groups;
    if is_same {
        let len = state.transcript.len();
        cache.entries.retain(|&idx, _| idx < len);
    } else {
        cache.width = width;
        cache.theme_fingerprint = theme_fingerprint;
        cache.expanded = state.chrome.expanded;
        cache.show_thinking = state.chrome.show_thinking;
        cache.tool_visibility = state.chrome.tool_visibility;
        cache.show_link_hints = state.chrome.show_link_hints;
        cache.collapse_read_groups = state.chrome.collapse_read_groups;
        cache.entries.clear();
    }
    is_same
}

/// Render what is not in `cache` yet, and return all sections in order.
fn lay_out_sections(
    theme: &OmsTheme,
    state: &TuiAppState,
    width: usize,
    cache: &mut TranscriptRenderCacheInner,
) -> Vec<Section> {
    let mut sections = Vec::with_capacity(state.transcript.len() + 1);

    if state.chrome.show_welcome {
        let clean_version = sanitize_terminal_text(&state.chrome.version);
        let clean_custom_tip = state
            .chrome
            .custom_tip
            .as_deref()
            .map(sanitize_terminal_text);
        let mut welcome = render_welcome_card(
            theme,
            width,
            &WelcomeCardSpec {
                version: &clean_version,
                tip_index: state.chrome.tip_index,
                custom_tip: clean_custom_tip.as_deref(),
                intro_started_at_ms: state.chrome.intro_started_at_ms,
                now_ms: state.chrome.now_ms,
            },
        );
        if !state.transcript.is_empty() {
            welcome.push(Line::from(""));
        }
        sections.push(Section::Fresh {
            entry_span: None,
            lines: welcome,
        });
    }

    let expanded = state.chrome.expanded;
    let should_collapse_reads = state.chrome.collapse_read_groups && !expanded;
    let grouped = collapse_consecutive_reads(&state.transcript, should_collapse_reads);

    for item in grouped {
        let entry_index = match item {
            TranscriptGroupItem::ReadGroup(group) => {
                let span = group
                    .entry_indices
                    .first()
                    .copied()
                    .zip(group.entry_indices.last().copied());
                let mut card = render_read_group_card(theme, &group, width);
                card.push(Line::from(""));
                sections.push(Section::Fresh {
                    entry_span: span,
                    lines: card,
                });
                continue;
            }
            TranscriptGroupItem::Single(idx) => idx,
        };
        let Some(entry) = state.transcript.get(entry_index) else {
            continue;
        };
        match entry {
            TranscriptEntry::User { text } => {
                ensure_cached(cache, entry_index, fingerprint_user(text), || {
                    let mut rendered = render_user_bubble(theme, text, width);
                    rendered.push(Line::from(""));
                    (rendered, Vec::new())
                });
            }
            TranscriptEntry::Assistant {
                turn_id,
                text,
                completed,
                ..
            } => {
                let trace = state
                    .thinking_traces
                    .get(turn_id)
                    .filter(|trace| !trace.thinking_text.is_empty());
                let visible_thought = trace
                    .filter(|_| expanded || state.chrome.show_thinking)
                    .map(|trace| trace.thinking_text.as_str());
                if let (Some(trace), None) = (trace, visible_thought) {
                    // The animated glyph depends on `now_ms`.
                    let mut pulse = vec![render_collapsed_thinking_pulse(
                        theme,
                        trace.tokens,
                        state.chrome.tok_per_sec,
                        state.chrome.now_ms,
                    )];
                    if !text.is_empty() {
                        pulse.push(Line::from(""));
                    }
                    sections.push(Section::Fresh {
                        entry_span: Some((entry_index, entry_index)),
                        lines: pulse,
                    });
                }
                let show_hints = state.chrome.show_link_hints;
                let fp = fingerprint_assistant(*turn_id, text, visible_thought, *completed);
                ensure_cached(cache, entry_index, fp, || {
                    let mut rendered = Vec::new();
                    let mut hyperlinks = Vec::new();
                    if let Some(thinking) = visible_thought {
                        rendered.extend(render_expanded_thinking(theme, thinking, width));
                        rendered.push(Line::from(""));
                    }
                    if !text.is_empty() {
                        let md_offset = rendered.len();
                        let (md_lines, md_hyperlinks) = render_assistant_markdown_with_options(
                            theme,
                            text,
                            width,
                            MarkdownRenderOptions {
                                entry_index,
                                completed: *completed,
                                show_link_hints: show_hints,
                            },
                        );
                        rendered.extend(md_lines);
                        for mut link in md_hyperlinks {
                            link.line_idx = link.line_idx.saturating_add(md_offset);
                            hyperlinks.push(link);
                        }
                    }
                    rendered.push(Line::from(""));
                    (rendered, hyperlinks)
                });
            }
            TranscriptEntry::Tool(tool) if tool.is_pending() => {
                // The spinner depends on `now_ms`.
                let mut card = render_tool_card(
                    theme,
                    &state.tool_presenters,
                    tool,
                    expanded,
                    state.chrome.tool_visibility,
                    state.chrome.now_ms,
                    width,
                );
                card.push(Line::from(""));
                sections.push(Section::Fresh {
                    entry_span: Some((entry_index, entry_index)),
                    lines: card,
                });
                continue;
            }
            TranscriptEntry::Tool(tool) => {
                ensure_cached(cache, entry_index, fingerprint_tool(tool), || {
                    let mut card = render_tool_card(
                        theme,
                        &state.tool_presenters,
                        tool,
                        expanded,
                        state.chrome.tool_visibility,
                        state.chrome.now_ms,
                        width,
                    );
                    card.push(Line::from(""));
                    (card, Vec::new())
                });
            }
            TranscriptEntry::Notice {
                level,
                code,
                message,
            } => {
                let fp = fingerprint_notice(*level, code, message);
                ensure_cached(cache, entry_index, fp, || {
                    let mut rendered = render_notice_lines(theme, *level, code, message, width);
                    rendered.push(Line::from(""));
                    (rendered, Vec::new())
                });
            }
        }
        sections.push(Section::Cached(entry_index));
    }

    sections
}

/// Render a user message as a `#221d1a`-filled (`userMessageBg`) bubble with 1 blank filled row
/// above, 1-cell side inset prose, and 1 blank filled row below (`styles/messages/user.ts`).
fn render_user_bubble(theme: &OmsTheme, text: &str, width: usize) -> Vec<Line<'static>> {
    if text.trim().is_empty() || width < 3 {
        return Vec::new();
    }
    let style = Style::default()
        .fg(theme.user_message_text.to_ratatui())
        .bg(theme.user_message_bg.to_ratatui());
    let inner = width.saturating_sub(2).max(1);
    let blank_fill = Line::from(Span::styled(" ".repeat(width), style));

    let mut rows = Vec::new();
    rows.push(blank_fill.clone());
    for raw_line in expand_tabs(text).split('\n') {
        for wrapped in wrap_plain_text(raw_line, inner) {
            let w = display_width(&wrapped);
            let pad = " ".repeat(inner.saturating_sub(w));
            rows.push(Line::from(Span::styled(format!(" {wrapped}{pad} "), style)));
        }
    }
    rows.push(blank_fill);
    rows
}

fn render_expanded_thinking(theme: &OmsTheme, thinking: &str, width: usize) -> Vec<Line<'static>> {
    let style = Style::default()
        .fg(theme.thinking_text.to_ratatui())
        .bg(theme.terminal_bg.to_ratatui())
        .add_modifier(Modifier::ITALIC);
    let inner = width.saturating_sub(4).max(1);
    let mut rows = Vec::new();
    for raw_line in expand_tabs(thinking).split('\n') {
        for part in wrap_plain_text(raw_line, inner) {
            rows.push(Line::from(Span::styled(format!("  {part}"), style)));
        }
    }
    rows
}

fn render_collapsed_thinking_pulse(
    theme: &OmsTheme,
    tokens: u64,
    tok_per_sec: Option<f64>,
    now_ms: u64,
) -> Line<'static> {
    let sym = theme.symbols();
    let term_bg = theme.terminal_bg.to_ratatui();
    let pulse = sym.pulse_at(now_ms);
    let mut spans = vec![
        Span::styled(
            "  ".to_owned(),
            Style::default().fg(theme.text.to_ratatui()).bg(term_bg),
        ),
        Span::styled(
            pulse.to_owned(),
            Style::default()
                .fg(theme.thinking_text.to_ratatui())
                .bg(term_bg),
        ),
        Span::styled(
            " Thinking".to_owned(),
            Style::default().fg(theme.muted.to_ratatui()).bg(term_bg),
        ),
    ];

    if tokens > 0 {
        spans.push(Span::styled(
            format!(" · {}", format_context_window(tokens)),
            Style::default().fg(theme.dim.to_ratatui()).bg(term_bg),
        ));
    }
    if let Some(rate) = tok_per_sec.filter(|&speed| speed >= 0.05) {
        let clamped_rate = rate.min(200.0);
        let share = (clamped_rate / 200.0).sqrt();
        let tint = theme.dim.mix(theme.accent, share);
        spans.push(Span::styled(
            format!(" · {rate:.1} toks/s"),
            Style::default().fg(tint.to_ratatui()).bg(term_bg),
        ));
    }

    Line::from(spans)
}

/// Render a notice. A problem has its color on the whole text, everything else reads like normal
/// text behind a colored code.
fn render_notice_lines(
    theme: &OmsTheme,
    level: NoticeLevel,
    code: &str,
    message: &str,
    width: usize,
) -> Vec<Line<'static>> {
    let sym = theme.symbols();
    let term_bg = theme.terminal_bg.to_ratatui();
    let (prefix, color, text_color) = match level {
        NoticeLevel::Info => (
            format!("  {} {code}  ", sym.status_info),
            theme.accent,
            theme.text,
        ),
        NoticeLevel::Success => (
            format!("  {} {code}  ", sym.status_success),
            theme.success,
            theme.text,
        ),
        NoticeLevel::Warning => (
            format!("  {} Warning [{code}]: ", sym.status_warning),
            theme.warning,
            theme.warning,
        ),
        NoticeLevel::Error => (
            format!("  {} Error [{code}]: ", sym.status_error),
            theme.error,
            theme.error,
        ),
    };
    let st = Style::default().fg(text_color.to_ratatui()).bg(term_bg);
    let bold_st = Style::default()
        .fg(color.to_ratatui())
        .bg(term_bg)
        .add_modifier(Modifier::BOLD);
    let prefix_w = display_width(&prefix);
    let cont_indent = "    ";
    let cont_indent_w = cont_indent.len();
    let cont_budget = width.saturating_sub(cont_indent_w).max(1);

    let mut out = Vec::new();
    let message = expand_tabs(message);
    let mut paragraphs = message.split('\n');
    let first_para = paragraphs.next().unwrap_or("");

    if prefix_w + 6 <= width {
        let first_budget = width.saturating_sub(prefix_w).max(1);
        let wrapped = wrap_soft_words(first_para, first_budget, cont_budget);
        let mut iter = wrapped.into_iter();
        let first_chunk = iter.next().unwrap_or_default();
        out.push(Line::from(vec![
            Span::styled(prefix, bold_st),
            Span::styled(first_chunk, st),
        ]));
        for chunk in iter {
            out.push(Line::from(Span::styled(
                format!("{cont_indent}{chunk}"),
                st,
            )));
        }
    } else {
        // Very narrow viewport: wrap header line and message independently so nothing clips.
        let narrow_budget = width.saturating_sub(2).max(1);
        for part in wrap_plain_text(prefix.trim(), narrow_budget) {
            out.push(Line::from(Span::styled(format!("  {part}"), bold_st)));
        }
        if !first_para.is_empty() {
            for part in wrap_soft_words(first_para, narrow_budget, narrow_budget) {
                out.push(Line::from(Span::styled(format!("  {part}"), st)));
            }
        }
    }

    for para in paragraphs {
        if para.is_empty() {
            out.push(Line::from(""));
        } else {
            for chunk in wrap_indented(para, cont_budget) {
                out.push(Line::from(Span::styled(
                    format!("{cont_indent}{chunk}"),
                    st,
                )));
            }
        }
    }

    out
}

/// In front of a line that somebody else has written.
const QUOTE_MARK: &str = "│ ";

/// Wrap a line and keep its indentation on every row, for lists and trees. A quoted line keeps its
/// mark on every row, so that no part of it looks like a text of the program.
fn wrap_indented(line: &str, max_cols: usize) -> Vec<String> {
    let (mark, line) = match line.strip_prefix(QUOTE_MARK) {
        Some(rest) => (QUOTE_MARK, rest),
        None => ("", line),
    };
    let max_cols = max_cols.saturating_sub(display_width(mark)).max(1);
    let text = line.trim_start_matches(' ');
    let indent_cols = (line.len() - text.len()).min(max_cols / 2);
    let budget = max_cols - indent_cols;
    let indent = " ".repeat(indent_cols);
    wrap_soft_words(text, budget, budget)
        .into_iter()
        .map(|row| format!("{mark}{indent}{row}"))
        .collect()
}
