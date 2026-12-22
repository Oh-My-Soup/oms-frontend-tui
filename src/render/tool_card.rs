//! Tool invocation cards.

use oms_contracts::EffectLifecycleState;
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};
use unicode_width::UnicodeWidthStr;

use crate::{app::ToolExecutionView, text_layout::clip_to_cols, theme::OmsTheme};

/// Maximum tool body lines shown when collapsed (`Ctrl+O` expands all lines).
pub const COLLAPSED_TOOL_BODY_LIMIT: usize = 6;

/// Render a tool invocation card in the rounded `oh-my-soup` `tools/frame.ts` look:
/// `╭─── <glyph> <tool_name> <summary> ───╮`, filled `#1d2129`/`#161a1f`/`#291d1d`,
/// `+` green / `-` red unified diff coloring, and collapsed `… N more lines ⟦ctrl+o: Expand⟧` hint.
pub(super) fn render_tool_card(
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
