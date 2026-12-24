//! Terminal mouse support for transcript wheel velocity, drag/double/triple-click selection,
//! copy-on-select (OSC 52 / clipboard), and clickable scrollbar (`P0-26`).
//!
//! **Security Note (`R16`)**: Mouse clicks and drags NEVER resolve or approve an active
//! `ApprovalModalState`; only wheel scrolling of long approval text is permitted.

use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use unicode_width::UnicodeWidthChar;

use crate::app::TuiAppState;

/// Maximum interval (ms) between clicks on the same cell to count as double/triple click.
const MULTI_CLICK_WINDOW_MS: u64 = 400;

/// Maximum lines per scroll wheel event under automatic velocity ramping.
const MAX_WHEEL_LINES: usize = 6;

/// Outcome of handling a terminal [`MouseEvent`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MouseDispatchOutcome {
    /// No external action required (state/selection updated locally).
    None,
    /// Selection completed on mouse-up — copy selected text via clipboard / OSC 52.
    CopySelection(String),
}

/// Smooth wheel-scroll velocity ramp matching upstream `transcript-wheel.ts`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct WheelVelocity {
    last_ms: Option<u64>,
    last_direction: i8,
    average_gap_ms: f64,
    fraction: f64,
}

impl WheelVelocity {
    /// Reset velocity state.
    pub fn reset(&mut self) {
        self.last_ms = None;
        self.last_direction = 0;
        self.average_gap_ms = 0.0;
        self.fraction = 0.0;
    }

    /// Compute lines to scroll for `direction` (`-1` up, `+1` down) at timestamp `now_ms`.
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "bounded non-negative wheel velocity computation capped at MAX_WHEEL_LINES"
    )]
    pub fn lines(&mut self, direction: i8, now_ms: u64) -> usize {
        let gap = self
            .last_ms
            .and_then(|prev| now_ms.checked_sub(prev))
            .unwrap_or(u64::MAX);
        let same_gesture = direction == self.last_direction && gap <= 200;
        self.last_direction = direction;
        self.last_ms = Some(now_ms);

        if !same_gesture {
            self.average_gap_ms = 0.0;
            self.fraction = 0.0;
            return 1;
        }
        if gap < 5 {
            return 1;
        }
        let gap_f = gap as f64;
        self.average_gap_ms = if self.average_gap_ms > 0.0 {
            f64::midpoint(self.average_gap_ms, gap_f)
        } else {
            gap_f
        };
        let speed = (100.0 / self.average_gap_ms).clamp(1.0, MAX_WHEEL_LINES as f64);
        let total = speed + self.fraction;
        let whole = total.floor() as usize;
        self.fraction = total - (whole as f64);
        whole.clamp(1, MAX_WHEEL_LINES)
    }
}

/// Cell coordinate inside the transcript viewport (`0`-indexed relative to `viewport_rect`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelectionPoint {
    pub col: u16,
    pub row: u16,
}

/// Active rectangular/stream text selection inside the visible transcript viewport.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TranscriptSelection {
    pub anchor: SelectionPoint,
    pub focus: SelectionPoint,
}

impl TranscriptSelection {
    /// Return endpoints ordered top-to-bottom, left-to-right.
    pub const fn ordered(self) -> (SelectionPoint, SelectionPoint) {
        if self.anchor.row < self.focus.row
            || (self.anchor.row == self.focus.row && self.anchor.col <= self.focus.col)
        {
            (self.anchor, self.focus)
        } else {
            (self.focus, self.anchor)
        }
    }

    /// Inclusive column range `(start_col, end_col)` selected on `row`, if any.
    pub fn col_range_for_row(self, row: u16, max_col: u16) -> Option<(u16, u16)> {
        let (start, end) = self.ordered();
        if row < start.row || row > end.row {
            return None;
        }
        let col_start = if row == start.row { start.col } else { 0 };
        let col_end = if row == end.row { end.col } else { max_col };
        (col_start <= col_end).then_some((col_start, col_end))
    }
}

