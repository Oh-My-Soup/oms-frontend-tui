#![forbid(unsafe_code)]
//! OMS v2 Slot 6 TUI & Tern Surface Protocol (TSP) Frontend (RFC-0001 §4.4 Slot 6, R16).
//!
//! Provides 1:1 graphical parity with upstream `oh-my-soup` v18.20.11 alongside 100% of
//! OMS v2 Phase 2 security & TSP invariants:
//! - [`theme`]: Authentic `oh-my-soup` Theme (`dark`, `light`, `alabaster`, `amethyst`, custom JSON)
//!   & Symbol Preset Engine (`unicode`, `nerd`, `ascii`).
//! - [`welcome`]: 24×20 half-block pixel soup bowl + `oms` wordmark + 3s diagonal highlight sweep + `tips.txt`.
//! - [`status_bar`] & [`composer`]: Powerline top-border status bar, embedded context gauge,
//!   all 8 built-in composer shapes (`box`, `band`, `claude`, `pi`, `borderless`, `rule`, `field`, `rail`),
//!   dynamic `!`/`$`/`/btw` mode border coloring, and `/` slash-command completion popup.
//! - [`app`] & [`render`]: Reactive [`TuiAppState`] + `ratatui` `AppFrame` renderer (`#221d1a` user bubbles,
//!   assistant thinking pulse & Markdown, rounded tool execution cards with diffs, dock `Working…` shimmer,
//!   and rounded dock `ApprovalDialog`).
//! - [`terminal_loop`]: 60 FPS [`InteractiveTuiSession`] & RAII [`TerminalGuard`].
//! - [`tsp`]: Tern Surface Protocol (TSP) APC codec (`ESC _ tsp ; <verb> ; <json_body> ESC \`),
//!   escape-injection sanitization, 3 semantic regions (`Main`, `Dock`, `Layer`), and credit flow control.
//! - [`approval`]: Physically separated [`TrustedTuiApprovalChannel`] implementing
//!   [`oms_sdk::TrustedApprovalChannel`] so unprivileged UI views/extensions cannot forge approvals (`R16`).

pub mod app;
pub mod approval;
pub mod composer;
pub mod render;
pub mod status_bar;
pub mod terminal_loop;
pub mod theme;
pub mod tsp;
pub mod welcome;

pub use app::{
    format_structured_details, ApprovalModalSelection, ApprovalModalState, DockStatus, NoticeLevel,
    SlashCommandEffect, ThinkingTrace, ToolExecutionView, TranscriptEntry, TuiAppState,
    TuiLayoutMode, UiChromeConfig,
};
pub use approval::{
    ApprovalChannelError, ApprovalChoice, ApprovalDismissReason, ApprovalLifecycleEvent,
    TrustedApprovalDriver, TrustedKeyDecision, TrustedTuiApprovalChannel,
    UntrustedFrontendUiHandle, UntrustedUiEvent,
};
pub use composer::{
    composer_border_color, render_composer, render_composer_in_height, render_slash_popup,
    ComposerEditor, ComposerInputMode, ComposerShapeId, PopupEntry, RenderedComposer,
    SlashCommandSpec, BUILTIN_SLASH_COMMANDS,
};
pub use render::{
    buffer_to_string, render_frame, render_oh_my_soup_frame, render_oh_my_soup_to_test_buffer,
    render_to_test_buffer, COLLAPSED_TOOL_BODY_LIMIT,
};
pub use status_bar::{
    format_context_window, format_workspace_cwd, render_context_gauge_spans, render_status_bar,
    RenderedStatus, StatusAttachment, StatusBarInput,
};
pub use terminal_loop::{
    dispatch_terminal_key, sanitize_pasted_text, InteractiveRuntimeUpdate, InteractiveSessionError,
    InteractiveTuiSession, KeyDispatchOutcome, TerminalGuard, TerminalInputEvent, WorkerRequest,
};
pub use theme::{
    xterm_256_to_rgb, BoxGlyphs, OmsTheme, RgbColor, SoupLogoPalette, SymbolPreset, SymbolTable,
    ThemeError, ThinkingEffort, ASCII_SYMBOLS, NERD_SYMBOLS, UNICODE_SYMBOLS,
};
pub use tsp::{
    decode_tsp_frame, decode_tsp_frame_with_limit, encode_tsp_frame, encode_tsp_frame_with_limit,
    sanitize_json_value, sanitize_terminal_text, CreditGate, SurfaceRegion, TspCodec, TspError,
    TspFrame, TspFrameDecoder, TspVerb, TSP_APC_PREFIX, TSP_DEFAULT_APC_LIMIT,
    TSP_DEFAULT_CREDITS, TSP_ST_SUFFIX, TSP_VERSION,
};
pub use welcome::{
    intro_shine_at, rainbow_new_badge_spans, render_soup_bowl_lines, render_welcome_card,
    ShineConfig, WelcomeCardSpec, INTRO_MS, LOCKUP_GAP, SOUP_LOGO_GRID, SOUP_LOGO_ROWS,
    SOUP_LOGO_WIDTH, VERSION_ROW, WELCOME_TIPS, WORDMARK, WORDMARK_WIDTH,
};
