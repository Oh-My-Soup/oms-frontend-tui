//! Layout and painting of a whole frame.

use ratatui::{Frame, buffer::Buffer, layout::Rect, style::Style, text::Line};

use super::{
    approval_dialog::render_dock_approval_dialog, contract_view::render_phase2_contract_frame,
    transcript::build_oh_my_soup_transcript_lines, working_row::render_dock_working_row,
};
use crate::{
    app::TuiAppState,
    composer::{
        composer_border_color, render_composer, render_composer_in_height, render_slash_popup,
    },
    status_bar::StatusBarInput,
    tsp::sanitize_terminal_text,
};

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
