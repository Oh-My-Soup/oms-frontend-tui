//! Layout and painting of a whole frame.

use ratatui::{
    Frame,
    buffer::Buffer,
    layout::Rect,
    style::{Modifier, Style},
    text::Line,
};

use super::{
    approval_dialog::render_dock_approval_dialog,
    contract_view::render_phase2_contract_frame,
    dock_hud::render_dock_hud,
    host_ui_dialog::render_host_ui_dialog,
    markdown_inline::RenderedHyperlink,
    panel::{PanelRows, render_panel},
    pty_console::render_pty_console,
    transcript::render_visible_transcript,
    working_row::render_dock_working_row,
};
use crate::{
    app::TuiAppState,
    composer::{
        RenderedComposer, composer_border_color, render_completion_popup,
        render_composer_in_height_with_status,
    },
    status_bar::StatusBarInput,
    terminal_loop::{ScrollbarGeometry, TranscriptSelection},
    text_layout::display_width,
    theme::OmsTheme,
    tsp::sanitize_terminal_text,
};

/// Layout metrics captured while painting a frame, used by [`crate::TranscriptMouseController`]
/// and post-draw terminal OSC 8 hyperlink emission.
#[derive(Debug, Clone, Default)]
pub struct FrameLayoutMetrics {
    pub transcript_rect: Rect,
    pub visible_transcript_rows: Vec<String>,
    /// Visible Markdown hyperlinks painted in `transcript_rect` with pre-encoded OSC 8 payloads.
    pub hyperlinks: Vec<RenderedHyperlink>,
    /// Terminal cursor coordinates set during this frame, if any.
    pub cursor_pos: Option<(u16, u16)>,
}

/// Rows the approval dialog may take even when that hides the composer.
const APPROVAL_MIN_ROWS: usize = 8;

/// Rows a panel may take even when that hides the composer.
const PANEL_MIN_ROWS: usize = 10;

/// On a tall terminal, a panel leaves a third of the rows to the transcript once it has this many.
const PANEL_COMFORTABLE_ROWS: usize = 26;

/// Most rows a long draft can keep from the approval dialog or a panel. The composer takes no
/// input then.
const IDLE_COMPOSER_ROWS: usize = 4;

/// The rows below the transcript.
struct BottomRows {
    popup: Vec<Line<'static>>,
    dock: Vec<Line<'static>>,
    /// How many rows of `dock` are drawn. An approval dialog or a panel keeps its first rows, the
    /// progress row its last ones.
    dock_height: usize,
    keeps_first_rows: bool,
    /// Column and row of the cursor in the dock.
    dock_cursor: Option<(usize, usize)>,
    composer: RenderedComposer,
    composer_height: usize,
}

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
/// - `Dock` region above composer (rounded `ApprovalDialog`, open panel or `Working…` 3-tier shimmer row)
/// - `Composer` anchored at bottom (all 8 shapes + powerline top-border status bar & context gauge)
/// - Optional `/` Slash-Command Completion Popup directly underneath the composer.
pub fn render_oh_my_soup_frame(frame: &mut Frame<'_>, state: &TuiAppState) {
    let _ = render_oh_my_soup_frame_with_metrics(frame, state, None);
}

