//! Rendering into in-memory buffers for snapshots.

use ratatui::{Terminal, backend::TestBackend, buffer::Buffer};
use unicode_width::UnicodeWidthStr;

use super::{render_frame, render_oh_my_soup_frame};
use crate::app::TuiAppState;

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
