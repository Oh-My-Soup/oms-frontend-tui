//! Rendering for the composable multi-slot [`DockHud`] (`TodoHud`, `SubagentHud`,
//! `JobLines`, `TangentsHud`, `CustomWidgetSlot`) and visible mid-turn [`SteeringQueue`] widget.

use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

use crate::{
    app::TuiAppState,
    dock_hud::{DockSlotKind, JobStatus, SubagentStatus},
    steering::SteeringKind,
    text_layout::clip_to_cols,
    theme::{OmsTheme, SymbolPreset},
    tsp::sanitize_single_line,
};

/// Render all visible composable dock HUD slots and the pending steering/follow-up queue
/// directly above the composer.
pub(super) fn render_dock_hud(
    theme: &OmsTheme,
    state: &TuiAppState,
    width: usize,
) -> Vec<Line<'static>> {
    if width < 8 || !state.dock_hud.has_visible_content(&state.steering_queue) {
        return Vec::new();
    }

    let mut lines = Vec::new();
    for slot_kind in state.dock_hud.slot_order() {
        if state.dock_hud.collapsed && *slot_kind != DockSlotKind::SteeringQueue {
            continue;
        }
        match slot_kind {
            DockSlotKind::Todo => lines.extend(render_todo_slot(theme, state, width)),
            DockSlotKind::Subagents => lines.extend(render_subagent_slot(theme, state, width)),
            DockSlotKind::Jobs => lines.extend(render_jobs_slot(theme, state, width)),
            DockSlotKind::Tangents => lines.extend(render_tangents_slot(theme, state, width)),
            DockSlotKind::Custom(slot_id) => {
                lines.extend(render_custom_slot(theme, state, slot_id, width));
            }
            DockSlotKind::SteeringQueue => {
                lines.extend(render_steering_queue_widget(theme, state, width));
            }
        }
    }
    lines
}

fn render_todo_slot(theme: &OmsTheme, state: &TuiAppState, width: usize) -> Vec<Line<'static>> {
    let hud = &state.dock_hud.todos;
    if !hud.visible || hud.is_empty() {
        return Vec::new();
    }
    let term_bg = theme.terminal_bg.to_ratatui();
    let ascii = theme.symbol_preset == SymbolPreset::Ascii;
    let done = hud.completed_count();
    let total = hud.items().len();
    let active_text = hud.active_item().map_or_else(
        || "all done".to_owned(),
        |item| format!("{} {}", item.status.badge(ascii), item.label),
    );
    let header = clip_to_cols(&format!("  Tasks {done}/{total} · {active_text}"), width);
    vec![Line::from(Span::styled(
        header,
        Style::default().fg(theme.accent.to_ratatui()).bg(term_bg),
    ))]
}

fn render_subagent_slot(theme: &OmsTheme, state: &TuiAppState, width: usize) -> Vec<Line<'static>> {
    let hud = &state.dock_hud.subagents;
    if !hud.visible || hud.is_empty() {
        return Vec::new();
    }
    let term_bg = theme.terminal_bg.to_ratatui();
    let sym = theme.symbols();
    let mut out = Vec::new();
    for entry in hud.entries().iter().take(3) {
        let (glyph, color) = match entry.status {
            SubagentStatus::Running => (sym.spinner_at(state.chrome.now_ms), theme.accent),
            SubagentStatus::Waiting => (sym.status_pending, theme.warning),
            SubagentStatus::Completed => (sym.status_success, theme.success),
            SubagentStatus::Failed => (sym.status_error, theme.error),
        };
        let text = clip_to_cols(
            &format!(
                "  {glyph} subagent {} ({}) · {}s",
                entry.role, entry.model, entry.elapsed_secs
            ),
            width,
        );
        out.push(Line::from(Span::styled(
            text,
            Style::default().fg(color.to_ratatui()).bg(term_bg),
        )));
    }
    out
}

fn render_jobs_slot(theme: &OmsTheme, state: &TuiAppState, width: usize) -> Vec<Line<'static>> {
    let hud = &state.dock_hud.jobs;
    if !hud.visible || hud.is_empty() {
        return Vec::new();
    }
    let term_bg = theme.terminal_bg.to_ratatui();
    let sym = theme.symbols();
    let mut out = Vec::new();
    for job in hud.jobs().iter().take(3) {
        let (glyph, color) = match job.status {
            JobStatus::Running => (sym.spinner_at(state.chrome.now_ms), theme.accent),
            JobStatus::Queued => (sym.status_pending, theme.muted),
            JobStatus::Done => (sym.status_success, theme.success),
            JobStatus::Failed => (sym.status_error, theme.error),
        };
        let progress = job
            .progress
            .as_deref()
            .map_or_else(String::new, |msg| format!(" · {msg}"));
        let line = clip_to_cols(
            &format!(
                "  {glyph} job [{}] {}{progress} ({}s)",
                job.job_id, job.command, job.elapsed_secs
            ),
            width,
        );
        out.push(Line::from(Span::styled(
            line,
            Style::default().fg(color.to_ratatui()).bg(term_bg),
        )));
    }
    out
}