/// Render [`TuiAppState`] with optional active mouse text selection and return layout metrics
/// (transcript rectangle and plain visible rows) for mouse selection & scrollbar hit-testing.
#[expect(
    clippy::cast_possible_truncation,
    reason = "every row height and offset is bounded by area.height, which is a u16"
)]
pub fn render_oh_my_soup_frame_with_metrics(
    frame: &mut Frame<'_>,
    state: &TuiAppState,
    selection: Option<TranscriptSelection>,
) -> FrameLayoutMetrics {
    let area = frame.area();
    if area.width == 0 || area.height == 0 {
        return FrameLayoutMetrics::default();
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
        approval: state.chrome.approval,
        elapsed_secs,
        now_ms: state.chrome.now_ms,
        unused_gauge_color: border_rgb,
    };

    let panel_open = state.has_active_overlay();
    let active_host_ui = state
        .dock
        .pending_host_ui
        .as_ref()
        .filter(|_| !state.host_ui_dialog.is_hidden());
    let bottom = if awaiting_approval {
        // R16 security invariant: when an Approval Dialog is active and capturing
        // physical keyboard shortcuts (`y`/`s`/`n`/`Enter`/`Esc`), it is the only thing in the
        // dock, and its height is reserved BEFORE the composer rows so tiny terminals (e.g. 4x4)
        // never hide the active approval prompt behind a panel, HostUiRequest, composer or popup.
        lay_out_dock_first(
            &theme,
            state,
            &status_input,
            [width, total_height],
            APPROVAL_MIN_ROWS,
            |budget| PanelRows {
                lines: render_dock_approval_dialog(&theme, state, width, budget),
                cursor: None,
            },
        )
    } else if panel_open {
        let comfortable = (total_height * 2 / 3).max(PANEL_COMFORTABLE_ROWS);
        lay_out_dock_first(
            &theme,
            state,
            &status_input,
            [width, total_height],
            PANEL_MIN_ROWS,
            |budget| render_panel(&theme, state, width, budget.min(comfortable)),
        )
    } else if let Some(host_req) = active_host_ui {
        lay_out_dock_first(
            &theme,
            state,
            &status_input,
            [width, total_height],
            APPROVAL_MIN_ROWS,
            |budget| PanelRows {
                lines: render_host_ui_dialog(
                    &theme,
                    host_req,
                    &state.host_ui_dialog,
                    width,
                    budget,
                ),
                cursor: None,
            },
        )
    } else {
        lay_out_composer_first(
            &theme,
            state,
            &status_input,
            [width, total_height],
            turn_running,
        )
    };
    let popup_h = bottom.popup.len().min(total_height);
    let dock_h = bottom.dock_height;
    let composer_h = bottom.composer_height;

    // 4. Shell transcript takes remaining top rows
    let transcript_h = total_height.saturating_sub(popup_h + composer_h + dock_h);
    let mut metrics = FrameLayoutMetrics::default();

    if transcript_h > 0 {
        let (transcript_lines, visible_links) =
            render_visible_transcript(&theme, state, width, transcript_h);
        let transcript_rect = Rect::new(area.x, area.y, area.width, transcript_h as u16);
        metrics.transcript_rect = transcript_rect;
        metrics.visible_transcript_rows =
            transcript_lines.iter().map(ToString::to_string).collect();
        render_raw_lines(frame.buffer_mut(), transcript_rect, &transcript_lines);
        if let Some(sel) = selection {
            apply_selection_highlight(frame.buffer_mut(), transcript_rect, sel);
        }
        let mut scrollbar_col: Option<u16> = None;
        if state.chrome.mouse_capture {
            if let Some(max_scroll) = state.last_max_scroll() {
                if let Some(bar) =
                    ScrollbarGeometry::compute(transcript_rect, state.scroll_offset, max_scroll)
                {
                    paint_scrollbar(frame.buffer_mut(), &theme, bar);
                    scrollbar_col = Some(bar.track_x);
                }
            }
        }
        let usable_right = scrollbar_col.unwrap_or_else(|| area.x.saturating_add(area.width));
        for link in visible_links {
            let link_width = display_width(&link.label);
            if link_width == 0 || link.line_idx >= transcript_h {
                continue;
            }
            let Ok(rel_col) = u16::try_from(link.col) else {
                continue;
            };
            let Ok(label_cols) = u16::try_from(link_width) else {
                continue;
            };
            let abs_col = transcript_rect.x.saturating_add(rel_col);
            let abs_row = transcript_rect.y.saturating_add(link.line_idx as u16);
            if abs_col.saturating_add(label_cols) <= usable_right {
                metrics.hyperlinks.push(RenderedHyperlink {
                    col: abs_col,
                    row: abs_row,
                    label: link.label,
                    url: link.url,
                    id: link.id,
                    osc8: link.osc8,
                });
            }
        }
    } else {
        state.record_hidden_transcript();
    }

    let mut cur_y = area.y + transcript_h as u16;

    if dock_h > 0 {
        let dock_rect = Rect::new(area.x, cur_y, area.width, dock_h as u16);
        #[expect(
            clippy::indexing_slicing,
            reason = "dock_h is capped at bottom.dock.len() and start never exceeds it"
        )]
        let slice = if bottom.keeps_first_rows {
            &bottom.dock[..dock_h]
        } else {
            let start = bottom.dock.len().saturating_sub(dock_h);
            &bottom.dock[start..]
        };
        render_raw_lines(frame.buffer_mut(), dock_rect, slice);
        if let Some((col, row)) = bottom.dock_cursor {
            if col < width && row < dock_h {
                let pos = (dock_rect.x + col as u16, dock_rect.y + row as u16);
                frame.set_cursor_position(pos);
                metrics.cursor_pos = Some(pos);
            }
        }
        cur_y += dock_h as u16;
    }

    if composer_h > 0 {
        let comp_rect = Rect::new(area.x, cur_y, area.width, composer_h as u16);
        #[expect(
            clippy::indexing_slicing,
            reason = "composer_h is capped at bottom.composer.lines.len()"
        )]
        let comp_lines = &bottom.composer.lines[..composer_h];
        render_raw_lines(frame.buffer_mut(), comp_rect, comp_lines);
        if !awaiting_approval && !panel_open && active_host_ui.is_none() {
            if let Some((cx, cy)) = bottom.composer.cursor_pos {
                if (cy as usize) < composer_h && cx < comp_rect.width {
                    let pos = (comp_rect.x + cx, comp_rect.y + cy);
                    frame.set_cursor_position(pos);
                    metrics.cursor_pos = Some(pos);
                }
            }
        }
        cur_y += composer_h as u16;
    }

    if popup_h > 0 {
        let popup_rect = Rect::new(area.x, cur_y, area.width, popup_h as u16);
        #[expect(
            clippy::indexing_slicing,
            reason = "popup_h is capped at bottom.popup.len()"
        )]
        let popup_slice = &bottom.popup[..popup_h];
        render_raw_lines(frame.buffer_mut(), popup_rect, popup_slice);
    }

    metrics
}

