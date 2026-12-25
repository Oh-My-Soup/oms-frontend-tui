//! Tool invocation cards.

use oms_contracts::EffectLifecycleState;
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};
use unicode_width::UnicodeWidthStr;

use crate::{
    actions::ToolOutputVisibility,
    app::ToolExecutionView,
    text_layout::{clip_to_cols, display_width, expand_tabs, wrap_soft_words},
    theme::OmsTheme,
    tool_presenters::{ReadGroupCollapse, ToolLineKind, ToolPresenterRegistry},
};

/// Maximum tool body lines shown when collapsed (`Ctrl+O` expands all lines).
pub const COLLAPSED_TOOL_BODY_LIMIT: usize = 6;

/// Render a collapsed card summarizing two or more consecutive completed `read_file` tool calls.
pub(super) fn render_read_group_card(
    theme: &OmsTheme,
    group: &ReadGroupCollapse,
    width: usize,
) -> Vec<Line<'static>> {
    if width < 8 {
        return Vec::new();
    }
    let sym = theme.symbols();
    let box_g = sym.box_round;
    let bg = theme.tool_success_bg.to_ratatui();
    let border_style = Style::default().fg(theme.dim.to_ratatui()).bg(bg);
    let glyph_style = Style::default().fg(theme.success.to_ratatui()).bg(bg);
    let title_style = Style::default()
        .fg(theme.accent.to_ratatui())
        .bg(bg)
        .add_modifier(Modifier::BOLD);
    let dim_style = Style::default().fg(theme.dim.to_ratatui()).bg(bg);

    let lead = format!("{}{} ", box_g.top_left, box_g.horizontal.repeat(3));
    let lead_w = UnicodeWidthStr::width(lead.as_str());
    let right_w = UnicodeWidthStr::width(box_g.top_right);
    let max_head = width.saturating_sub(lead_w + right_w + 1);

    let headline = format!(" {}", group.summary_headline());
    let glyph_w = UnicodeWidthStr::width(sym.status_success);
    let clipped_head = clip_to_cols(&headline, max_head.saturating_sub(glyph_w));
    let head_used = glyph_w + display_width(&clipped_head) + 1;
    let fill_top = width.saturating_sub(lead_w + head_used + right_w);

    let top = Line::from(vec![
        Span::styled(lead, border_style),
        Span::styled(sym.status_success.to_owned(), glyph_style),
        Span::styled(clipped_head, title_style),
        Span::styled(" ".to_owned(), border_style),
        Span::styled(
            format!("{}{}", box_g.horizontal.repeat(fill_top), box_g.top_right),
            border_style,
        ),
    ]);

    let hint = format!(
        " {} collapsed reads {}ctrl+o: Expand{} ",
        group.entry_indices.len(),
        sym.bracket_left,
        sym.bracket_right
    );
    let foot_lead = format!("{}{}", box_g.bottom_left, box_g.horizontal.repeat(3));
    let foot_lead_w = UnicodeWidthStr::width(foot_lead.as_str());
    let foot_right_w = UnicodeWidthStr::width(box_g.bottom_right);
    let foot_clipped = clip_to_cols(&hint, width.saturating_sub(foot_lead_w + foot_right_w));
    let fill_bot = width.saturating_sub(foot_lead_w + display_width(&foot_clipped) + foot_right_w);
    let bottom = Line::from(vec![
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
    ]);

    vec![top, bottom]
}

