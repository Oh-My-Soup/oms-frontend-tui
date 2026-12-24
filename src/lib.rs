#![forbid(unsafe_code)]
//! OMS v2 Slot 6 TUI & Tern Surface Protocol (TSP) Frontend (RFC-0001 §4.4 Slot 6, R16).
//!
//! Provides 1:1 graphical parity with upstream `oh-my-soup` v18.20.11 alongside 100% of
//! OMS v2 Phase 2 security & TSP invariants:
//! - [`theme`]: Authentic `oh-my-soup` Theme (`dark`, `light`, `alabaster`, `amethyst`, custom JSON)
//!   & Symbol Preset Engine (`unicode`, `nerd`, `ascii`).
//! - [`welcome`]: 24×20 half-block pixel soup bowl + `oms` wordmark + 3s diagonal highlight sweep + `tips.txt`.
//! - [`status_bar`], [`composer`] & [`slash`]: Powerline top-border status bar, embedded context gauge,
//!   all 8 built-in composer shapes (`box`, `band`, `claude`, `pi`, `borderless`, `rule`, `field`, `rail`),
//!   dynamic `!`/`$`/`/btw` mode border coloring, and `/` slash-command completion popup.
//! - [`overlay`] & [`settings`]: The session picker and the settings panel, which only a key can open.
//! - [`app`] & [`render`]: Reactive [`TuiAppState`] + `ratatui` `AppFrame` renderer (`#221d1a` user bubbles,
//!   assistant thinking pulse & Markdown, rounded tool execution cards with diffs, dock `Working…` shimmer,
//!   and rounded dock `ApprovalDialog`).
//! - [`terminal_loop`]: 60 FPS [`InteractiveTuiSession`] & RAII [`TerminalGuard`].
//! - [`tsp`]: Tern Surface Protocol (TSP) APC codec (`ESC _ tsp ; <verb> ; <json_body> ESC \`),
//!   escape-injection sanitization, 3 semantic regions (`Main`, `Dock`, `Layer`), and credit flow control.
//! - [`approval`]: Physically separated [`TrustedTuiApprovalChannel`] implementing
//!   [`oms_sdk::TrustedApprovalChannel`] so unprivileged UI views/extensions cannot forge approvals (`R16`).

pub mod actions;
pub mod app;
pub mod approval;
pub mod autocomplete;
pub mod composer;
pub mod overlay;
pub mod render;
pub mod settings;
pub mod slash;
pub mod status_bar;
pub mod terminal_loop;
mod text_layout;
pub mod theme;
pub mod tsp;
pub mod welcome;