fn apply_selection_highlight(buf: &mut Buffer, rect: Rect, selection: TranscriptSelection) {
    let max_col = rect.width.saturating_sub(1);
    for rel_row in 0..rect.height {
        let Some((col_start, col_end)) = selection.col_range_for_row(rel_row, max_col) else {
            continue;
        };
        let abs_y = rect.y.saturating_add(rel_row);
        for rel_col in col_start..=col_end.min(max_col) {
            let abs_x = rect.x.saturating_add(rel_col);
            if let Some(cell) = buf.cell_mut((abs_x, abs_y)) {
                cell.modifier.insert(Modifier::REVERSED);
            }
        }
    }
}

fn paint_scrollbar(buf: &mut Buffer, theme: &OmsTheme, bar: ScrollbarGeometry) {
    let term_bg = theme.terminal_bg.to_ratatui();
    let track_style = Style::default()
        .fg(theme.border_muted.to_ratatui())
        .bg(term_bg);
    let thumb_style = Style::default().fg(theme.accent.to_ratatui()).bg(term_bg);
    for rel_row in 0..bar.track_height {
        let abs_y = bar.track_top.saturating_add(rel_row);
        let in_thumb =
            rel_row >= bar.thumb_start && rel_row < bar.thumb_start.saturating_add(bar.thumb_size);
        if let Some(cell) = buf.cell_mut((bar.track_x, abs_y)) {
            cell.set_symbol(if in_thumb { "█" } else { "│" });
            cell.set_style(if in_thumb { thumb_style } else { track_style });
        }
    }
}

