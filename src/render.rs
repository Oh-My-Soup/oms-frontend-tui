//! Deterministic `ratatui` ANSI renderer for [`TuiAppState`] supporting both
//! 1:1 graphical `oh-my-soup` `AppFrame` parity and Phase 2 contract region views.

use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
};

use oms_contracts::EffectLifecycleState;
use ratatui::{
    Frame, Terminal,
    backend::TestBackend,
    buffer::Buffer,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::{
    app::{
        ApprovalModalSelection, ApprovalModalState, NoticeLevel, ToolExecutionView,
        TranscriptEntry, TuiAppState,
    },
    composer::{
        composer_border_color, render_composer, render_composer_in_height, render_slash_popup,
    },
    status_bar::{StatusBarInput, format_context_window},
    theme::OmsTheme,
    tsp::{sanitize_approval_text, sanitize_terminal_text},
    welcome::{WelcomeCardSpec, render_welcome_card},
};

/// Maximum tool body lines shown when collapsed (`Ctrl+O` expands all lines).
pub const COLLAPSED_TOOL_BODY_LIMIT: usize = 6;

/// Rows the approval dialog may take even when that hides the composer.
const APPROVAL_MIN_ROWS: usize = 8;

/// Most rows a long draft can keep from the approval dialog. The composer takes no input then.
const APPROVAL_COMPOSER_ROWS: usize = 4;

/// Render [`TuiAppState`] onto a `ratatui::Frame`.
///
/// Automatically renders the 1:1 `oh-my-soup` `AppFrame` whenever [`TuiAppState::is_oh_my_soup_mode`]
/// is active, while preserving Phase 2 contract snapshots for untouched `TuiAppState::new()` callers.
pub fn render_frame(frame: &mut Frame<'_>, state: &TuiAppState) {
    if state.is_oh_my_soup_mode() {
        render_oh_my_soup_frame(frame, state);
    } else {
        render_phase2_contract_frame(frame, state);
    }
}

/// Explicitly render [`TuiAppState`] using the 1:1 `oh-my-soup` graphical `AppFrame`:
/// - `Shell` transcript at top (Welcome Card + `#221d1a` user bubbles + assistant thinking/markdown + rounded tool cards)
/// - `Dock` region above composer (`Working…` 3-tier shimmer row or rounded `ApprovalDialog`)
/// - `Composer` anchored at bottom (all 8 shapes + powerline top-border status bar & context gauge)
/// - Optional `/` Slash-Command Completion Popup directly underneath the composer.
#[expect(
    clippy::cast_possible_truncation,
    reason = "every row height and offset is bounded by area.height, which is a u16"
)]
pub fn render_oh_my_soup_frame(frame: &mut Frame<'_>, state: &TuiAppState) {
    let area = frame.area();
    if area.width == 0 || area.height == 0 {
        return;
    }

    let theme = state.chrome.resolved_theme();
    let width = area.width as usize;
    let total_height = area.height as usize;

    // Paint base terminal background across the entire viewport (`terminal.background`).
    fill_rect_background(
        frame.buffer_mut(),
        area,
        Style::default()
            .fg(theme.terminal_fg.to_ratatui())
            .bg(theme.terminal_bg.to_ratatui()),
    );

    let turn_running =
        state.dock.active_turn_id.is_some() || state.chrome.turn_started_at_ms.is_some();
    let awaiting_approval = state.approval_modal.is_some();
    let elapsed_secs = state
        .chrome
        .turn_started_at_ms
        .map_or(0, |start| state.chrome.now_ms.saturating_sub(start) / 1_000);

    let clean_model = sanitize_terminal_text(&state.chrome.model_label);
    let clean_cwd = sanitize_terminal_text(&state.chrome.cwd_display);
    let clean_git_branch = state
        .chrome
        .git_branch
        .as_deref()
        .map(sanitize_terminal_text);

    let border_rgb =
        composer_border_color(&theme, state.composer.text(), state.chrome.thinking_effort);
    let status_input = StatusBarInput {
        model_label: &clean_model,
        thinking_effort: state.chrome.thinking_effort,
        cwd_display: &clean_cwd,
        home_dir: state.chrome.home_dir.as_deref(),
        git_branch: clean_git_branch.as_deref(),
        git_dirty: state.chrome.git_dirty,
        context_used_tokens: state.chrome.context_used_tokens,
        context_window_tokens: state.chrome.context_window_tokens,
        turn_running,
        awaiting_approval,
        elapsed_secs,
        now_ms: state.chrome.now_ms,
        unused_gauge_color: border_rgb,
    };

    let (popup_lines, popup_h, dock_lines, dock_h, composer_out, composer_h) = if awaiting_approval
    {
        // R16 security invariant: when an Approval Dialog is active and capturing
        // physical keyboard shortcuts (`y`/`s`/`n`/`Enter`/`Esc`), reserve dock
        // height BEFORE allocating composer rows so tiny terminals (e.g. 4x4)
        // never hide the active approval prompt behind the composer or slash popup.
        let composer_want = render_composer(
            &theme,
            state.chrome.composer_shape,
            &state.composer,
            &status_input,
            width,
        )
        .lines
        .len();
        let dock_budget = total_height
            .saturating_sub(composer_want.min(APPROVAL_COMPOSER_ROWS))
            .max(total_height.min(APPROVAL_MIN_ROWS));
        let dock_lines = render_dock_approval_dialog(&theme, state, width, dock_budget);
        let dock_h = dock_lines.len().min(total_height);
        let composer_budget = total_height.saturating_sub(dock_h);
        let composer_out = render_composer_in_height(
            &theme,
            state.chrome.composer_shape,
            &state.composer,
            &status_input,
            width,
            Some(composer_budget),
        );
        let composer_h = composer_out.lines.len().min(composer_budget);
        (
            Vec::new(),
            0usize,
            dock_lines,
            dock_h,
            composer_out,
            composer_h,
        )
    } else {
        // 1. Slash popup (under composer when active)
        let max_popup = total_height.saturating_sub(4).min(8);
        let popup_lines = if state.composer.is_slash_popup_open() && max_popup > 0 {
            render_slash_popup(&theme, &state.composer, width, max_popup)
        } else {
            Vec::new()
        };
        let popup_h = popup_lines.len().min(total_height);

        // 2. Dock (Working shimmer row) — reserve its height when room allows so long drafts
        //    scroll cleanly inside the composer without hiding the active dock indicator.
        let dock_lines = if turn_running {
            render_dock_working_row(&theme, state, width)
        } else {
            Vec::new()
        };
        let dock_reserve = if total_height >= popup_h + dock_lines.len() + 3 {
            dock_lines.len()
        } else {
            0
        };

        // 3. Composer with caret-tracking viewport (`H2`)
        let composer_budget = total_height.saturating_sub(popup_h + dock_reserve);
        let composer_out = render_composer_in_height(
            &theme,
            state.chrome.composer_shape,
            &state.composer,
            &status_input,
            width,
            Some(composer_budget),
        );
        let composer_h = composer_out.lines.len().min(composer_budget);

        let dock_budget = total_height.saturating_sub(popup_h + composer_h);
        let dock_h = dock_lines.len().min(dock_budget);
        (
            popup_lines,
            popup_h,
            dock_lines,
            dock_h,
            composer_out,
            composer_h,
        )
    };

    // 4. Shell transcript takes remaining top rows
    let transcript_h = total_height.saturating_sub(popup_h + composer_h + dock_h);

    if transcript_h > 0 {
        let transcript_lines = build_oh_my_soup_transcript_lines(&theme, state, width);
        let max_scroll = transcript_lines.len().saturating_sub(transcript_h);
        state.record_layout_max_scroll(max_scroll);
        #[expect(
            clippy::indexing_slicing,
            reason = "the sliced branch has len > transcript_h and start + transcript_h <= len"
        )]
        let visible_slice = if transcript_lines.len() <= transcript_h {
            &transcript_lines[..]
        } else {
            let clamped = state.scroll_offset.min(max_scroll);
            let start = max_scroll - clamped;
            &transcript_lines[start..start + transcript_h]
        };
        let transcript_rect = Rect::new(area.x, area.y, area.width, transcript_h as u16);
        render_raw_lines(frame.buffer_mut(), transcript_rect, visible_slice);
    } else {
        state.record_layout_max_scroll(0);
    }

    let mut cur_y = area.y + transcript_h as u16;

    if dock_h > 0 {
        let dock_rect = Rect::new(area.x, cur_y, area.width, dock_h as u16);
        #[expect(
            clippy::indexing_slicing,
            reason = "dock_h is capped at dock_lines.len() and start never exceeds it"
        )]
        let slice = if awaiting_approval {
            &dock_lines[..dock_h]
        } else {
            let start = dock_lines.len().saturating_sub(dock_h);
            &dock_lines[start..]
        };
        render_raw_lines(frame.buffer_mut(), dock_rect, slice);
        cur_y += dock_h as u16;
    }

    if composer_h > 0 {
        let comp_rect = Rect::new(area.x, cur_y, area.width, composer_h as u16);
        #[expect(
            clippy::indexing_slicing,
            reason = "composer_h is capped at composer_out.lines.len()"
        )]
        let comp_lines = &composer_out.lines[..composer_h];
        render_raw_lines(frame.buffer_mut(), comp_rect, comp_lines);
        if !awaiting_approval {
            if let Some((cx, cy)) = composer_out.cursor_pos {
                if (cy as usize) < composer_h && cx < comp_rect.width {
                    frame.set_cursor_position((comp_rect.x + cx, comp_rect.y + cy));
                }
            }
        }
        cur_y += composer_h as u16;
    }

    if popup_h > 0 {
        let popup_rect = Rect::new(area.x, cur_y, area.width, popup_h as u16);
        #[expect(
            clippy::indexing_slicing,
            reason = "popup_h is capped at popup_lines.len()"
        )]
        let popup_slice = &popup_lines[..popup_h];
        render_raw_lines(frame.buffer_mut(), popup_rect, popup_slice);
    }
}

