//! Phase 2 contract view (preserves untouched `TuiAppState::new()` snapshots).

use oms_contracts::wide_authority_notice;
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
};

use super::approval_dialog::{approval_text_rows, hidden_lines_label, visible_approval_rows};
use crate::app::{ApprovalModalSelection, NoticeLevel, TranscriptEntry, TuiAppState};

pub(super) fn render_phase2_contract_frame(frame: &mut Frame<'_>, state: &TuiAppState) {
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
                    NoticeLevel::Info => ("INFO", Color::Cyan),
                    NoticeLevel::Success => ("OK", Color::Green),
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

    let title = wide_authority_notice(&req.requested_capabilities).map_or_else(
        || " Trusted Approval Required [Layer] ".to_owned(),
        |notice| format!(" {notice} · Trusted Approval Required [Layer] "),
    );
    let modal_widget = Paragraph::new(lines).block(
        Block::default()
            .title(title)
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
