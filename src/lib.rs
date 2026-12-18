#![forbid(unsafe_code)]
//! OMS v2 Slot 6 TUI & Tern Surface Protocol (TSP) Frontend (RFC-0001 §4.4 Slot 6, R16).
//!
//! Provides:
//! - [`tsp`]: Tern Surface Protocol (TSP) APC codec (`ESC _ tsp ; <verb> ; <json_body> ESC \`),
//!   escape-injection sanitization, 3 semantic regions (`Main`, `Dock`, `Layer`), and credit flow control.
//! - [`app`]: Reactive [`TuiAppState`] ingesting [`oms_contracts::EngineEvent`]s and rendering
//!   structured tool `details_json` without allowing tools to emit raw ANSI escape sequences.
//! - [`render`]: Deterministic `ratatui` renderer (`render_frame`) testable via `TestBackend`.
//! - [`approval`]: Physically separated [`TrustedTuiApprovalChannel`] implementing
//!   [`oms_sdk::TrustedApprovalChannel`] so unprivileged UI views/extensions cannot forge approvals (`R16`).

pub mod app;
pub mod approval;
pub mod render;
pub mod tsp;

pub use app::{
    ApprovalModalState, ApprovalModalSelection, DockStatus, NoticeLevel, ToolExecutionView,
    TranscriptEntry, TuiAppState,
};
pub use approval::{
    ApprovalChannelError, ApprovalChoice, TrustedApprovalDriver, TrustedKeyDecision,
    TrustedTuiApprovalChannel, UntrustedFrontendUiHandle, UntrustedUiEvent,
};
pub use render::{buffer_to_string, render_frame, render_to_test_buffer};
pub use tsp::{
    decode_tsp_frame, decode_tsp_frame_with_limit, encode_tsp_frame, encode_tsp_frame_with_limit,
    sanitize_json_value, sanitize_terminal_text, CreditGate, SurfaceRegion, TspError, TspFrame,
    TspFrameDecoder, TspVerb, TSP_APC_PREFIX, TSP_DEFAULT_APC_LIMIT, TSP_DEFAULT_CREDITS,
    TSP_ST_SUFFIX, TSP_VERSION,
};