fn fill_rect_background(buf: &mut Buffer, rect: Rect, style: Style) {
    for y in rect.y..rect.y.saturating_add(rect.height) {
        for x in rect.x..rect.x.saturating_add(rect.width) {
            if let Some(cell) = buf.cell_mut((x, y)) {
                cell.set_symbol(" ");
                cell.set_style(style);
            }
        }
    }
}

fn render_raw_lines(buf: &mut Buffer, rect: Rect, lines: &[Line<'static>]) {
    for (idx, line) in lines.iter().take(rect.height as usize).enumerate() {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "take() limits idx to below rect.height, a u16"
        )]
        let y = rect.y + idx as u16;
        buf.set_line(rect.x, y, line, rect.width);
    }
}

fn build_oh_my_soup_transcript_lines(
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

fn cache_lookup(
    cache: Option<&mut crate::app::TranscriptRenderCacheInner>,
    entry_index: usize,
    fp: u64,
) -> Option<Vec<Line<'static>>> {
    let cache = cache?;
    if let Some((stored_fp, lines)) = cache.entries.get(&entry_index) {
        if *stored_fp == fp {
            cache.hits = cache.hits.saturating_add(1);
            return Some(lines.clone());
        }
    }
    None
}

fn cache_store(
    cache: Option<&mut crate::app::TranscriptRenderCacheInner>,
    entry_index: usize,
    fp: u64,
    lines: &[Line<'static>],
) {
    if let Some(cache) = cache {
        cache.misses = cache.misses.saturating_add(1);
        cache.entries.insert(entry_index, (fp, lines.to_vec()));
    }
}

fn fingerprint_theme(theme: &OmsTheme) -> u64 {
    let mut hasher = DefaultHasher::new();
    theme.name.hash(&mut hasher);
    theme.symbol_preset.hash(&mut hasher);
    theme.terminal_bg.hash(&mut hasher);
    theme.terminal_fg.hash(&mut hasher);
    theme.accent.hash(&mut hasher);
    theme.border.hash(&mut hasher);
    theme.border_accent.hash(&mut hasher);
    theme.success.hash(&mut hasher);
    theme.error.hash(&mut hasher);
    theme.warning.hash(&mut hasher);
    theme.muted.hash(&mut hasher);
    theme.dim.hash(&mut hasher);
    theme.text.hash(&mut hasher);
    theme.thinking_text.hash(&mut hasher);
    theme.user_message_bg.hash(&mut hasher);
    theme.user_message_text.hash(&mut hasher);
    theme.tool_pending_bg.hash(&mut hasher);
    theme.tool_success_bg.hash(&mut hasher);
    theme.tool_error_bg.hash(&mut hasher);
    theme.tool_output.hash(&mut hasher);
    theme.tool_diff_added.hash(&mut hasher);
    theme.tool_diff_removed.hash(&mut hasher);
    theme.md_heading.hash(&mut hasher);
    theme.md_code.hash(&mut hasher);
    theme.md_code_block.hash(&mut hasher);
    theme.md_code_block_border.hash(&mut hasher);
    theme.md_quote.hash(&mut hasher);
    theme.md_quote_border.hash(&mut hasher);
    theme.md_hr.hash(&mut hasher);
    theme.md_list_bullet.hash(&mut hasher);
    theme.syntax_comment.hash(&mut hasher);
    theme.syntax_keyword.hash(&mut hasher);
    theme.syntax_string.hash(&mut hasher);
    hasher.finish()
}

fn fingerprint_user(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    0u8.hash(&mut hasher);
    text.hash(&mut hasher);
    hasher.finish()
}

fn fingerprint_assistant(
    turn_id: oms_contracts::TurnId,
    text: &str,
    thinking: Option<&str>,
) -> u64 {
    let mut hasher = DefaultHasher::new();
    1u8.hash(&mut hasher);
    turn_id.as_u64().hash(&mut hasher);
    text.hash(&mut hasher);
    thinking.hash(&mut hasher);
    hasher.finish()
}

fn fingerprint_tool(tool: &ToolExecutionView) -> u64 {
    let mut hasher = DefaultHasher::new();
    2u8.hash(&mut hasher);
    tool.logical_call_id.as_u64().hash(&mut hasher);
    tool.tool_name.hash(&mut hasher);
    format!("{:?}", tool.state).hash(&mut hasher);
    tool.progress_messages.hash(&mut hasher);
    tool.bytes_processed.hash(&mut hasher);
    tool.total_bytes.hash(&mut hasher);
    tool.output_text.hash(&mut hasher);
    tool.details_lines.hash(&mut hasher);
    tool.artifacts.hash(&mut hasher);
    tool.is_error.hash(&mut hasher);
    tool.terminal_summary.hash(&mut hasher);
    hasher.finish()
}

fn fingerprint_notice(level: NoticeLevel, code: &str, message: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    3u8.hash(&mut hasher);
    (level == NoticeLevel::Error).hash(&mut hasher);
    code.hash(&mut hasher);
    message.hash(&mut hasher);
    hasher.finish()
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

/// Render assistant Markdown prose (`#`, `##`, `###` headings, `` `inline code` ``,
/// fenced code blocks with language badges & keyword coloring, `•` bullets, and `▏` blockquotes).
fn render_assistant_markdown(theme: &OmsTheme, text: &str, width: usize) -> Vec<Line<'static>> {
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

    for raw_line in text.split('\n') {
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

fn highlight_code_lines(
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

/// Render a tool invocation card in the rounded `oh-my-soup` `tools/frame.ts` look:
/// `╭─── <glyph> <tool_name> <summary> ───╮`, filled `#1d2129`/`#161a1f`/`#291d1d`,
/// `+` green / `-` red unified diff coloring, and collapsed `… N more lines ⟦ctrl+o: Expand⟧` hint.
fn render_tool_card(
    theme: &OmsTheme,
    tool: &ToolExecutionView,
    expanded: bool,
    now_ms: u64,
    width: usize,
) -> Vec<Line<'static>> {
    if width < 8 {
        return Vec::new();
    }

    let sym = theme.symbols();
    let box_g = sym.box_round;
    let is_active = matches!(
        tool.state,
        EffectLifecycleState::Proposed
            | EffectLifecycleState::Authorized
            | EffectLifecycleState::Dispatched
    );
    let is_err = tool.is_error
        || matches!(
            tool.state,
            EffectLifecycleState::Failed
                | EffectLifecycleState::Denied
                | EffectLifecycleState::OutcomeUnknown
        );

    let (bg_rgb, glyph_str, glyph_rgb) = if is_active {
        (theme.tool_pending_bg, sym.spinner_at(now_ms), theme.accent)
    } else if is_err {
        (theme.tool_error_bg, sym.status_error, theme.error)
    } else {
        (theme.tool_success_bg, sym.status_success, theme.success)
    };

    let bg = bg_rgb.to_ratatui();
    let border_style = Style::default().fg(theme.dim.to_ratatui()).bg(bg);
    let glyph_style = Style::default().fg(glyph_rgb.to_ratatui()).bg(bg);
    let title_style = Style::default()
        .fg(theme.accent.to_ratatui())
        .bg(bg)
        .add_modifier(Modifier::BOLD);
    let summary_style = Style::default().fg(theme.muted.to_ratatui()).bg(bg);
    let dim_style = Style::default().fg(theme.dim.to_ratatui()).bg(bg);

    // Top edge: `╭─── <glyph> <tool_name> <summary> ─────────╮`
    let lead = format!("{}{} ", box_g.top_left, box_g.horizontal.repeat(3));
    let lead_w = UnicodeWidthStr::width(lead.as_str());
    let right_w = UnicodeWidthStr::width(box_g.top_right);
    let max_head = width.saturating_sub(lead_w + right_w + 1);

    let summary_raw =
        tool.terminal_summary
            .as_deref()
            .unwrap_or(if is_active { "running" } else { "completed" });
    let name_part = format!(" {}", tool.tool_name);
    let summary_part = format!(" {summary_raw}");

    let mut top_spans = vec![Span::styled(lead, border_style)];
    let mut head_used = 0usize;

    let gw = UnicodeWidthStr::width(glyph_str);
    if head_used + gw <= max_head {
        top_spans.push(Span::styled(glyph_str.to_owned(), glyph_style));
        head_used += gw;
    }
    let nw = UnicodeWidthStr::width(name_part.as_str());
    if head_used + nw <= max_head {
        top_spans.push(Span::styled(name_part, title_style));
        head_used += nw;
    }
    let sw = UnicodeWidthStr::width(summary_part.as_str());
    if sw > 1 && head_used + sw <= max_head {
        top_spans.push(Span::styled(summary_part, summary_style));
        head_used += sw;
    }
    top_spans.push(Span::styled(" ".to_owned(), border_style));
    head_used += 1;

    let fill_top = width.saturating_sub(lead_w + head_used + right_w);
    top_spans.push(Span::styled(
        format!("{}{}", box_g.horizontal.repeat(fill_top), box_g.top_right),
        border_style,
    ));

    let mut rows = vec![Line::from(top_spans)];

    // Collect body lines
    let mut raw_body: Vec<String> = Vec::new();
    for msg in &tool.progress_messages {
        let suffix = match (tool.bytes_processed, tool.total_bytes) {
            (Some(done), Some(total)) => format!(" ({done}/{total} bytes)"),
            (Some(done), None) => format!(" ({done} bytes)"),
            _ => String::new(),
        };
        raw_body.push(format!("{msg}{suffix}"));
    }
    for out_block in &tool.output_text {
        for line in out_block.split('\n') {
            raw_body.push(line.to_owned());
        }
    }
    for det in &tool.details_lines {
        raw_body.push(det.clone());
    }
    for art in &tool.artifacts {
        raw_body.push(format!("artifact: {art}"));
    }

    let inner = width.saturating_sub(4).max(1);
    let total_body = raw_body.len();
    #[expect(
        clippy::indexing_slicing,
        reason = "the sliced branch has raw_body.len() > COLLAPSED_TOOL_BODY_LIMIT"
    )]
    let (shown_lines, hidden_count) = if !expanded && total_body > COLLAPSED_TOOL_BODY_LIMIT {
        (
            &raw_body[..COLLAPSED_TOOL_BODY_LIMIT],
            total_body - COLLAPSED_TOOL_BODY_LIMIT,
        )
    } else {
        (&raw_body[..], 0usize)
    };

    for body_line in shown_lines {
        let line_style = if body_line.starts_with('+') {
            Style::default()
                .fg(theme.tool_diff_added.to_ratatui())
                .bg(bg)
        } else if body_line.starts_with('-') {
            Style::default()
                .fg(theme.tool_diff_removed.to_ratatui())
                .bg(bg)
        } else if body_line.starts_with("@@") {
            Style::default().fg(theme.border_accent.to_ratatui()).bg(bg)
        } else {
            Style::default().fg(theme.tool_output.to_ratatui()).bg(bg)
        };

        let clipped = clip_to_cols(body_line, inner);
        let cw = UnicodeWidthStr::width(clipped.as_str());
        let pad = " ".repeat(inner.saturating_sub(cw));
        rows.push(Line::from(vec![
            Span::styled(format!("{} ", box_g.vertical), border_style),
            Span::styled(format!("{clipped}{pad}"), line_style),
            Span::styled(format!(" {}", box_g.vertical), border_style),
        ]));
    }

    if hidden_count > 0 {
        let hint = format!(
            "… {hidden_count} more lines {}ctrl+o: Expand{}",
            sym.bracket_left, sym.bracket_right
        );
        let clipped = clip_to_cols(&hint, inner);
        let cw = UnicodeWidthStr::width(clipped.as_str());
        let pad = " ".repeat(inner.saturating_sub(cw));
        rows.push(Line::from(vec![
            Span::styled(format!("{} ", box_g.vertical), border_style),
            Span::styled(format!("{clipped}{pad}"), dim_style),
            Span::styled(format!(" {}", box_g.vertical), border_style),
        ]));
    }

    // Bottom edge: `╰─── #<id> · <state> ───────────────────────╯`
    let foot_label = format!(" #{:?} · {:?} ", tool.logical_call_id.as_u64(), tool.state);
    let foot_lead = format!("{}{}", box_g.bottom_left, box_g.horizontal.repeat(3));
    let foot_lead_w = UnicodeWidthStr::width(foot_lead.as_str());
    let foot_right_w = UnicodeWidthStr::width(box_g.bottom_right);
    let foot_clipped = clip_to_cols(
        &foot_label,
        width.saturating_sub(foot_lead_w + foot_right_w),
    );
    let foot_w = UnicodeWidthStr::width(foot_clipped.as_str());
    let fill_bot = width.saturating_sub(foot_lead_w + foot_w + foot_right_w);

    rows.push(Line::from(vec![
        Span::styled(foot_lead, border_style),
        Span::styled(foot_clipped, dim_style),
        Span::styled(
            format!(
                "{}{}",
                box_g.horizontal.repeat(fill_bot),
                box_g.bottom_right
            ),
            border_style,
        ),
    ]));

    rows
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

/// Soft-wrap text on whitespace boundaries, falling back to grapheme-cluster breaks for tokens
/// wider than the line budget so text never clips at the right viewport edge (`M6`).
fn wrap_soft_words(text: &str, first_max: usize, cont_max: usize) -> Vec<String> {
    let first_limit = first_max.max(1);
    let cont_limit = cont_max.max(1);
    if text.is_empty() {
        return vec![String::new()];
    }

    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut cur_w = 0usize;
    let mut limit = first_limit;

    for word in text.split(' ') {
        let word_w = UnicodeWidthStr::width(word);
        if cur.is_empty() {
            if word_w <= limit {
                cur.push_str(word);
                cur_w = word_w;
            } else {
                for grapheme in word.graphemes(true) {
                    let gw = UnicodeWidthStr::width(grapheme);
                    if cur_w + gw > limit && !cur.is_empty() {
                        lines.push(std::mem::take(&mut cur));
                        cur_w = 0;
                        limit = cont_limit;
                    }
                    cur.push_str(grapheme);
                    cur_w += gw;
                }
            }
        } else if cur_w + 1 + word_w <= limit {
            cur.push(' ');
            cur.push_str(word);
            cur_w += 1 + word_w;
        } else {
            lines.push(std::mem::take(&mut cur));
            cur_w = 0;
            limit = cont_limit;
            if word_w <= limit {
                cur.push_str(word);
                cur_w = word_w;
            } else {
                for grapheme in word.graphemes(true) {
                    let gw = UnicodeWidthStr::width(grapheme);
                    if cur_w + gw > limit && !cur.is_empty() {
                        lines.push(std::mem::take(&mut cur));
                        cur_w = 0;
                    }
                    cur.push_str(grapheme);
                    cur_w += gw;
                }
            }
        }
    }

    lines.push(cur);
    lines
}

/// Render the dock `Working…` shimmer row + right-docked `⚡ XX.X tok/s` trailer (`styles/dock/working.ts`).
fn render_dock_working_row(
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

    let lead = format!("  {} esc ", sym.esc);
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

/// Render the dock `ApprovalDialog` rounded card (`styles/panels/approval-dialog.ts` + `common.ts`).
///
/// Always renders a visible, actionable approval prompt even on ultra-small terminals (e.g. `4×4`)
/// so active `R16` approval keybindings are never hidden from the operator. Request text that does
/// not fit is replaced by a count of the hidden lines, and `Page Up` / `Page Down` scroll it.
fn render_dock_approval_dialog(
    theme: &OmsTheme,
    state: &TuiAppState,
    width: usize,
    max_height: usize,
) -> Vec<Line<'static>> {
    let Some(modal) = &state.approval_modal else {
        return Vec::new();
    };
    if width == 0 || max_height == 0 {
        return Vec::new();
    }

    let sym = theme.symbols();
    let box_g = sym.box_round;
    let term_bg = theme.terminal_bg.to_ratatui();
    let border_style = Style::default().fg(theme.border.to_ratatui()).bg(term_bg);
    let title_style = Style::default()
        .fg(theme.accent.to_ratatui())
        .bg(term_bg)
        .add_modifier(Modifier::BOLD);
    let accent_style = Style::default().fg(theme.accent.to_ratatui()).bg(term_bg);
    let cap_style = Style::default()
        .fg(theme.border_accent.to_ratatui())
        .bg(term_bg);
    let muted_style = Style::default().fg(theme.muted.to_ratatui()).bg(term_bg);
    let text_style = Style::default().fg(theme.text.to_ratatui()).bg(term_bg);
    let dim_style = Style::default().fg(theme.dim.to_ratatui()).bg(term_bg);
    let deny_style = Style::default()
        .fg(theme.error.to_ratatui())
        .bg(term_bg)
        .add_modifier(Modifier::BOLD);
    let hidden_style = Style::default().fg(theme.warning.to_ratatui()).bg(term_bg);

    let req = &modal.request;
    let clean_tool = sanitize_terminal_text(&req.binding.tool_id);
    let clean_id = sanitize_terminal_text(&req.approval_id);

    // Ultra-narrow fallback (`width < 12`, e.g. `4×4` terminal)
    if width < 12 {
        let text = approval_text_rows(&req.summary, width);
        let body = max_height.saturating_sub(3);
        let overflow = text.len() > body;
        let visible = body.saturating_sub(usize::from(overflow));
        let hidden = text.len().saturating_sub(visible);

        let mut compact = Vec::new();
        let header = if body == 0 {
            format!("APPR +{hidden}")
        } else {
            format!("APPR {clean_tool}")
        };
        compact.push(Line::from(Span::styled(
            clip_to_cols(&header, width),
            title_style,
        )));
        compact.extend(
            visible_approval_rows(state, modal, &text, visible)
                .map(|row| Line::from(Span::styled(clip_to_cols(row, width), text_style))),
        );
        if overflow && body > 0 {
            // A clipped number would be wrong, so fall back to a shorter label instead.
            let label = [format!("+{hidden} pgdn"), format!("+{hidden}")]
                .into_iter()
                .find(|label| UnicodeWidthStr::width(label.as_str()) <= width)
                .unwrap_or_else(|| "+…".to_owned());
            compact.push(Line::from(Span::styled(
                clip_to_cols(&label, width),
                hidden_style,
            )));
        }
        if max_height >= 3 {
            let (sel_txt, sel_style) = match modal.selected {
                ApprovalModalSelection::ApproveOnce => (">YES", title_style),
                ApprovalModalSelection::ApproveForScope => (">SES", title_style),
                ApprovalModalSelection::Deny => (">NO", deny_style),
            };
            compact.push(Line::from(Span::styled(
                clip_to_cols(sel_txt, width),
                sel_style,
            )));
        }
        if max_height >= 2 {
            compact.push(Line::from(Span::styled(
                clip_to_cols("y/n?", width),
                dim_style,
            )));
        }
        return compact;
    }

    let inner = width.saturating_sub(4).max(1);
    let text = approval_text_rows(&req.summary, inner);

    // The full dialog has nine rows around the text. When that leaves only a few rows for text
    // that does not fit, the compact dialog shows more of it.
    let full_text_rows = max_height.saturating_sub(9);
    let show_full = max_height >= 10 && (text.len() <= full_text_rows || full_text_rows >= 5);

    // Top border: `╭─── 🛡 Approve <tool_id> (<approval_id>) ──────╮`
    let lead = format!("{}{}", box_g.top_left, box_g.horizontal.repeat(3));
    let lead_w = UnicodeWidthStr::width(lead.as_str());
    let right_w = UnicodeWidthStr::width(box_g.top_right);
    let title_raw = if max_height <= 2 {
        // No room for the text itself.
        format!(
            " {} {} · Approve {} ",
            sym.shield,
            hidden_lines_label(text.len()),
            clean_tool
        )
    } else {
        format!(" {} Approve {} ({}) ", sym.shield, clean_tool, clean_id)
    };
    let title_clipped = clip_to_cols(&title_raw, width.saturating_sub(lead_w + right_w));
    let title_w = UnicodeWidthStr::width(title_clipped.as_str());
    let fill_top = width.saturating_sub(lead_w + title_w + right_w);

    let top_row = Line::from(vec![
        Span::styled(lead, border_style),
        Span::styled(title_clipped, title_style),
        Span::styled(
            format!("{}{}", box_g.horizontal.repeat(fill_top), box_g.top_right),
            border_style,
        ),
    ]);

    let boxed_row = |content: &str, style: Style| -> Line<'static> {
        let clipped = clip_to_cols(content, inner);
        let cw = UnicodeWidthStr::width(clipped.as_str());
        let pad = " ".repeat(inner.saturating_sub(cw));
        Line::from(vec![
            Span::styled(format!("{} ", box_g.vertical), border_style),
            Span::styled(format!("{clipped}{pad}"), style),
            Span::styled(format!(" {}", box_g.vertical), border_style),
        ])
    };

    let scroll_row = |hidden: usize| -> Line<'static> {
        boxed_row(
            &format!("{} · pgup/pgdn scroll", hidden_lines_label(hidden)),
            hidden_style,
        )
    };

    // Height-constrained compact fallback
    if !show_full {
        let body = match max_height {
            0..=2 => 0,
            3 => 1,
            more => more - 3,
        };
        let overflow = text.len() > body;
        // With a single text row, the hidden line count goes into the key hint row instead.
        let own_scroll_row = overflow && body > 1;
        let visible = body - usize::from(own_scroll_row);
        let hidden = text.len().saturating_sub(visible);

        let mut rows = Vec::with_capacity(max_height);
        // Three rows fit the text, the choice and the keys, but not the title.
        if max_height != 3 {
            rows.push(top_row);
        }
        rows.extend(
            visible_approval_rows(state, modal, &text, visible)
                .map(|row| boxed_row(row, accent_style)),
        );
        if own_scroll_row {
            rows.push(scroll_row(hidden));
        }
        if max_height >= 2 {
            let (sel_label, sel_style) = match modal.selected {
                ApprovalModalSelection::ApproveOnce => ("Allow once", title_style),
                ApprovalModalSelection::ApproveForScope => ("Allow for session", title_style),
                ApprovalModalSelection::Deny => ("Deny", deny_style),
            };
            rows.push(boxed_row(
                &format!("{} {sel_label}", sym.nav_cursor),
                sel_style,
            ));
        }
        if max_height >= 3 {
            rows.push(if overflow && !own_scroll_row {
                boxed_row(
                    &format!("{hidden} hidden · pgup/pgdn · y/s/esc"),
                    hidden_style,
                )
            } else {
                boxed_row("y approve · s scope · esc deny", dim_style)
            });
        }
        return rows;
    }

    let mut rows = vec![top_row];

    // Accented summary & binding details
    let overflow = text.len() > full_text_rows;
    let visible = full_text_rows - usize::from(overflow);
    rows.extend(
        visible_approval_rows(state, modal, &text, visible).map(|row| boxed_row(row, accent_style)),
    );
    if overflow {
        rows.push(scroll_row(text.len() - visible));
    }

    let caps_summary = if req.requested_capabilities.is_empty() {
        "none".to_owned()
    } else {
        req.requested_capabilities
            .iter()
            .map(|capability| sanitize_terminal_text(&format!("{capability:?}")))
            .collect::<Vec<_>>()
            .join(", ")
    };
    rows.push(boxed_row(
        &format!("Capabilities: {caps_summary}"),
        cap_style,
    ));
    rows.push(boxed_row(
        &format!(
            "Severity: {:?} · Lease: {} · Policy: {} · Cap: {}",
            req.severity,
            req.binding.lease_epoch.as_u64(),
            req.binding.policy_epoch.as_u64(),
            req.binding.capability_epoch.as_u64()
        ),
        muted_style,
    ));

    // Cursor choice rows (`❯ Allow once` / `  Allow for session` / `  Deny`)
    let choices = [
        (ApprovalModalSelection::ApproveOnce, "Allow once", false),
        (
            ApprovalModalSelection::ApproveForScope,
            "Allow for session",
            false,
        ),
        (ApprovalModalSelection::Deny, "Deny", true),
    ];
    for (choice_id, label, is_deny) in choices {
        if modal.selected == choice_id {
            let tone = if is_deny { deny_style } else { title_style };
            rows.push(boxed_row(&format!("{} {label}", sym.nav_cursor), tone));
        } else {
            rows.push(boxed_row(&format!("  {label}"), text_style));
        }
    }

    // Divider `├───────┤` (`approval-dialog.ts` line 104)
    rows.push(Line::from(Span::styled(
        format!(
            "{}{}{}",
            box_g.tee_right,
            box_g.horizontal.repeat(width.saturating_sub(2)),
            box_g.tee_left
        ),
        border_style,
    )));

    // Key hints footer
    rows.push(boxed_row(
        "↑/↓ choose · enter select · y approve · esc deny",
        dim_style,
    ));

    // Bottom border `╰───────╯`
    rows.push(Line::from(Span::styled(
        format!(
            "{}{}{}",
            box_g.bottom_left,
            box_g.horizontal.repeat(width.saturating_sub(2)),
            box_g.bottom_right
        ),
        border_style,
    )));

    rows
}

