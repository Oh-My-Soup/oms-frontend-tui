//! The transcript: welcome card, messages, thinking, tool cards and notices.

use oms_contracts::EffectLifecycleState;
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};
use unicode_width::UnicodeWidthStr;

use super::{
    cache::{
        cache_lookup, cache_store, fingerprint_assistant, fingerprint_notice, fingerprint_theme,
        fingerprint_tool, fingerprint_user,
    },
    markdown::render_assistant_markdown,
    tool_card::render_tool_card,
};
use crate::{
    app::{NoticeLevel, TranscriptEntry, TuiAppState},
    status_bar::format_context_window,
    text_layout::{wrap_plain_text, wrap_soft_words},
    theme::OmsTheme,
    tsp::sanitize_terminal_text,
    welcome::{WelcomeCardSpec, render_welcome_card},
};

pub(super) fn build_oh_my_soup_transcript_lines(
    theme: &OmsTheme,
    state: &TuiAppState,
    width: usize,
) -> Vec<Line<'static>> {
    let mut lines: Vec<Line<'static>> = Vec::new();

    if state.chrome.show_welcome {
        let clean_version = sanitize_terminal_text(&state.chrome.version);
        let clean_custom_tip = state
            .chrome
            .custom_tip
            .as_deref()
            .map(sanitize_terminal_text);
        let welcome = render_welcome_card(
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
        lines.extend(welcome);
        if !state.transcript.is_empty() {
            lines.push(Line::from(""));
        }
    }

    let theme_fp = fingerprint_theme(theme);
    let expanded = state.chrome.expanded;
    let show_thinking = state.chrome.show_thinking;

    let mut cache_guard = state.render_cache.inner.lock().ok();
    if let Some(cache) = cache_guard.as_deref_mut() {
        if cache.width != width
            || cache.theme_fingerprint != theme_fp
            || cache.expanded != expanded
            || cache.show_thinking != show_thinking
        {
            cache.width = width;
            cache.theme_fingerprint = theme_fp;
            cache.expanded = expanded;
            cache.show_thinking = show_thinking;
            cache.entries.clear();
        } else {
            let len = state.transcript.len();
            cache.entries.retain(|&idx, _| idx < len);
        }
    }

    for (entry_index, entry) in state.transcript.iter().enumerate() {
        match entry {
            TranscriptEntry::User { text } => {
                let fp = fingerprint_user(text);
                if let Some(cached) = cache_lookup(cache_guard.as_deref_mut(), entry_index, fp) {
                    lines.extend(cached);
                } else {
                    let mut rendered = render_user_bubble(theme, text, width);
                    rendered.push(Line::from(""));
                    cache_store(cache_guard.as_deref_mut(), entry_index, fp, &rendered);
                    lines.extend(rendered);
                }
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
                let show_collapsed_pulse = trace.is_some() && !(expanded || show_thinking);

                if *completed {
                    if let Some(trace) = trace.filter(|_| show_collapsed_pulse) {
                        // Animated pulse glyph depends on `now_ms`; render it fresh and cache the
                        // expensive completed Markdown body below.
                        lines.push(render_collapsed_thinking_pulse(
                            theme,
                            trace.tokens,
                            state.chrome.tok_per_sec,
                            state.chrome.now_ms,
                        ));
                        if !text.is_empty() {
                            lines.push(Line::from(""));
                        }
                        let fp = fingerprint_assistant(*turn_id, text, None);
                        if let Some(cached) =
                            cache_lookup(cache_guard.as_deref_mut(), entry_index, fp)
                        {
                            lines.extend(cached);
                        } else {
                            let mut rendered = if text.is_empty() {
                                Vec::new()
                            } else {
                                render_assistant_markdown(theme, text, width)
                            };
                            rendered.push(Line::from(""));
                            cache_store(cache_guard.as_deref_mut(), entry_index, fp, &rendered);
                            lines.extend(rendered);
                        }
                    } else {
                        let thinking_str = trace.map(|thought| thought.thinking_text.as_str());
                        let fp = fingerprint_assistant(*turn_id, text, thinking_str);
                        if let Some(cached) =
                            cache_lookup(cache_guard.as_deref_mut(), entry_index, fp)
                        {
                            lines.extend(cached);
                        } else {
                            let mut rendered = Vec::new();
                            if let Some(thinking) = thinking_str {
                                rendered.extend(render_expanded_thinking(theme, thinking, width));
                                rendered.push(Line::from(""));
                            }
                            if !text.is_empty() {
                                rendered.extend(render_assistant_markdown(theme, text, width));
                            }
                            rendered.push(Line::from(""));
                            cache_store(cache_guard.as_deref_mut(), entry_index, fp, &rendered);
                            lines.extend(rendered);
                        }
                    }
                } else {
                    if let Some(trace) = trace {
                        if expanded || show_thinking {
                            lines.extend(render_expanded_thinking(
                                theme,
                                &trace.thinking_text,
                                width,
                            ));
                            lines.push(Line::from(""));
                        } else {
                            lines.push(render_collapsed_thinking_pulse(
                                theme,
                                trace.tokens,
                                state.chrome.tok_per_sec,
                                state.chrome.now_ms,
                            ));
                            if !text.is_empty() {
                                lines.push(Line::from(""));
                            }
                        }
                    }
                    if !text.is_empty() {
                        lines.extend(render_assistant_markdown(theme, text, width));
                    }
                    lines.push(Line::from(""));
                }
            }
            TranscriptEntry::Tool(tool) => {
                let is_active = matches!(
                    tool.state,
                    EffectLifecycleState::Proposed
                        | EffectLifecycleState::Authorized
                        | EffectLifecycleState::Dispatched
                );
                if is_active {
                    lines.extend(render_tool_card(
                        theme,
                        tool,
                        expanded,
                        state.chrome.now_ms,
                        width,
                    ));
                    lines.push(Line::from(""));
                } else {
                    let fp = fingerprint_tool(tool);
                    if let Some(cached) = cache_lookup(cache_guard.as_deref_mut(), entry_index, fp)
                    {
                        lines.extend(cached);
                    } else {
                        let mut rendered =
                            render_tool_card(theme, tool, expanded, state.chrome.now_ms, width);
                        rendered.push(Line::from(""));
                        cache_store(cache_guard.as_deref_mut(), entry_index, fp, &rendered);
                        lines.extend(rendered);
                    }
                }
            }
            TranscriptEntry::Notice {
                level,
                code,
                message,
            } => {
                let fp = fingerprint_notice(*level, code, message);
                if let Some(cached) = cache_lookup(cache_guard.as_deref_mut(), entry_index, fp) {
                    lines.extend(cached);
                } else {
                    let mut rendered = render_notice_lines(theme, *level, code, message, width);
                    rendered.push(Line::from(""));
                    cache_store(cache_guard.as_deref_mut(), entry_index, fp, &rendered);
                    lines.extend(rendered);
                }
            }
        }
    }

    lines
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
    for raw_line in text.split('\n') {
        for wrapped in wrap_plain_text(raw_line, inner) {
            let w = UnicodeWidthStr::width(wrapped.as_str());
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
    for raw_line in thinking.split('\n') {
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

fn render_notice_lines(
    theme: &OmsTheme,
    level: NoticeLevel,
    code: &str,
    message: &str,
    width: usize,
) -> Vec<Line<'static>> {
    let sym = theme.symbols();
    let term_bg = theme.terminal_bg.to_ratatui();
    let (glyph, color, label) = match level {
        NoticeLevel::Warning => (sym.status_warning, theme.warning, "Warning"),
        NoticeLevel::Error => (sym.status_error, theme.error, "Error"),
    };
    let st = Style::default().fg(color.to_ratatui()).bg(term_bg);
    let bold_st = st.add_modifier(Modifier::BOLD);
    let prefix = format!("  {glyph} {label} [{code}]: ");
    let prefix_w = UnicodeWidthStr::width(prefix.as_str());
    let cont_indent = "    ";
    let cont_indent_w = cont_indent.len();
    let cont_budget = width.saturating_sub(cont_indent_w).max(1);

    let mut out = Vec::new();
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
            for chunk in wrap_soft_words(para, cont_budget, cont_budget) {
                out.push(Line::from(Span::styled(
                    format!("{cont_indent}{chunk}"),
                    st,
                )));
            }
        }
    }

    out
}