fn render_tangents_slot(theme: &OmsTheme, state: &TuiAppState, width: usize) -> Vec<Line<'static>> {
    let hud = &state.dock_hud.tangents;
    if !hud.visible || hud.is_empty() {
        return Vec::new();
    }
    let term_bg = theme.terminal_bg.to_ratatui();
    let mut out = Vec::new();
    for tangent in hud.entries().iter().take(2) {
        let line = clip_to_cols(
            &format!("  /btw [{}] {}", tangent.status, tangent.question),
            width,
        );
        out.push(Line::from(Span::styled(
            line,
            Style::default().fg(theme.btw_mode.to_ratatui()).bg(term_bg),
        )));
    }
    out
}

fn render_custom_slot(
    theme: &OmsTheme,
    state: &TuiAppState,
    slot_id: &str,
    width: usize,
) -> Vec<Line<'static>> {
    let Some(slot) = state
        .dock_hud
        .custom_slots()
        .iter()
        .find(|item| item.slot_id == slot_id && item.visible)
    else {
        return Vec::new();
    };
    if slot.lines.is_empty() {
        return Vec::new();
    }
    let term_bg = theme.terminal_bg.to_ratatui();
    let mut out = Vec::new();
    let clean_title = sanitize_single_line(&slot.title);
    if !clean_title.is_empty() {
        out.push(Line::from(Span::styled(
            clip_to_cols(&format!("  {clean_title}"), width),
            Style::default()
                .fg(theme.border_accent.to_ratatui())
                .bg(term_bg)
                .add_modifier(Modifier::BOLD),
        )));
    }
    for row in slot
        .lines
        .iter()
        .take(3.min(crate::dock_hud::MAX_CUSTOM_WIDGET_LINES))
    {
        let clean_row = sanitize_single_line(row);
        out.push(Line::from(Span::styled(
            clip_to_cols(&format!("    {clean_row}"), width),
            Style::default().fg(theme.muted.to_ratatui()).bg(term_bg),
        )));
    }
    out
}

/// Render the visible mid-turn steering (`Ctrl+Enter`) and follow-up (`Ctrl+Q`) queue widget
/// directly above the composer, including the `Alt+Up` dequeue hint.
pub(super) fn render_steering_queue_widget(
    theme: &OmsTheme,
    state: &TuiAppState,
    width: usize,
) -> Vec<Line<'static>> {
    if state.steering_queue.is_empty() {
        return Vec::new();
    }
    let term_bg = theme.terminal_bg.to_ratatui();
    let ascii = theme.symbol_preset == SymbolPreset::Ascii;
    let heading_style = Style::default()
        .fg(theme.accent.to_ratatui())
        .bg(term_bg)
        .add_modifier(Modifier::BOLD);
    let item_style = Style::default().fg(theme.muted.to_ratatui()).bg(term_bg);
    let hint_style = Style::default().fg(theme.dim.to_ratatui()).bg(term_bg);

    let mut lines = Vec::new();
    for kind in [SteeringKind::Steer, SteeringKind::FollowUp] {
        let group: Vec<&str> = state
            .steering_queue
            .items()
            .iter()
            .filter(|msg| msg.kind == kind)
            .map(|msg| msg.text.as_str())
            .collect();
        if group.is_empty() {
            continue;
        }
        lines.push(Line::from(Span::styled(
            clip_to_cols(&format!("  {} · {}", kind.label(), group.len()), width),
            heading_style,
        )));
        for (idx, text) in group.iter().enumerate().take(4) {
            let preview = sanitize_single_line(text);
            lines.push(Line::from(Span::styled(
                clip_to_cols(&format!("    {}. {preview}", idx + 1), width),
                item_style,
            )));
        }
        if group.len() > 4 {
            lines.push(Line::from(Span::styled(
                clip_to_cols(&format!("    … +{} more queued", group.len() - 4), width),
                hint_style,
            )));
        }
    }

    let elbow = if ascii { "`-" } else { "└" };
    let dequeue_label = state
        .keybindings
        .bindings_for(crate::keybindings::KeyActionId::AppMessageDequeue)
        .first()
        .map_or_else(
            || "Alt+Up".to_owned(),
            |chord| sanitize_single_line(&chord.display_label()),
        );
    lines.push(Line::from(Span::styled(
        clip_to_cols(
            &format!("  {elbow} {dequeue_label} to dequeue & edit"),
            width,
        ),
        hint_style,
    )));
    lines
}
