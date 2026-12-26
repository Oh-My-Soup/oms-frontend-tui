//! Deterministic `ratatui` ANSI renderer for [`TuiAppState`](crate::TuiAppState) supporting both
//! 1:1 graphical `oh-my-soup` `AppFrame` parity and Phase 2 contract region views.

mod approval_dialog;
mod cache;
mod code_grammars;
mod code_highlight;
mod contract_view;
mod dock_hud;
mod frame;
mod host_ui_dialog;
mod markdown;
mod markdown_inline;
mod markdown_math;
mod markdown_mermaid;
mod markdown_table;
mod options;
mod overlay_views;
mod palette;
mod panel;
mod rich_overlays;
mod secret_prompt;
mod session_picker;
mod settings_panel;
mod snapshot;
mod tool_card;
mod transcript;
mod working_row;

pub use self::{
    code_grammars::{CodeLanguage, LexerState, SyntaxTokenKind, tokenize_code_line},
    frame::{
        FrameLayoutMetrics, render_frame, render_oh_my_soup_frame,
        render_oh_my_soup_frame_with_metrics,
    },
    markdown_inline::{
        RenderedHyperlink, encode_osc8_hyperlink, strip_osc8_hyperlinks, write_osc8_hyperlinks,
    },
    markdown_math::{MAX_LATEX_MATH_DEPTH, format_latex_math},
    options::{
        DEFAULT_RENDER_FPS, DEFAULT_SPINNER_INTERVAL_MS, MAX_PREPAINT_OVERLAYS, MAX_RENDER_FPS,
        MAX_SPINNER_INTERVAL_MS, MIN_RENDER_FPS, MIN_SPINNER_INTERVAL_MS, MotionMode, PrepaintArgv,
        PrepaintMode, REDUCED_SPINNER_INTERVAL_MS, RenderOptionsError, SPINNER_INTERVAL_STATIC_MS,
        TuiRenderOptions, scan_prepaint_argv,
    },
    session_picker::format_age,
    snapshot::{buffer_to_string, render_oh_my_soup_to_test_buffer, render_to_test_buffer},
    tool_card::COLLAPSED_TOOL_BODY_LIMIT,
};
pub(crate) use self::{
    markdown_inline::{EntryHyperlink, parse_markdown_link},
    palette::reduce_to_256_colors,
};