/// Clickable scrollbar layout geometry computed for an overflowing transcript viewport.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScrollbarGeometry {
    pub track_x: u16,
    pub track_top: u16,
    pub track_height: u16,
    pub thumb_start: u16,
    pub thumb_size: u16,
}

impl ScrollbarGeometry {
    /// Compute scrollbar geometry for `viewport`, `scroll_offset` (0 = bottom), and `max_scroll`.
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "bounded scrollbar thumb geometry inside u16 terminal height"
    )]
    pub fn compute(viewport: Rect, scroll_offset: usize, max_scroll: usize) -> Option<Self> {
        if viewport.width < 4 || viewport.height < 2 || max_scroll == 0 {
            return None;
        }
        let track_h = usize::from(viewport.height);
        let total_rows = track_h.saturating_add(max_scroll);
        let thumb_size = ((track_h.saturating_mul(track_h)) / total_rows.max(1))
            .clamp(1, track_h.saturating_sub(1));
        let travel = track_h.saturating_sub(thumb_size);
        let top_row = max_scroll.saturating_sub(scroll_offset.min(max_scroll));
        let ratio = top_row as f64 / max_scroll.max(1) as f64;
        let thumb_start = (ratio * travel as f64).round() as usize;
        Some(Self {
            track_x: viewport.x.saturating_add(viewport.width.saturating_sub(1)),
            track_top: viewport.y,
            track_height: viewport.height,
            thumb_start: thumb_start.min(travel) as u16,
            thumb_size: thumb_size as u16,
        })
    }

    /// Map a mouse `row` click/drag on the scrollbar track to a transcript `scroll_offset`.
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "bounded scroll ratio mapped to 0..=max_scroll"
    )]
    pub fn offset_for_row(self, mouse_row: u16, max_scroll: usize) -> usize {
        let rel = mouse_row
            .saturating_sub(self.track_top)
            .min(self.track_height.saturating_sub(1));
        let denom = self.track_height.saturating_sub(1).max(1);
        let top_fraction = f64::from(rel) / f64::from(denom);
        let top_row = (top_fraction * max_scroll as f64).round() as usize;
        max_scroll.saturating_sub(top_row.min(max_scroll))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LastClick {
    point: SelectionPoint,
    time_ms: u64,
    count: u8,
}

/// Controller for mouse scrolling, clickable scrollbar, and drag/double/triple-click selection.
#[derive(Debug, Clone, Default)]
pub struct TranscriptMouseController {
    wheel: WheelVelocity,
    viewport: Rect,
    visible_rows: Vec<String>,
    selection: Option<TranscriptSelection>,
    dragging_selection: bool,
    dragging_scrollbar: bool,
    last_click: Option<LastClick>,
}

impl TranscriptMouseController {
    /// Construct a fresh mouse controller.
    pub fn new() -> Self {
        Self::default()
    }

    /// Record the latest rendered transcript viewport rectangle and visible plain-text rows.
    pub fn record_viewport(&mut self, viewport: Rect, visible_rows: Vec<String>) {
        if self.viewport.width != viewport.width {
            self.selection = None;
            self.dragging_selection = false;
        }
        self.viewport = viewport;
        self.visible_rows = visible_rows;
    }

    /// Currently active transcript selection, if any.
    pub const fn selection(&self) -> Option<TranscriptSelection> {
        self.selection
    }

    /// Clear any active highlight selection.
    pub fn clear_selection(&mut self) {
        self.selection = None;
        self.dragging_selection = false;
    }

    /// Handle one terminal [`MouseEvent`] at `now_ms`.
    pub fn handle_mouse_event(
        &mut self,
        state: &mut TuiAppState,
        event: MouseEvent,
        now_ms: u64,
    ) -> MouseDispatchOutcome {
        // R16 security invariant: while an approval prompt is open, clicks/drags NEVER interact
        // with approvals; wheel scrolling only scrolls long approval request text.
        if state.approval_modal.is_some() {
            match event.kind {
                MouseEventKind::ScrollUp => state.approval_page_up(),
                MouseEventKind::ScrollDown => state.approval_page_down(),
                _ => {}
            }
            self.clear_selection();
            self.dragging_scrollbar = false;
            return MouseDispatchOutcome::None;
        }

        // Active modal overlays and visible HostUiRequest dialogs capture focus: never scroll or
        // select the background transcript behind them.
        if state.has_active_overlay() {
            if let Some(crate::overlay::Overlay::PtyConsole(pty)) = state.overlay_mut() {
                match event.kind {
                    MouseEventKind::ScrollUp => pty.scroll_up(self.wheel.lines(-1, now_ms)),
                    MouseEventKind::ScrollDown => pty.scroll_down(self.wheel.lines(1, now_ms)),
                    _ => {}
                }
            }
            self.clear_selection();
            self.dragging_scrollbar = false;
            return MouseDispatchOutcome::None;
        }

        if state.dock.pending_host_ui.is_some() && !state.host_ui_dialog.is_hidden() {
            self.clear_selection();
            self.dragging_scrollbar = false;
            return MouseDispatchOutcome::None;
        }

        let max_scroll = state.last_max_scroll().unwrap_or(0);
        match event.kind {
            MouseEventKind::ScrollUp => {
                let lines = self.wheel.lines(-1, now_ms);
                state.scroll_up(lines);
                self.clear_selection();
                MouseDispatchOutcome::None
            }
            MouseEventKind::ScrollDown => {
                let lines = self.wheel.lines(1, now_ms);
                state.scroll_down(lines);
                self.clear_selection();
                MouseDispatchOutcome::None
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if !rect_contains(self.viewport, event.column, event.row) {
                    self.clear_selection();
                    self.dragging_scrollbar = false;
                    return MouseDispatchOutcome::None;
                }
                if let Some(bar) =
                    ScrollbarGeometry::compute(self.viewport, state.scroll_offset, max_scroll)
                {
                    if event.column == bar.track_x {
                        self.dragging_scrollbar = true;
                        self.clear_selection();
                        state.scroll_offset = bar.offset_for_row(event.row, max_scroll);
                        return MouseDispatchOutcome::None;
                    }
                }
                let point = SelectionPoint {
                    col: event.column.saturating_sub(self.viewport.x),
                    row: event.row.saturating_sub(self.viewport.y),
                };
                let click_count = match self.last_click {
                    Some(prev)
                        if prev.point == point
                            && now_ms.saturating_sub(prev.time_ms) <= MULTI_CLICK_WINDOW_MS =>
                    {
                        (prev.count % 3).saturating_add(1)
                    }
                    _ => 1,
                };
                self.last_click = Some(LastClick {
                    point,
                    time_ms: now_ms,
                    count: click_count,
                });
                self.dragging_scrollbar = false;
                self.dragging_selection = true;
                self.selection = Some(match click_count {
                    2 => self.word_selection_at(point),
                    3 => self.row_selection_at(point.row),
                    _ => TranscriptSelection {
                        anchor: point,
                        focus: point,
                    },
                });
                MouseDispatchOutcome::None
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                if self.dragging_scrollbar {
                    if let Some(bar) =
                        ScrollbarGeometry::compute(self.viewport, state.scroll_offset, max_scroll)
                    {
                        state.scroll_offset = bar.offset_for_row(event.row, max_scroll);
                    }
                    return MouseDispatchOutcome::None;
                }
                if self.dragging_selection {
                    let point = SelectionPoint {
                        col: event
                            .column
                            .saturating_sub(self.viewport.x)
                            .min(self.viewport.width.saturating_sub(1)),
                        row: event
                            .row
                            .saturating_sub(self.viewport.y)
                            .min(self.viewport.height.saturating_sub(1)),
                    };
                    if let Some(sel) = &mut self.selection {
                        sel.focus = point;
                    }
                }
                MouseDispatchOutcome::None
            }
            MouseEventKind::Up(MouseButton::Left) => {
                self.dragging_scrollbar = false;
                let was_dragging = std::mem::replace(&mut self.dragging_selection, false);
                if !was_dragging {
                    return MouseDispatchOutcome::None;
                }
                let is_multi_click = self.last_click.is_some_and(|click| click.count >= 2);
                let Some(sel) = self.selection else {
                    return MouseDispatchOutcome::None;
                };
                if !is_multi_click && sel.anchor == sel.focus {
                    self.selection = None;
                    return MouseDispatchOutcome::None;
                }
                let extracted = self.extract_selected_text(sel);
                if extracted.is_empty() {
                    MouseDispatchOutcome::None
                } else {
                    MouseDispatchOutcome::CopySelection(extracted)
                }
            }
            _ => MouseDispatchOutcome::None,
        }
    }

    fn word_selection_at(&self, point: SelectionPoint) -> TranscriptSelection {
        let Some(row_text) = self.visible_rows.get(usize::from(point.row)) else {
            return TranscriptSelection {
                anchor: point,
                focus: point,
            };
        };
        let (start_col, end_col) = word_col_bounds(row_text, point.col);
        TranscriptSelection {
            anchor: SelectionPoint {
                col: start_col,
                row: point.row,
            },
            focus: SelectionPoint {
                col: end_col,
                row: point.row,
            },
        }
    }

    fn row_selection_at(&self, row: u16) -> TranscriptSelection {
        let end_col = self
            .visible_rows
            .get(usize::from(row))
            .map_or(0, |line| display_cols(line.trim_end()).saturating_sub(1));
        TranscriptSelection {
            anchor: SelectionPoint { col: 0, row },
            focus: SelectionPoint { col: end_col, row },
        }
    }

    /// Extract the plain UTF-8 text covered by `selection` across visible rows.
    pub fn extract_selected_text(&self, selection: TranscriptSelection) -> String {
        let (start, end) = selection.ordered();
        let max_col = self.viewport.width.saturating_sub(1);
        let mut lines = Vec::new();
        for row in start.row..=end.row {
            let Some(row_text) = self.visible_rows.get(usize::from(row)) else {
                continue;
            };
            if let Some((col_start, col_end)) = selection.col_range_for_row(row, max_col) {
                let slice = slice_by_display_cols(row_text, col_start, col_end);
                lines.push(slice.trim_end().to_owned());
            }
        }
        lines.join("\n").trim_end().to_owned()
    }
}

fn rect_contains(rect: Rect, col: u16, row: u16) -> bool {
    col >= rect.x
        && col < rect.x.saturating_add(rect.width)
        && row >= rect.y
        && row < rect.y.saturating_add(rect.height)
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "terminal display column width fits in u16"
)]
fn display_cols(text: &str) -> u16 {
    let total: usize = text
        .chars()
        .map(|ch| UnicodeWidthChar::width(ch).unwrap_or(0))
        .sum();
    total.min(usize::from(u16::MAX)) as u16
}

