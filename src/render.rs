//! Deterministic `ratatui` ANSI renderer for [`TuiAppState`](crate::TuiAppState) supporting both
//! 1:1 graphical `oh-my-soup` `AppFrame` parity and Phase 2 contract region views.

mod approval_dialog;
mod cache;
mod code_highlight;
mod contract_view;
mod frame;
mod host_ui_dialog;
mod markdown;
mod overlay_views;
mod palette;
mod panel;
mod pty_console;
mod session_picker;
mod settings_panel;
mod snapshot;
mod tool_card;
mod transcript;
mod working_row;

pub(crate) use self::palette::reduce_to_256_colors;
pub use self::{
    frame::{render_frame, render_oh_my_soup_frame},
    session_picker::format_age,
    snapshot::{buffer_to_string, render_oh_my_soup_to_test_buffer, render_to_test_buffer},
    tool_card::COLLAPSED_TOOL_BODY_LIMIT,
};