/// Split approval request text into display rows, wrapping each line at `max_cols`.
///
/// Wrapped rows are indented, because a row that starts in the first column would look like
/// another argument.
fn approval_text_rows(text: &str, max_cols: usize) -> Vec<String> {
    const INDENT: &str = "    ";
    let clean = sanitize_approval_text(text).replace('\t', INDENT);
    let mut rows = Vec::new();
    for line in clean.lines() {
        let full_width = wrap_plain_text(line, max_cols);
        if full_width.len() == 1 || max_cols < 3 * INDENT.len() {
            rows.extend(full_width);
            continue;
        }
        let indented = wrap_plain_text(line, max_cols - INDENT.len());
        rows.extend(indented.into_iter().enumerate().map(|(index, row)| {
            if index == 0 {
                row
            } else {
                format!("{INDENT}{row}")
            }
        }));
    }
    rows
}

/// Select the approval text rows to draw in `visible` rows, and record the layout for scrolling.
fn visible_approval_rows<'a>(
    state: &TuiAppState,
    modal: &ApprovalModalState,
    text: &'a [String],
    visible: usize,
) -> impl Iterator<Item = &'a str> {
    let max_scroll = if visible == 0 {
        0
    } else {
        text.len().saturating_sub(visible)
    };
    state.record_approval_layout(max_scroll, visible);
    text.iter()
        .skip(modal.scroll.min(max_scroll))
        .take(visible)
        .map(String::as_str)
}