fn slice_by_display_cols(line: &str, start_col: u16, end_col: u16) -> String {
    let mut out = String::new();
    let mut col = 0u16;
    for ch in line.chars() {
        let width = u16::try_from(UnicodeWidthChar::width(ch).unwrap_or(0)).unwrap_or(1);
        let ch_end = col.saturating_add(width.max(1)).saturating_sub(1);
        if col <= end_col && ch_end >= start_col {
            out.push(ch);
        }
        col = col.saturating_add(width);
        if col > end_col {
            break;
        }
    }
    out
}

fn word_col_bounds(line: &str, target_col: u16) -> (u16, u16) {
    let mut cells: Vec<(u16, u16, char)> = Vec::new();
    let mut col = 0u16;
    for ch in line.chars() {
        let width = u16::try_from(UnicodeWidthChar::width(ch).unwrap_or(0)).unwrap_or(0);
        let end = col.saturating_add(width.max(1)).saturating_sub(1);
        cells.push((col, end, ch));
        col = col.saturating_add(width);
    }
    let Some(hit_idx) = cells
        .iter()
        .position(|(start, end, _)| target_col >= *start && target_col <= *end)
    else {
        return (target_col, target_col);
    };
    let is_word = |ch: char| ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.' | '/');
    let hit_is_word = cells.get(hit_idx).is_some_and(|(_, _, ch)| is_word(*ch));
    let mut left = hit_idx;
    while left > 0
        && cells
            .get(left - 1)
            .is_some_and(|(_, _, ch)| is_word(*ch) == hit_is_word)
    {
        left -= 1;
    }
    let mut right = hit_idx;
    while right + 1 < cells.len()
        && cells
            .get(right + 1)
            .is_some_and(|(_, _, ch)| is_word(*ch) == hit_is_word)
    {
        right += 1;
    }
    let start_col = cells.get(left).map_or(target_col, |(st, _, _)| *st);
    let end_col = cells.get(right).map_or(target_col, |(_, en, _)| *en);
    (start_col, end_col)
}

