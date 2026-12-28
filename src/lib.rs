#![forbid(unsafe_code)]
//! OMS v2 Slot 6 TUI & Tern Surface Protocol (TSP) Frontend (RFC-0001 §4.4 Slot 6, R16).
//!
//! Provides 1:1 graphical parity with upstream `oh-my-soup` v18.20.11 alongside 100% of
//! OMS v2 Phase 2 security & TSP invariants:
//! - [`theme`]: All 103 built-in `oh-my-soup` themes (`dark`, `light`, `alabaster`, `amethyst`,
//!   and the complete `defaults.json` catalog), `~/.oms/themes/*.json` custom theme loader,
//!   automatic light/dark selector, and `SymbolPreset` engine (`Unicode`, `Nerd`, `Ascii`).
//! - [`keybindings`]: User-editable `keybindings.yml` loader (`KeybindingMap`) with conflict
//!   detection and binding-aware `/hotkeys` overlay.
//! - [`welcome`]: 24×20 half-block pixel soup bowl + `oms` wordmark + 3s diagonal highlight sweep + `tips.txt`.
//! - [`status_bar`], [`status_presets`], [`dock_hud`], [`steering`], [`composer`] & [`slash`]:
//!   Powerline top-border status bar, customizable presets & segments, composable multi-slot
//!   `DockHud`, mid-turn steering & follow-up queue, all 8 composer shapes, Vim modal editing,
//!   and unified fuzzy completion popups.
//! - [`tool_presenters`]: 40 built-in per-tool transcript presenters and consecutive `read_file`
//!   group collapsing.
//! - [`terminal_caps`] & [`notifications`]: Non-blocking terminal capability probe, `ViewportMode`
//!   (`Fullscreen`/`Inline`), and escape-sanitized OSC-9 / OSC-99 / BEL notifications.
//! - [`overlay`] & [`settings`]: 10-tab `/settings`, incremental `Alt+/` search, `/context`
//!   inspector, visual branch graph (`Alt+B`), `/btw` side-panel, `/copy` extractor, `/open`
//!   link browser, and 6-scene interactive setup wizard.
//! - [`app`] & [`render`]: Reactive [`TuiAppState`] + `ratatui` `AppFrame` renderer.
//! - [`terminal_loop`]: 60 FPS [`InteractiveTuiSession`] & RAII [`TerminalGuard`].
//! - [`tsp`]: Tern Surface Protocol (TSP) APC codec, escape sanitization, and credit flow control.
//! - [`approval`]: Physically separated [`TrustedTuiApprovalChannel`] implementing
//!   [`oms_sdk::TrustedApprovalChannel`] so unprivileged UI views/extensions cannot forge approvals (`R16`).

pub mod actions;
pub mod app;
pub mod approval;
pub mod autocomplete;
#[cfg(any(feature = "tui-inline-images", feature = "tui-tsp-live"))]
mod base64_codec;
pub mod composer;
pub mod dock_hud;
#[cfg(feature = "tui-inline-images")]
pub mod images;
pub mod keybindings;
pub mod notifications;
pub mod overlay;
pub mod render;
pub mod settings;
pub mod slash;
pub mod status_bar;
pub mod status_presets;
pub mod steering;
pub mod terminal_caps;
pub mod terminal_loop;
mod text_layout;
pub mod theme;
pub mod tool_presenters;
pub mod tsp;
pub mod welcome;