fn hidden_lines_label(hidden: usize) -> String {
    let noun = if hidden == 1 { "line" } else { "lines" };
    format!("{hidden} {noun} hidden")
}

fn wrap_plain_text(line: &str, max_cols: usize) -> Vec<String> {
    let limit = max_cols.max(1);
    if line.is_empty() {
        return vec![String::new()];
    }
    let mut rows = Vec::new();
    let mut cur = String::new();
    let mut cur_w = 0usize;

    for grapheme in line.graphemes(true) {
        let w = UnicodeWidthStr::width(grapheme);
        if cur_w + w > limit && !cur.is_empty() {
            rows.push(std::mem::take(&mut cur));
            cur_w = 0;
        }
        cur.push_str(grapheme);
        cur_w += w;
    }
    rows.push(cur);
    rows
}

pub(crate) fn clip_to_cols(text: &str, max_cols: usize) -> String {
    let mut out = String::new();
    let mut used = 0usize;
    for grapheme in text.graphemes(true) {
        let w = UnicodeWidthStr::width(grapheme);
        if used + w > max_cols {
            break;
        }
        out.push_str(grapheme);
        used += w;
    }
    out
}

// ============================================================================
// Phase 2 Contract Renderer (preserves untouched `TuiAppState::new()` snapshots)
// ============================================================================