pub use actions::{
    ComposerSubmission, ToolOutputVisibility, TuiAction, parse_composer_submission,
    resolve_external_editor,
};
pub use app::{
    ApprovalModalSelection, ApprovalModalState, DockStatus, NoticeLevel, SlashCommandEffect,
    ThinkingTrace, ToolExecutionView, TranscriptEntry, TuiAppState, TuiLayoutMode, UiChromeConfig,
    format_structured_details, history_tail,
};
pub use approval::{
    ApprovalChannelError, ApprovalChoice, ApprovalDismissReason, ApprovalLifecycleEvent,
    TrustedApprovalDriver, TrustedKeyDecision, TrustedTuiApprovalChannel,
    UntrustedFrontendUiHandle, UntrustedUiEvent,
};
pub use autocomplete::{
    ActiveCompletionPopup, ActiveEmojiQuery, ActiveHashQuery, ActiveMentionQuery,
    AutocompleteCatalog, AutocompleteSuggestion, CompletionPopupKind, EMOJI_SHORTCODES,
    EmojiSuggestion, HashSuggestion, MAX_MENTION_ITEMS_PER_SCOPE, MentionCandidate, MentionCatalog,
    MentionScopeId, PromptActionKind, RefCandidate, SuggestionKind, emoji_suggestions,
    hash_suggestions, lookup_emoji_shortcode, parse_emoji_at_cursor, parse_hash_at_cursor,
    parse_mention_at_cursor, rank_mention_candidates, resolve_completion_popup,
    resolve_mid_prompt_skill, try_inline_emoji_replace,
};
pub use composer::{
    AtomDocument, AtomKind, AttachmentKind, CharJumpDirection, ComposerAttachment, ComposerEditor,
    ComposerInputMode, ComposerShapeId, KillDirection, KillRing, LARGE_PASTE_MAX_CHARS,
    LARGE_PASTE_MAX_LINES, MAX_ATOMS_PER_DOCUMENT, MAX_COMPOSER_ATTACHMENTS, MAX_KILL_ENTRY_BYTES,
    MAX_KILL_RING_ENTRIES, MAX_UNDO_DEPTH, MAX_UNDO_TOTAL_BYTES, PastedSecretMatch,
    PendingSecretPaste, PositionedAtom, RenderedComposer, composer_border_color, format_byte_size,
    redact_detected_secrets, render_completion_popup, render_composer, render_composer_in_height,
    render_slash_popup, scan_pasted_secrets,
};
pub use overlay::{
    FilterInput, HistorySearchOverlay, HostUiDialogState, MAX_MODEL_PICKER_ENTRIES,
    MAX_PTY_SCROLLBACK_LINES, MAX_REWIND_ENTRIES, MAX_TREE_OVERLAY_NODES, ModelPicker,
    ModelPickerEntry, Overlay, PtyConsoleOverlay, RewindEntry, RewindOverlay, SecretPasteChoice,
    SecretPasteOverlay, SelectionStep, SessionEntry, SessionPicker, SessionScope, SettingChange,
    SettingsPanel, THINKING_EFFORT_OPTIONS, ThinkingSelector, TranscriptSearchHit,
    TranscriptSearchOverlay, TreeFilter, TreeNodeEntry, TreeNodeRole, TreeOverlay,
    encode_key_to_pty_bytes, request_id_of,
};
pub use render::{
    COLLAPSED_TOOL_BODY_LIMIT, CodeLanguage, FrameLayoutMetrics, LexerState, MAX_LATEX_MATH_DEPTH,
    RenderedHyperlink, SyntaxTokenKind, buffer_to_string, encode_osc8_hyperlink, format_age,
    format_latex_math, render_frame, render_oh_my_soup_frame, render_oh_my_soup_frame_with_metrics,
    render_oh_my_soup_to_test_buffer, render_to_test_buffer, strip_osc8_hyperlinks,
    tokenize_code_line, write_osc8_hyperlinks,
};
pub use settings::{
    ApprovalIndicator, SettingChoice, SettingGroup, SettingKey, SettingRow, SettingsSnapshot,
};
pub use slash::{
    BUILTIN_SLASH_COMMANDS, FrecencyTracker, MAX_FRECENCY_COMMANDS, PopupEntry,
    SkillCompletionEntry, SlashArgument, SlashBadgeContext, SlashCategory, SlashCommandSpec,
    description_match_score, slash_popup_entries_with_context, subsequence_score,
};
pub use status_bar::{
    RenderedStatus, StatusAttachment, StatusBarInput, format_context_window, format_workspace_cwd,
    render_context_gauge_spans, render_status_bar,
};
pub use terminal_loop::{
    InteractiveRuntimeUpdate, InteractiveSessionError, InteractiveTuiSession, KeyDispatchOutcome,
    MouseDispatchOutcome, ScrollbarGeometry, SelectionPoint, TerminalGuard, TerminalInputEvent,
    TranscriptMouseController, TranscriptSelection, WheelVelocity, WorkerRequest,
    dispatch_terminal_key, sanitize_pasted_text,
};
pub use theme::{
    ASCII_SYMBOLS, BoxGlyphs, NERD_SYMBOLS, OmsTheme, RgbColor, SoupLogoPalette, SymbolPreset,
    SymbolTable, ThemeError, ThinkingEffort, UNICODE_SYMBOLS, xterm_256_to_rgb,
};
pub use tsp::{
    CreditGate, SurfaceRegion, TSP_APC_PREFIX, TSP_DEFAULT_APC_LIMIT, TSP_DEFAULT_CREDITS,
    TSP_ST_SUFFIX, TSP_VERSION, TspCodec, TspError, TspFrame, TspFrameDecoder, TspVerb,
    decode_tsp_frame, decode_tsp_frame_with_limit, encode_tsp_frame, encode_tsp_frame_with_limit,
    sanitize_json_value, sanitize_terminal_text,
};
pub use welcome::{
    INTRO_MS, LOCKUP_GAP, SOUP_LOGO_GRID, SOUP_LOGO_ROWS, SOUP_LOGO_WIDTH, ShineConfig,
    VERSION_ROW, WELCOME_TIPS, WORDMARK, WORDMARK_WIDTH, WelcomeCardSpec, intro_shine_at,
    rainbow_new_badge_spans, render_soup_bowl_lines, render_welcome_card,
};