pub use actions::{
    ComposerSubmission, ReloadMode, ToolOutputVisibility, TuiAction, parse_composer_submission,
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
    ActiveCompletionPopup, ActiveEmojiQuery, ActiveHashQuery, AutocompleteCatalog,
    AutocompleteSuggestion, CompletionPopupKind, EMOJI_SHORTCODES, EmojiSuggestion, HashSuggestion,
    PromptActionKind, RefCandidate, SuggestionKind, emoji_suggestions, hash_suggestions,
    lookup_emoji_shortcode, parse_emoji_at_cursor, parse_hash_at_cursor, resolve_completion_popup,
    try_inline_emoji_replace,
};
pub use composer::{
    ActiveGhostSuggestion, AtomDocument, AtomKind, AttachmentKind, BUILTIN_MAGIC_KEYWORD_WORDS,
    BUILTIN_SPELLING_DICTIONARY, CharJumpDirection, ComposerAttachment, ComposerEditor,
    ComposerInputMode, ComposerShapeId, DictionarySpellingProvider, GhostPredictionState,
    GhostSourceKind, KillDirection, KillRing, LARGE_PASTE_MAX_CHARS, LARGE_PASTE_MAX_LINES,
    MAGIC_KEYWORD_PERIOD_MS, MAX_ATOMS_PER_DOCUMENT, MAX_COMPOSER_ATTACHMENTS,
    MAX_DICTIONARY_WORDS, MAX_EDIT_DISTANCE, MAX_GHOST_TEXT_BYTES, MAX_KILL_RING_ENTRIES,
    MAX_KILL_RING_TOTAL_BYTES, MAX_MAGIC_KEYWORD_MATCHES, MAX_MAGIC_KEYWORDS,
    MAX_PREDICTION_ALTERNATIVES, MAX_SPELLING_WORD_BYTES, MAX_TYPO_SPANS, MAX_UNDO_DEPTH,
    MAX_UNDO_TOTAL_BYTES, MAX_VIM_COMMAND_BYTES, MAX_VIM_COUNT, MAX_WORD_COMPLETION_CANDIDATES,
    MagicKeywordHighlighter, MagicKeywordMatch, MagicKeywordSpec, PastedSecretMatch,
    PendingSecretPaste, PositionedAtom, RenderedComposer, SpellingSuggestion,
    SpellingSuggestionPort, TypoSpan, VimCommandAction, VimComposerState, VimDispatchResult,
    VimMode, VimOperator, composer_border_color, damerau_levenshtein, format_byte_size,
    redact_detected_secrets, render_completion_popup, render_composer, render_composer_in_height,
    render_ghost_span, render_slash_popup, scan_pasted_secrets,
};
pub use dock_hud::{
    CustomWidgetSlot, DockHud, DockSlotKind, JobLineEntry, JobLines, JobStatus,
    MAX_CUSTOM_WIDGET_LINES, MAX_CUSTOM_WIDGET_SLOTS, MAX_JOB_HUD_LINES, MAX_SUBAGENT_HUD_ITEMS,
    MAX_TANGENT_HUD_ITEMS, MAX_TODO_HUD_ITEMS, SubagentHud, SubagentHudEntry, SubagentStatus,
    TangentEntry, TangentsHud, TodoHud, TodoHudItem, TodoStatus,
};
#[cfg(feature = "tui-inline-images")]
pub use images::{
    CellPixelSize, DEFAULT_CELL_PIXEL_SIZE, DEFAULT_KITTY_CHUNK_BYTES, EncodedInlineImage,
    FittedImageBox, ImageFitBounds, InlineImageEncoder, InlineImageError, InlineImageLimits,
    InlineImageProtocol, InlineImageRequest, InlineImageSource, InlineImageViewport, KITTY_MAX_ID,
    KITTY_PLACEHOLDER_CHAR, MAX_IMAGE_DIMENSION_PX, MAX_IMAGE_FILENAME_BYTES,
    MAX_IMAGE_OUTPUT_BYTES, MAX_IMAGE_PAYLOAD_BYTES, MAX_IMAGE_TOTAL_PIXELS, RESERVED_IMAGE_ROW,
    anchored_rise, encode_kitty_delete, encode_kitty_place, encode_kitty_placeholder_rows,
    row_holds_image, sanitize_image_filename, sanitize_image_id_label,
};
pub use keybindings::{
    HotkeyDisplayRow, KeyActionId, KeyChord, KeyChordParseError, KeybindingConflict,
    KeybindingLoadError, KeybindingLoadReport, KeybindingMap, KeybindingScope,
    MAX_KEYBINDING_ENTRIES, MAX_KEYBINDINGS_FILE_BYTES,
};
pub use notifications::{
    MAX_NOTIFICATION_TEXT_BYTES, MAX_OSC99_ID_LEN, NotificationUrgency, TerminalNotification,
    emit_terminal_notification, format_terminal_notification, is_notification_suppressed,
    sanitize_notification_text, sanitize_osc99_id, wrap_tmux_passthrough,
};
pub use overlay::{
    BranchGraphNode, BranchGraphOverlay, BranchGraphRow, BtwPanelOverlay, BtwStatus,
    ContextBreakdownCategory, ContextOverlay, ContextOverlayTab, CopyExtractKind,
    CopyExtractorOverlay, ExtractedCopyItem, ExtractedLink, FilterInput, HistorySearchOverlay,
    HostUiDialogState, HotkeyOverlayRow, HotkeysOverlay, KeybindingProfile, LinkBrowserOverlay,
    MAX_BRANCH_GRAPH_NODES, MAX_BTW_ANSWER_BYTES, MAX_CONTEXT_CATEGORIES, MAX_COPY_ITEMS,
    MAX_LINK_BROWSER_ITEMS, MAX_MODEL_PICKER_ENTRIES, MAX_REWIND_ENTRIES, MAX_SUBAGENT_TREE_NODES,
    MAX_TRANSCRIPT_SEARCH_MATCHES, MAX_TREE_OVERLAY_NODES, ModelPicker, ModelPickerEntry, Overlay,
    RewindEntry, RewindOverlay, SecretPasteChoice, SecretPasteOverlay, SelectionStep, SessionEntry,
    SessionPicker, SessionScope, SettingChange, SettingsPanel, SetupAuthMethod, SetupWizardResult,
    SetupWizardScene, SetupWizardState, SubagentTreeNode, THINKING_EFFORT_OPTIONS,
    ThinkingSelector, TranscriptMatchSpan, TranscriptSearchHit, TranscriptSearchOverlay,
    TreeFilter, TreeNodeEntry, TreeNodeRole, TreeOverlay, request_id_of,
};
pub use render::{
    COLLAPSED_TOOL_BODY_LIMIT, CodeLanguage, DEFAULT_RENDER_FPS, DEFAULT_SPINNER_INTERVAL_MS,
    FrameLayoutMetrics, LexerState, MAX_LATEX_MATH_DEPTH, MAX_PREPAINT_OVERLAYS, MAX_RENDER_FPS,
    MAX_SPINNER_INTERVAL_MS, MIN_RENDER_FPS, MIN_SPINNER_INTERVAL_MS, MotionMode, PrepaintArgv,
    PrepaintMode, REDUCED_SPINNER_INTERVAL_MS, RenderOptionsError, RenderedHyperlink,
    SPINNER_INTERVAL_STATIC_MS, SyntaxTokenKind, TuiRenderOptions, buffer_to_string,
    encode_osc8_hyperlink, format_age, format_latex_math, render_frame, render_oh_my_soup_frame,
    render_oh_my_soup_frame_with_metrics, render_oh_my_soup_to_test_buffer, render_to_test_buffer,
    scan_prepaint_argv, strip_osc8_hyperlinks, tokenize_code_line, write_osc8_hyperlinks,
};
pub use settings::{
    ApprovalIndicator, SettingChoice, SettingGroup, SettingKey, SettingRow, SettingsSnapshot,
    SettingsTab,
};
pub use slash::{
    BUILTIN_SLASH_COMMANDS, FrecencyTracker, MAX_FRECENCY_COMMANDS, PopupEntry, SlashArgument,
    SlashBadgeContext, SlashCategory, SlashCommandSpec, description_match_score,
    slash_popup_entries_with_context, subsequence_score,
};
pub use status_bar::{
    RenderedStatus, StatusAttachment, StatusBarInput, format_context_window, format_workspace_cwd,
    render_context_gauge_spans, render_status_bar,
};
pub use status_presets::{
    StatusBarPreset, StatusSegmentId, StatusSegmentMetadata, StatusSegmentRegistry,
    render_status_bar_with_preset,
};
pub use steering::{
    MAX_QUEUED_MESSAGE_BYTES, MAX_STEERING_QUEUE_ITEMS, QueuedTurnMessage, SteeringKind,
    SteeringQueue,
};
pub use terminal_caps::{
    ColorDepth, MultiplexerKind, NotifyProtocol, TerminalCapabilities, ViewportMode,
};
pub use terminal_loop::{
    InteractiveRuntimeUpdate, InteractiveSessionError, InteractiveTuiSession, KeyDispatchOutcome,
    QueuedMessageOutcome, TerminalGuard, TerminalInputEvent, WorkerRequest, dispatch_terminal_key,
    sanitize_pasted_text,
};
pub use theme::{
    ASCII_SYMBOLS, AutoThemeSelector, BUILTIN_THEME_COUNT, BUILTIN_THEME_NAMES, BoxGlyphs,
    MAX_THEME_JSON_BYTES, NERD_SYMBOLS, OmsTheme, RgbColor, SoupLogoPalette, SymbolPreset,
    SymbolTable, ThemeAppearance, ThemeError, ThinkingEffort, UNICODE_SYMBOLS,
    builtin_theme_description, default_custom_themes_dir, detect_light_background_from_colorfgbg,
    list_available_themes, load_custom_theme_from_dir, load_theme_by_name, resolve_theme_alias,
    xterm_256_to_rgb,
};
pub use tool_presenters::{
    BUILTIN_TOOL_PRESENTER_NAMES, PresentedToolCard, PresentedToolLine, ReadGroupCollapse,
    ToolLineKind, ToolPresenterCategory, ToolPresenterFn, ToolPresenterRegistry,
    TranscriptGroupItem, builtin_presenter_count, collapse_consecutive_reads,
};
#[cfg(feature = "tui-tsp-live")]
pub use tsp::live::{
    DEFAULT_MAX_PENDING_FRAMES, HelloHandshakeState, MAX_CHUNKS_PER_BLOB,
    MAX_HELLO_CAPABILITY_ITEMS, MAX_LIVE_APC_BODY_BYTES, MAX_LIVE_BLOB_BYTES,
    MAX_LIVE_BLOB_CHUNK_BYTES, MAX_LIVE_FRAME_BYTES, MAX_LIVE_IN_FLIGHT_BLOBS, MAX_LIVE_PATCH_OPS,
    MAX_LIVE_PENDING_BYTES, MAX_LIVE_PENDING_FRAMES, MAX_LIVE_STORED_BLOBS, MAX_LIVE_TREE_DEPTH,
    MAX_LIVE_TREE_NODES, MAX_NEGOTIATED_CREDITS, TspBlobChunk, TspBlobEntry, TspBlobTransfer,
    TspHelloCapabilities, TspHelloHandshake, TspLiveBackend, TspLiveError, TspLiveInputEvent,
    TspLiveLimits, TspNode, TspPatchBatch, TspPatchOp, TspPatchReconciler,
    enforce_r16_non_approval_boundary,
};
pub use tsp::{
    CreditGate, SurfaceRegion, TSP_APC_PREFIX, TSP_DEFAULT_APC_LIMIT, TSP_DEFAULT_CREDITS,
    TSP_ST_SUFFIX, TSP_VERSION, TspCodec, TspError, TspFrame, TspFrameDecoder, TspVerb,
    decode_tsp_frame, decode_tsp_frame_with_limit, encode_tsp_frame, encode_tsp_frame_with_limit,
    sanitize_json_value, sanitize_terminal_text,
};
pub use welcome::{
    DEFAULT_UPDATE_COMMAND, FeatureAwareTipsFilter, INTRO_MS, LOCKUP_GAP, MAX_UPDATE_COMMAND_BYTES,
    MAX_UPDATE_SUMMARY_BYTES, MAX_UPDATE_VERSION_BYTES, SOUP_LOGO_GRID, SOUP_LOGO_ROWS,
    SOUP_LOGO_WIDTH, ShineConfig, TAGGED_WELCOME_TIPS, TaggedWelcomeTip, UpdateNoticeBanner,
    VERSION_ROW, WELCOME_TIPS, WORDMARK, WORDMARK_WIDTH, WelcomeCardSpec, WelcomeTipFeature,
    intro_shine_at, rainbow_new_badge_spans, render_soup_bowl_lines, render_welcome_card,
    render_welcome_card_with_filter,
};