fn render_phase2_contract_frame(frame: &mut Frame<'_>, state: &TuiAppState) {
    let area = frame.area();
    let [transcript_area, dock_area] = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(5), Constraint::Length(3)])
        .areas(area);

    render_phase2_transcript(frame, transcript_area, state);
    render_phase2_dock(frame, dock_area, state);

    if state.approval_modal.is_some() {
        let modal_rect = centered_rect(80, 60, area);
        render_phase2_approval_modal(frame, modal_rect, state);
    }
}

fn render_phase2_transcript(frame: &mut Frame<'_>, area: Rect, state: &TuiAppState) {
    let mut lines: Vec<Line<'static>> = Vec::new();

    if state.transcript.is_empty() {
        lines.push(Line::from(Span::styled(
            "No conversation events yet.",
            Style::default().fg(Color::DarkGray),
        )));
    }

    for entry in &state.transcript {
        match entry {
            TranscriptEntry::User { text } => {
                lines.push(Line::from(vec![
                    Span::styled(
                        "You: ",
                        Style::default()
                            .fg(Color::Cyan)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::raw(text.clone()),
                ]));
            }
            TranscriptEntry::Assistant {
                turn_id,
                text,
                completed,
                ..
            } => {
                let badge = if *completed {
                    "Assistant"
                } else {
                    "Assistant..."
                };
                lines.push(Line::from(vec![
                    Span::styled(
                        format!("{badge} ({turn_id}): "),
                        Style::default()
                            .fg(Color::Green)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::raw(text.clone()),
                ]));
            }
            TranscriptEntry::Tool(tool) => {
                let status_style = if tool.is_error {
                    Style::default().fg(Color::Red).add_modifier(Modifier::BOLD)
                } else {
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD)
                };
                let mut header = format!(
                    "[tool {} #{}] {:?}",
                    tool.tool_name,
                    tool.logical_call_id.as_u64(),
                    tool.state
                );
                if let Some(summary) = &tool.terminal_summary {
                    header.push_str(" - ");
                    header.push_str(summary);
                }
                lines.push(Line::from(Span::styled(header, status_style)));

                for msg in &tool.progress_messages {
                    let progress_suffix = match (tool.bytes_processed, tool.total_bytes) {
                        (Some(done), Some(total)) => format!(" ({done}/{total} bytes)"),
                        (Some(done), None) => format!(" ({done} bytes)"),
                        _ => String::new(),
                    };
                    lines.push(Line::from(Span::styled(
                        format!("  progress: {msg}{progress_suffix}"),
                        Style::default().fg(Color::Gray),
                    )));
                }

                for text_line in &tool.output_text {
                    lines.push(Line::from(format!("  output: {text_line}")));
                }

                if !tool.details_lines.is_empty() {
                    lines.push(Line::from(Span::styled(
                        "  details:",
                        Style::default().fg(Color::Blue),
                    )));
                    for detail in &tool.details_lines {
                        lines.push(Line::from(format!("    {detail}")));
                    }
                }

                for art in &tool.artifacts {
                    lines.push(Line::from(format!("  artifact: {art}")));
                }
            }
            TranscriptEntry::Notice {
                level,
                code,
                message,
            } => {
                let (prefix, color) = match level {
                    NoticeLevel::Warning => ("WARN", Color::Yellow),
                    NoticeLevel::Error => ("ERROR", Color::Red),
                };
                lines.push(Line::from(Span::styled(
                    format!("[{prefix} {code}] {message}"),
                    Style::default().fg(color).add_modifier(Modifier::BOLD),
                )));
            }
        }
    }

    let widget = Paragraph::new(lines)
        .block(
            Block::default()
                .title(" OMS Transcript [Main] ")
                .borders(Borders::ALL),
        )
        .wrap(Wrap { trim: false });
    frame.render_widget(widget, area);
}

fn render_phase2_dock(frame: &mut Frame<'_>, area: Rect, state: &TuiAppState) {
    let session = state
        .dock
        .session_id
        .map_or_else(|| "session:none".to_owned(), |id| id.to_string());
    let branch = state
        .dock
        .branch_id
        .map_or_else(|| "branch:none".to_owned(), |id| id.to_string());
    let lease = state
        .dock
        .lease_epoch
        .map_or_else(|| "lease_epoch:0".to_owned(), |epoch| epoch.to_string());

    let dock_line = Line::from(vec![
        Span::styled(
            format!(" {session} | {branch} | {lease} "),
            Style::default().fg(Color::Cyan),
        ),
        Span::raw("| "),
        Span::styled(
            state.dock.status_label.clone(),
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(format!(
            " | TSP credits: {}",
            state.dock.tsp_credits_available
        )),
    ]);

    let dock =
        Paragraph::new(dock_line).block(Block::default().title(" Dock ").borders(Borders::ALL));
    frame.render_widget(dock, area);
}

fn render_phase2_approval_modal(frame: &mut Frame<'_>, area: Rect, state: &TuiAppState) {
    let Some(modal) = &state.approval_modal else {
        return;
    };
    frame.render_widget(Clear, area);

    let req = &modal.request;
    let caps_summary = if req.requested_capabilities.is_empty() {
        "none".to_owned()
    } else {
        req.requested_capabilities
            .iter()
            .map(|capability| format!("{capability:?}"))
            .collect::<Vec<_>>()
            .join(", ")
    };

    let selected_marker = |choice: ApprovalModalSelection, label: &str| {
        if modal.selected == choice {
            Span::styled(
                format!("[> {label} <]"),
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            )
        } else {
            Span::raw(format!("[ {label} ]"))
        }
    };

    let inner_width = usize::from(area.width.saturating_sub(2));
    let inner_height = usize::from(area.height.saturating_sub(2));

    // Every row is wrapped here, so the choices can be kept visible below text of any length.
    let mut choice_rows: Vec<Line<'static>> = Vec::new();
    let mut choice_spans: Vec<Span<'static>> = Vec::new();
    let mut used = 0usize;
    for marker in [
        selected_marker(ApprovalModalSelection::ApproveOnce, "y: Approve Once"),
        selected_marker(ApprovalModalSelection::ApproveForScope, "s: Approve Scope"),
        selected_marker(ApprovalModalSelection::Deny, "n: Deny"),
    ] {
        let marker_width = marker.width();
        if used > 0 && used + 2 + marker_width > inner_width {
            choice_rows.push(Line::from(std::mem::take(&mut choice_spans)));
            used = 0;
        }
        if used > 0 {
            choice_spans.push(Span::raw("  "));
            used += 2;
        }
        choice_spans.push(marker);
        used += marker_width;
    }
    choice_rows.push(Line::from(choice_spans));

    let id_rows = approval_text_rows(
        &format!(
            "Approval ID: {} | Severity: {:?}",
            req.approval_id, req.severity
        ),
        inner_width,
    );
    let text = approval_text_rows(
        &format!("Tool: {} | {}", req.binding.tool_id, req.summary),
        inner_width,
    );
    let detail_rows = approval_text_rows(
        &format!(
            "Epochs: lease={} policy={} cap={}\nCapabilities: {caps_summary}",
            req.binding.lease_epoch.as_u64(),
            req.binding.policy_epoch.as_u64(),
            req.binding.capability_epoch.as_u64()
        ),
        inner_width,
    );

    // The request text comes first: leave out the other details when they would crowd it out.
    let body = inner_height.saturating_sub(choice_rows.len());
    let details = id_rows.len() + detail_rows.len() + 1;
    let show_details = text.len() + details <= body || details + 4 <= body;
    let text_body = if show_details { body - details } else { body };
    let overflow = text.len() > text_body;
    let visible = text_body.saturating_sub(usize::from(overflow));

    let mut lines: Vec<Line<'static>> = Vec::with_capacity(inner_height);
    if show_details {
        lines.extend(id_rows.into_iter().map(|row| {
            Line::from(Span::styled(
                row,
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ))
        }));
    }
    lines.extend(
        visible_approval_rows(state, modal, &text, visible).map(|row| Line::from(row.to_owned())),
    );
    if overflow && text_body > 0 {
        lines.push(Line::from(Span::styled(
            format!(
                "{} · pgup/pgdn scroll",
                hidden_lines_label(text.len() - visible)
            ),
            Style::default().fg(Color::Yellow),
        )));
    }
    if show_details {
        lines.extend(detail_rows.into_iter().map(Line::from));
        lines.push(Line::from(""));
    }
    lines.extend(choice_rows);

    let modal_widget = Paragraph::new(lines).block(
        Block::default()
            .title(" Trusted Approval Required [Layer] ")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::Yellow)),
    );
    frame.render_widget(modal_widget, area);
}