/// Give the dock the rows that it needs, and the composer the rest. The draft gets no keys then.
fn lay_out_dock_first(
    theme: &OmsTheme,
    state: &TuiAppState,
    status_input: &StatusBarInput<'_>,
    [width, height]: [usize; 2],
    min_dock_rows: usize,
    draw_dock: impl FnOnce(usize) -> PanelRows,
) -> BottomRows {
    let live_meta = state.live_status_metadata();
    let draw_composer = |budget: usize| {
        render_composer_in_height_with_status(
            theme,
            state.chrome.composer_shape,
            &state.composer,
            status_input,
            width,
            Some(budget),
            state.chrome.status_bar_preset,
            &state.status_segments,
            &live_meta,
        )
    };
    let wanted_by_composer = draw_composer(IDLE_COMPOSER_ROWS).lines.len();
    let dock_budget = height
        .saturating_sub(wanted_by_composer)
        .max(height.min(min_dock_rows));
    let dock = draw_dock(dock_budget);
    let dock_height = dock.lines.len().min(height);
    let composer_budget = height.saturating_sub(dock_height);
    let composer = draw_composer(composer_budget);
    BottomRows {
        popup: Vec::new(),
        dock: dock.lines,
        dock_height,
        keeps_first_rows: true,
        dock_cursor: dock.cursor,
        composer_height: composer.lines.len().min(composer_budget),
        composer,
    }
}

/// Give the composer the rows that its draft needs, next to the popup and the progress row.
fn lay_out_composer_first(
    theme: &OmsTheme,
    state: &TuiAppState,
    status_input: &StatusBarInput<'_>,
    [width, height]: [usize; 2],
    turn_running: bool,
) -> BottomRows {
    // 1. Unified completion popup (`/`, `/skill:`, `@` mentions, `#` actions/refs, `:emoji:`)
    let max_popup = height.saturating_sub(4).min(8);
    let popup = if max_popup > 0 {
        render_completion_popup(theme, state, width, max_popup)
    } else {
        Vec::new()
    };
    let popup_h = popup.len().min(height);

    // 2. Dock (Composable DockHud + Steering Queue, Working shimmer row, minimized PTY chip,
    //    hidden HostUi indicator, or Vim `:` command line)
    let mut dock = render_dock_hud(theme, state, width);
    if turn_running {
        dock.extend(render_dock_working_row(theme, state, width));
    }
    if let Some(cmd_line) = state.vim.command_line() {
        dock.push(Line::from(ratatui::text::Span::styled(
            format!(":{cmd_line}"),
            Style::default()
                .fg(theme.accent.to_ratatui())
                .bg(theme.terminal_bg.to_ratatui())
                .add_modifier(Modifier::BOLD),
        )));
    }
    if let Some(pty) = state.background_pty() {
        dock.extend(render_pty_console(theme, pty, width, 1).lines);
    } else if let Some(crate::overlay::Overlay::PtyConsole(pty)) = state.overlay() {
        if pty.is_minimized() {
            dock.extend(render_pty_console(theme, pty, width, 1).lines);
        }
    }
    if let Some(host_req) = state.dock.pending_host_ui.as_ref() {
        if state.host_ui_dialog.is_hidden() {
            dock.extend(render_host_ui_dialog(
                theme,
                host_req,
                &state.host_ui_dialog,
                width,
                1,
            ));
        }
    }
    let dock_reserve = if height >= popup_h + dock.len() + 3 {
        dock.len()
    } else {
        0
    };

    // 3. Composer with caret-tracking viewport
    let composer_budget = height.saturating_sub(popup_h + dock_reserve);
    let live_meta = state.live_status_metadata();
    let composer = render_composer_in_height_with_status(
        theme,
        state.chrome.composer_shape,
        &state.composer,
        status_input,
        width,
        Some(composer_budget),
        state.chrome.status_bar_preset,
        &state.status_segments,
        &live_meta,
    );
    let composer_height = composer.lines.len().min(composer_budget);
    let dock_budget = height.saturating_sub(popup_h + composer_height);
    BottomRows {
        popup,
        dock_height: dock.len().min(dock_budget),
        dock,
        keeps_first_rows: false,
        dock_cursor: None,
        composer,
        composer_height,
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