/// Render a tool invocation card in the rounded `oh-my-soup` `tools/frame.ts` look using
/// [`ToolPresenterRegistry`] line classification while preserving exact Wave 1 card geometry.
pub(super) fn render_tool_card(
    theme: &OmsTheme,
    presenters: &ToolPresenterRegistry,
    tool: &ToolExecutionView,
    expanded: bool,
    visibility: ToolOutputVisibility,
    now_ms: u64,
    width: usize,
) -> Vec<Line<'static>> {
    if width < 8 {
        return Vec::new();
    }

    let sym = theme.symbols();
    let box_g = sym.box_round;
    let is_active = tool.is_pending();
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
    } else if tool.state == EffectLifecycleState::Cancelled {
        (theme.tool_pending_bg, sym.status_warning, theme.warning)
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

    // An outcome is announced before its details arrive.
    let summary = expand_tabs(
        tool.terminal_summary
            .as_deref()
            .unwrap_or(match tool.state {
                EffectLifecycleState::Completed | EffectLifecycleState::Recorded => "completed",
                EffectLifecycleState::Failed => "failed",
                EffectLifecycleState::Denied => "denied",
                EffectLifecycleState::Cancelled => "cancelled",
                EffectLifecycleState::OutcomeUnknown => "outcome unknown",
                _ => "running",
            }),
    );

    let mut top_spans = vec![Span::styled(lead, border_style)];
    let mut head_used = 0usize;

    let gw = UnicodeWidthStr::width(glyph_str);
    if head_used + gw <= max_head {
        top_spans.push(Span::styled(glyph_str.to_owned(), glyph_style));
        head_used += gw;
    }
    let name_part = clip_to_cols(
        &format!(" {}", tool.tool_name.replace('\n', " ")),
        max_head.saturating_sub(head_used),
    );
    head_used += display_width(&name_part);
    top_spans.push(Span::styled(name_part, title_style));
    let summary_width = 1 + display_width(&summary);
    let summary_fits = !summary.contains('\n') && head_used + summary_width <= max_head;
    if summary_fits {
        top_spans.push(Span::styled(format!(" {summary}"), summary_style));
        head_used += summary_width;
    }
    top_spans.push(Span::styled(" ".to_owned(), border_style));
    head_used += 1;

    let fill_top = width.saturating_sub(lead_w + head_used + right_w);
    top_spans.push(Span::styled(
        format!("{}{}", box_g.horizontal.repeat(fill_top), box_g.top_right),
        border_style,
    ));

    let mut rows = vec![Line::from(top_spans)];

    let inner = width.saturating_sub(4).max(1);
    let row_limit = match visibility {
        ToolOutputVisibility::Hidden => 0,
        ToolOutputVisibility::Expanded => usize::MAX,
        ToolOutputVisibility::Collapsed => {
            if expanded {
                usize::MAX
            } else {
                COLLAPSED_TOOL_BODY_LIMIT
            }
        }
    };
    let mut body = BodyRows {
        shown: Vec::new(),
        total: 0,
        limit: row_limit,
    };
    if !summary_fits {
        for line in summary.split('\n') {
            for row in wrap_soft_words(line, inner, inner) {
                body.add(&row);
            }
        }
    }
    let progress_suffix = match (tool.bytes_processed, tool.total_bytes) {
        (Some(done), Some(total)) => format!(" ({done}/{total} bytes)"),
        (Some(done), None) => format!(" ({done} bytes)"),
        _ => String::new(),
    };
    for msg in &tool.progress_messages {
        body.add(msg);
        body.append_to_last(&progress_suffix);
    }
    for text in tool.output_text.iter().chain(&tool.details_lines) {
        body.add(text);
    }
    for art in &tool.artifacts {
        body.add(&format!("artifact: {art}"));
    }
    let hidden_count = body.total - body.shown.len();

    let presented = presenters.present(tool, theme);
    for body_line in &body.shown {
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
            let fg = presented
                .body_lines
                .iter()
                .find(|row| row.text == *body_line)
                .map_or(theme.tool_output, |row| match row.kind {
                    ToolLineKind::Added => theme.tool_diff_added,
                    ToolLineKind::Removed => theme.tool_diff_removed,
                    ToolLineKind::HunkHeader | ToolLineKind::Path => theme.border_accent,
                    ToolLineKind::Accent => theme.accent,
                    ToolLineKind::Success => theme.success,
                    ToolLineKind::Warning => theme.warning,
                    ToolLineKind::Error => theme.error,
                    ToolLineKind::Dim => theme.dim,
                    ToolLineKind::Normal | ToolLineKind::Code => theme.tool_output,
                });
            Style::default().fg(fg.to_ratatui()).bg(bg)
        };

        let clipped = clip_to_cols(body_line, inner);
        let cw = display_width(&clipped);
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
        let cw = display_width(&clipped);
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

/// The rows of the card body, of which at most `limit` are kept.
struct BodyRows {
    shown: Vec<String>,
    total: usize,
    limit: usize,
}

impl BodyRows {
    fn add(&mut self, text: &str) {
        for line in text.split('\n') {
            self.total += 1;
            if self.shown.len() < self.limit {
                self.shown.push(expand_tabs(line).into_owned());
            }
        }
    }

    /// Add `suffix` to the row that was added last, if it is shown.
    fn append_to_last(&mut self, suffix: &str) {
        if self.shown.len() == self.total {
            if let Some(last) = self.shown.last_mut() {
                last.push_str(suffix);
            }
        }
    }
}
