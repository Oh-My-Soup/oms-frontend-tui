//! Deterministic `ratatui` ANSI renderer for [`TuiAppState`] (RFC-0001 §4.4 Slot 6).

use crate::app::{ApprovalModalSelection, NoticeLevel, TranscriptEntry, TuiAppState};
use crate::tsp::sanitize_terminal_text;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use ratatui::{Frame, Terminal};

/// Render the full reactive [`TuiAppState`] onto a `ratatui::Frame`:
/// - `Main` region: streaming transcript + structured tool progress & `details_json`
/// - `Dock` region: session/branch/lease status bar
/// - `Layer` region: trusted approval modal overlay when active
pub fn render_frame(frame: &mut Frame<'_>, state: &TuiAppState) {
    let area = frame.area();
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(5), Constraint::Length(3)])
        .split(area);

    render_transcript(frame, chunks[0], state);
    render_dock(frame, chunks[1], state);

    if state.approval_modal.is_some() {
        let modal_rect = centered_rect(80, 60, area);
        render_approval_modal(frame, modal_rect, state);
    }
}

fn render_transcript(frame: &mut Frame<'_>, area: Rect, state: &TuiAppState) {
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
                let badge = if *completed { "Assistant" } else { "Assistant..." };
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
                    header.push_str(&format!(" - {summary}"));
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
                    for d in &tool.details_lines {
                        lines.push(Line::from(format!("    {d}")));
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

fn render_dock(frame: &mut Frame<'_>, area: Rect, state: &TuiAppState) {
    let session = state
        .dock
        .session_id
        .map(|s| s.to_string())
        .unwrap_or_else(|| "session:none".to_owned());
    let branch = state
        .dock
        .branch_id
        .map(|b| b.to_string())
        .unwrap_or_else(|| "branch:none".to_owned());
    let lease = state
        .dock
        .lease_epoch
        .map(|l| l.to_string())
        .unwrap_or_else(|| "lease_epoch:0".to_owned());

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

    let dock = Paragraph::new(dock_line).block(
        Block::default()
            .title(" Dock ")
            .borders(Borders::ALL),
    );
    frame.render_widget(dock, area);
}

fn render_approval_modal(frame: &mut Frame<'_>, area: Rect, state: &TuiAppState) {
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
            .map(|c| format!("{c:?}"))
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

    let lines = vec![
        Line::from(Span::styled(
            format!(
                "Approval ID: {} | Severity: {:?}",
                sanitize_terminal_text(&req.approval_id),
                req.severity
            ),
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(format!(
            "Tool: {} | {}",
            sanitize_terminal_text(&req.binding.tool_id),
            sanitize_terminal_text(&req.summary)
        )),
        Line::from(format!(
            "Epochs: lease={} policy={} cap={}",
            req.binding.lease_epoch.as_u64(),
            req.binding.policy_epoch.as_u64(),
            req.binding.capability_epoch.as_u64()
        )),
        Line::from(format!("Capabilities: {}", sanitize_terminal_text(&caps_summary))),
        Line::from(""),
        Line::from(vec![
            selected_marker(ApprovalModalSelection::ApproveOnce, "y: Approve Once"),
            Span::raw("  "),
            selected_marker(ApprovalModalSelection::ApproveForScope, "s: Approve Scope"),
            Span::raw("  "),
            selected_marker(ApprovalModalSelection::Deny, "n: Deny"),
        ]),
    ];

    let modal_widget = Paragraph::new(lines)
        .block(
            Block::default()
                .title(" Trusted Approval Required [Layer] ")
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Yellow)),
        )
        .wrap(Wrap { trim: false });
    frame.render_widget(modal_widget, area);
}

fn centered_rect(percent_x: u16, percent_y: u16, area: Rect) -> Rect {
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(area);
    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(vertical[1])[1]
}

/// Deterministically render [`TuiAppState`] onto an in-memory `ratatui::backend::TestBackend`
/// and return the rendered cell buffer for snapshot inspection.
pub fn render_to_test_buffer(state: &TuiAppState, width: u16, height: u16) -> Buffer {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("in-memory TestBackend never fails");
    terminal
        .draw(|frame| render_frame(frame, state))
        .expect("in-memory draw never fails");
    terminal.backend().buffer().clone()
}

/// Convert a rendered `ratatui::buffer::Buffer` into a line-delimited plain string snapshot.
pub fn buffer_to_string(buf: &Buffer) -> String {
    let area = buf.area;
    let mut lines = Vec::with_capacity(area.height as usize);
    for y in 0..area.height {
        let mut row = String::with_capacity(area.width as usize);
        for x in 0..area.width {
            if let Some(cell) = buf.cell((x, y)) {
                row.push_str(cell.symbol());
            }
        }
        lines.push(row.trim_end().to_owned());
    }
    lines.join("\n")
}