fn centered_rect(percent_x: u16, percent_y: u16, area: Rect) -> Rect {
    let [_, middle_row, _] = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .areas(area);
    let [_, center, _] = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .areas(middle_row);
    center
}

/// Deterministically render [`TuiAppState`] onto an in-memory `ratatui::backend::TestBackend`
/// and return the rendered cell buffer for snapshot inspection.
#[expect(
    clippy::expect_used,
    reason = "drawing to the in-memory TestBackend cannot fail"
)]
pub fn render_to_test_buffer(state: &TuiAppState, width: u16, height: u16) -> Buffer {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("in-memory TestBackend never fails");
    terminal
        .draw(|frame| render_frame(frame, state))
        .expect("in-memory draw never fails");
    terminal.backend().buffer().clone()
}

/// Deterministically render [`TuiAppState`] using the 1:1 `oh-my-soup` `AppFrame` onto an
/// in-memory `ratatui::backend::TestBackend`.
#[expect(
    clippy::expect_used,
    reason = "drawing to the in-memory TestBackend cannot fail"
)]
pub fn render_oh_my_soup_to_test_buffer(state: &TuiAppState, width: u16, height: u16) -> Buffer {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("in-memory TestBackend never fails");
    terminal
        .draw(|frame| render_oh_my_soup_frame(frame, state))
        .expect("in-memory draw never fails");
    terminal.backend().buffer().clone()
}

/// Convert a rendered `ratatui::buffer::Buffer` into a line-delimited plain string snapshot,
/// stepping cleanly past trailing reset cells of multi-width Unicode graphemes.
pub fn buffer_to_string(buf: &Buffer) -> String {
    let area = buf.area;
    let mut lines = Vec::with_capacity(area.height as usize);
    for y in 0..area.height {
        let mut row = String::with_capacity(area.width as usize);
        let mut x = 0u16;
        while x < area.width {
            if let Some(cell) = buf.cell((x, y)) {
                let sym = cell.symbol();
                row.push_str(sym);
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "a buffer cell holds one grapheme, only a few columns wide"
                )]
                let step = (UnicodeWidthStr::width(sym).max(1)) as u16;
                x = x.saturating_add(step);
            } else {
                x += 1;
            }
        }
        lines.push(row.trim_end().to_owned());
    }
    lines.join("\n")
}