#[cfg(test)]
mod tests {
    use crossterm::event::KeyModifiers;

    use super::*;

    fn mouse(kind: MouseEventKind, column: u16, row: u16) -> MouseEvent {
        MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        }
    }

    #[test]
    fn wheel_velocity_ramps_on_fast_spin_and_resets_on_reversal() {
        let mut vel = WheelVelocity::default();
        assert_eq!(vel.lines(-1, 1_000), 1);
        let fast = vel.lines(-1, 1_020);
        assert!(fast >= 3, "expected ramped velocity, got {fast}");
        assert_eq!(vel.lines(1, 1_040), 1, "direction reversal resets to 1");
        assert_eq!(vel.lines(1, 1_500), 1, "pause > 200ms resets to 1");
    }

    #[test]
    fn drag_double_click_triple_click_and_scrollbar_work() {
        let mut state = TuiAppState::oh_my_soup();
        state.record_transcript_layout(20, true);
        let mut ctrl = TranscriptMouseController::new();
        ctrl.record_viewport(
            Rect::new(0, 0, 40, 4),
            vec![
                "  hello world_token here".to_owned(),
                "  second line content".to_owned(),
                "  third line".to_owned(),
                "  fourth line".to_owned(),
            ],
        );

        // Double click on "world_token" (col 10) selects entire word and copies on mouse-up
        ctrl.handle_mouse_event(
            &mut state,
            mouse(MouseEventKind::Down(MouseButton::Left), 10, 0),
            100,
        );
        ctrl.handle_mouse_event(
            &mut state,
            mouse(MouseEventKind::Up(MouseButton::Left), 10, 0),
            120,
        );
        ctrl.handle_mouse_event(
            &mut state,
            mouse(MouseEventKind::Down(MouseButton::Left), 10, 0),
            200,
        );
        let outcome = ctrl.handle_mouse_event(
            &mut state,
            mouse(MouseEventKind::Up(MouseButton::Left), 10, 0),
            220,
        );
        assert_eq!(
            outcome,
            MouseDispatchOutcome::CopySelection("world_token".to_owned())
        );

        // Triple click selects entire row
        ctrl.handle_mouse_event(
            &mut state,
            mouse(MouseEventKind::Down(MouseButton::Left), 10, 0),
            300,
        );
        let triple = ctrl.handle_mouse_event(
            &mut state,
            mouse(MouseEventKind::Up(MouseButton::Left), 10, 0),
            320,
        );
        assert_eq!(
            triple,
            MouseDispatchOutcome::CopySelection("  hello world_token here".to_owned())
        );

        // Clicking top of right-edge scrollbar column (x = 39, y = 0) jumps to max_scroll (20)
        ctrl.handle_mouse_event(
            &mut state,
            mouse(MouseEventKind::Down(MouseButton::Left), 39, 0),
            600,
        );
        assert_eq!(state.scroll_offset, 20);
    }
}
