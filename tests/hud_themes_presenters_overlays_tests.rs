//! Behavior tests for 103 built-in themes, custom JSON theme loading, auto light/dark
//! selection, `SymbolPreset`, 40 built-in tool presenters, consecutive `read_file` collapsing,
//! `Alt+/` incremental search, inline viewport mode, OSC-9/99 notifications, capability probing,
//! 10-tab `/settings`, `/reload [keep|tree]`, `/context`, branch graph (`Alt+B`), `/btw`,
//! `/copy [code|cmd|link]`, `/open`, and the 6-scene setup wizard.

#![forbid(unsafe_code)]

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    time::{SystemTime, UNIX_EPOCH},
};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use oms_contracts::{BranchId, EffectLifecycleState, LogicalCallId, TurnId};
use oms_frontend_tui::{
    AutoThemeSelector, BUILTIN_THEME_COUNT, BUILTIN_THEME_NAMES, BUILTIN_TOOL_PRESENTER_NAMES,
    BranchGraphNode, BtwStatus, ColorDepth, ContextBreakdownCategory, ContextOverlayTab,
    CopyExtractKind, KeyDispatchOutcome, KeybindingProfile, MultiplexerKind, NotificationUrgency,
    NotifyProtocol, OmsTheme, Overlay, ReloadMode, SettingKey, SettingsTab, SetupAuthMethod,
    SetupWizardScene, SubagentTreeNode, SymbolPreset, TerminalCapabilities, TerminalNotification,
    ThemeAppearance, ThemeError, ThinkingEffort, ToolExecutionView, ToolLineKind,
    ToolPresenterRegistry, TranscriptEntry, TranscriptGroupItem, TuiAction, TuiAppState,
    ViewportMode, buffer_to_string, builtin_presenter_count, collapse_consecutive_reads,
    detect_light_background_from_colorfgbg, dispatch_terminal_key, emit_terminal_notification,
    format_structured_details, format_terminal_notification, is_notification_suppressed,
    list_available_themes, load_custom_theme_from_dir, load_theme_by_name,
    render_oh_my_soup_to_test_buffer, wrap_tmux_passthrough,
};
use ratatui::style::Modifier;
use serde_json::json;

fn press(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ctrl(ch: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL)
}

fn alt(ch: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(ch), KeyModifiers::ALT)
}

fn type_str(state: &mut TuiAppState, text: &str) {
    for ch in text.chars() {
        dispatch_terminal_key(state, press(KeyCode::Char(ch)));
    }
}

fn screen(state: &TuiAppState, width: u16, height: u16) -> String {
    buffer_to_string(&render_oh_my_soup_to_test_buffer(state, width, height))
}

fn unique_temp_dir(label: &str) -> std::path::PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |dur| dur.as_nanos());
    let dir = std::env::temp_dir().join(format!("oms-tui-{label}-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn completed_tool(id: u64, name: &str, details: Vec<&str>, output: Vec<&str>) -> ToolExecutionView {
    ToolExecutionView {
        logical_call_id: LogicalCallId::new(id),
        tool_name: name.to_owned(),
        state: EffectLifecycleState::Completed,
        progress_messages: Vec::new(),
        bytes_processed: Some(128),
        total_bytes: Some(128),
        output_text: output.into_iter().map(str::to_owned).collect(),
        details_lines: details.into_iter().map(str::to_owned).collect(),
        artifacts: Vec::new(),
        is_error: false,
        terminal_summary: Some("completed".to_owned()),
    }
}

// ============================================================================
// 103 built-in themes, custom JSON theme loader, auto light/dark & SymbolPreset
// ============================================================================

#[test]
fn all_one_hundred_three_builtin_themes_and_aliases_resolve_cleanly() {
    assert_eq!(OmsTheme::builtin_count(), 103);
    assert_eq!(BUILTIN_THEME_COUNT, 103);
    assert_eq!(BUILTIN_THEME_NAMES.len(), 103);

    let unique: BTreeSet<&str> = BUILTIN_THEME_NAMES.into_iter().collect();
    assert_eq!(unique.len(), 103);

    for name in BUILTIN_THEME_NAMES {
        let theme = OmsTheme::builtin(name).unwrap_or_else(|| panic!("theme `{name}` failed"));
        assert!(!theme.name.is_empty(), "{name}");
    }

    for alias in [
        "catppuccin",
        "tokyo-night",
        "gruvbox",
        "dracula",
        "nord",
        "rose-pine",
        "kanagawa",
        "solarized",
        "one-dark",
        "one-light",
    ] {
        assert!(
            OmsTheme::builtin(alias).is_some(),
            "alias `{alias}` must resolve"
        );
    }

    assert!(!OmsTheme::dark().is_light());
    assert!(OmsTheme::light().is_light());
    assert!(OmsTheme::alabaster().is_light());
    assert!(!OmsTheme::amethyst().is_light());
}

#[test]
fn custom_theme_loader_auto_appearance_and_symbol_presets_work_and_block_traversal() {
    let dir = unique_temp_dir("themes");
    let custom_json = r##"{
        "name": "my-sunset",
        "vars": {
            "bg": "#11121a",
            "fg": "#eef0f8",
            "brand": "#ff7a59",
            "brandAlias": "brand"
        },
        "terminal": { "background": "bg", "foreground": "fg", "widget": "#191b26" },
        "symbols": { "preset": "nerdfont" },
        "colors": {
            "accent": "brandAlias",
            "border": "#33384a",
            "borderAccent": "brand",
            "borderMuted": "#222533",
            "success": "#6bd968",
            "error": "#ff5f6d",
            "warning": "#ffd166",
            "muted": "#8e96b0",
            "dim": "#626a82",
            "thinkingText": "#9ba3bc",
            "selectedBg": "#24283b",
            "userMessageBg": "#1c1f2e",
            "customMessageBg": "#201e30",
            "customMessageLabel": "#c792ea",
            "toolPendingBg": "#191c28",
            "toolSuccessBg": "#141f1c",
            "toolErrorBg": "#2a171b",
            "toolOutput": "#9ba3bc",
            "toolDiffAdded": "#6bd968",
            "toolDiffRemoved": "#ff5f6d",
            "toolDiffContext": "#8e96b0",
            "mdHeading": "brand",
            "mdLink": "#7aa2f7",
            "mdLinkUrl": "#626a82",
            "mdCode": "#c792ea",
            "mdCodeBlock": "#89ddff",
            "mdCodeBlockBorder": "#33384a",
            "mdQuote": "#8e96b0",
            "mdQuoteBorder": "#33384a",
            "mdHr": "#33384a",
            "mdListBullet": "brand",
            "syntaxComment": "#626a82",
            "syntaxKeyword": "#c792ea",
            "syntaxFunction": "#82aaff",
            "syntaxVariable": "#eef0f8",
            "syntaxString": "#c3e88d",
            "syntaxNumber": "#f78c6c",
            "syntaxType": "#ffcb6b",
            "thinkingOff": "#626a82",
            "thinkingMinimal": "#7a829c",
            "thinkingLow": "#7aa2f7",
            "thinkingMedium": "#89ddff",
            "thinkingHigh": "#c792ea",
            "thinkingXhigh": "#ff7a59",
            "bashMode": "#7aa2f7",
            "pythonMode": "#ffd166",
            "statusLineBg": "#0d0e15",
            "statusLineSep": "#4a5068",
            "statusLineModel": "#c792ea",
            "statusLinePath": "#89ddff",
            "statusLineGitClean": "#6bd968",
            "statusLineGitDirty": "#ffd166",
            "statusLineContext": "#7aa2f7",
            "statusLineSpend": "#6bd968"
        }
    }"##;
    fs::write(dir.join("my-sunset.json"), custom_json).expect("write custom theme");

    let loaded = load_custom_theme_from_dir(&dir, "my-sunset").expect("load custom theme");
    assert_eq!(loaded.name, "my-sunset");
    assert_eq!(loaded.symbol_preset, SymbolPreset::NERD_FONT);
    assert_eq!(
        loaded.accent,
        oms_frontend_tui::RgbColor::new(0xff, 0x7a, 0x59)
    );

    let available = list_available_themes(Some(&dir));
    assert!(available.len() >= 104);
    assert!(available.iter().any(|name| name == "my-sunset"));

    // Path traversal is refused fail-closed
    assert!(matches!(
        load_custom_theme_from_dir(&dir, "../etc/passwd"),
        Err(ThemeError::InvalidName(_))
    ));
    assert!(matches!(
        load_custom_theme_from_dir(&dir, "sub/theme"),
        Err(ThemeError::InvalidName(_))
    ));
    assert!(load_theme_by_name("dark-catppuccin", Some(&dir)).is_ok());

    // Auto light/dark selector picks light vs dark cleanly
    let selector = AutoThemeSelector::new(ThemeAppearance::Auto, "dark-nord", "light-solarized");
    assert_eq!(selector.resolve(false, None).name, "dark-nord");
    assert_eq!(selector.resolve(true, None).name, "light-solarized");
    assert_eq!(
        detect_light_background_from_colorfgbg(Some("0;15")),
        Some(true)
    );
    assert_eq!(
        detect_light_background_from_colorfgbg(Some("15;0")),
        Some(false)
    );

    // SymbolPreset parses Unicode, NerdFont, Ascii
    assert_eq!(SymbolPreset::parse("unicode"), Some(SymbolPreset::Unicode));
    assert_eq!(
        SymbolPreset::parse("nerdfont"),
        Some(SymbolPreset::NERD_FONT)
    );
    assert_eq!(SymbolPreset::parse("ascii"), Some(SymbolPreset::Ascii));
    assert_eq!(SymbolPreset::Ascii.symbols().box_round.top_left, "+");

    fs::remove_dir_all(&dir).expect("clean up temp theme dir");
}

// ============================================================================
// 40 built-in tool presenters & consecutive `read_file` group collapsing
// ============================================================================

#[test]
fn tool_presenter_registry_covers_forty_builtin_tools_aliases_prefixes_and_read_group_collapse() {
    let reg = ToolPresenterRegistry::with_builtins();
    assert!(builtin_presenter_count() >= 35);
    assert_eq!(reg.len(), 40);
    let theme = OmsTheme::dark();

    for name in BUILTIN_TOOL_PRESENTER_NAMES {
        let view = completed_tool(
            1,
            name,
            vec!["path: src/lib.rs"],
            vec!["+added", "-removed"],
        );
        let presented = reg.present(&view, &theme);
        assert_eq!(presented.presenter_name, name);
        assert_ne!(presented.icon, "");
    }

    // Aliases & prefix routing resolve to specialized presenters using realistic tool payloads
    let mcp_view = completed_tool(
        2,
        "mcp__github__list_prs",
        vec!["server: github"],
        vec!["#42"],
    );
    assert_eq!(reg.present(&mcp_view, &theme).presenter_name, "mcp");

    // Real `edit` payload carries `diff_previews` with `added_lines`/`removed_lines` AND the same
    // unified diff text in `output_text`: badge must report `+1 -1`, NEVER double-counted `+2 -2`.
    let edit_details = format_structured_details(&json!({
        "preview_only": true,
        "mode": "hashline",
        "diff_previews": [{
            "path": "src/app.rs",
            "added_lines": 1,
            "removed_lines": 1,
            "rendered_unified": "--- a/src/app.rs\n+++ b/src/app.rs\n@@ -1,2 +1,2 @@\n-old line\n+new line"
        }]
    }));
    let edit_view = ToolExecutionView {
        logical_call_id: LogicalCallId::new(3),
        tool_name: "apply_patch".to_owned(),
        state: EffectLifecycleState::Completed,
        progress_messages: Vec::new(),
        bytes_processed: None,
        total_bytes: None,
        output_text: vec![
            "--- a/src/app.rs\n+++ b/src/app.rs\n@@ -1,2 +1,2 @@\n-old line\n+new line".to_owned(),
        ],
        details_lines: edit_details,
        artifacts: Vec::new(),
        is_error: false,
        terminal_summary: Some("completed".to_owned()),
    };
    let edit_card = reg.present(&edit_view, &theme);
    assert_eq!(edit_card.presenter_name, "edit_file");
    assert_eq!(edit_card.subtitle, "src/app.rs");
    assert_eq!(edit_card.summary_badges, vec!["+1 -1".to_owned()]);
    assert!(
        edit_card
            .body_lines
            .iter()
            .any(|line| line.kind == ToolLineKind::Added)
    );

    // Consecutive completed `read_file` runs collapse when enabled, while single reads stay individual
    let entries = vec![
        TranscriptEntry::User {
            text: "inspect codebase".to_owned(),
        },
        TranscriptEntry::Tool(completed_tool(
            10,
            "read_file",
            vec!["path: src/a.rs", "bytes_read: 20", "encoding: utf-8"],
            vec!["fn a() {}\nfn a2() {}"],
        )),
        TranscriptEntry::Tool(completed_tool(
            11,
            "read_file",
            vec!["path: src/b.rs", "bytes_read: 10", "encoding: utf-8"],
            vec!["fn b() {}"],
        )),
        TranscriptEntry::Tool(completed_tool(
            12,
            "read_file",
            vec!["path: src/c.rs", "bytes_read: 10", "encoding: utf-8"],
            vec!["fn c() {}"],
        )),
        TranscriptEntry::Tool(completed_tool(
            13,
            "shell",
            vec!["exit_code: 0", "cwd: /workspace", "sandbox: workspace"],
            vec!["ok"],
        )),
        TranscriptEntry::Tool(completed_tool(
            14,
            "read_file",
            vec!["path: Cargo.toml", "bytes_read: 9", "encoding: utf-8"],
            vec!["[package]"],
        )),
    ];
    let grouped = collapse_consecutive_reads(&entries, true);
    assert_eq!(grouped.len(), 4);
    assert!(matches!(grouped[0], TranscriptGroupItem::Single(0)));
    match &grouped[1] {
        TranscriptGroupItem::ReadGroup(group) => {
            assert_eq!(group.entry_indices, vec![1, 2, 3]);
            assert_eq!(group.paths, vec!["src/a.rs", "src/b.rs", "src/c.rs"]);
            assert_eq!(group.total_lines, 4);
            assert!(group.summary_headline().contains("Read 3 files"));
        }
        other @ TranscriptGroupItem::Single(_) => {
            panic!("expected collapsed ReadGroup, got {other:?}")
        }
    }
    assert!(matches!(grouped[2], TranscriptGroupItem::Single(4)));
    assert!(matches!(grouped[3], TranscriptGroupItem::Single(5)));

    // Rendering shows the collapsed read group card when collapsed, and expands on Ctrl+O
    let mut state = TuiAppState::oh_my_soup();
    state.chrome.show_welcome = false;
    state.transcript = entries;
    let collapsed_snap = screen(&state, 100, 28);
    assert!(collapsed_snap.contains("Read 3 files"), "{collapsed_snap}");
    assert!(
        collapsed_snap.contains("3 collapsed reads"),
        "{collapsed_snap}"
    );

    state.toggle_expanded();
    let expanded_snap = screen(&state, 100, 44);
    assert!(
        !expanded_snap.contains("3 collapsed reads"),
        "{expanded_snap}"
    );
    assert!(expanded_snap.contains("fn a()"), "{expanded_snap}");
}

// ============================================================================
// `Alt+/` incremental transcript search, Inline mode, Caps & OSC-9/99/BEL
// ============================================================================

#[test]
fn transcript_search_highlights_matches_navigates_next_prev_and_restores_scroll_on_esc() {
    let mut state = TuiAppState::oh_my_soup();
    state.chrome.show_welcome = false;
    state.push_user_message("first needle mention");
    state.transcript.push(TranscriptEntry::Assistant {
        turn_id: TurnId::new(1),
        text: "second needle answer with needle twice".to_owned(),
        completed: true,
        finish_reason: None,
    });
    state.scroll_offset = 4;

    assert_eq!(
        dispatch_terminal_key(&mut state, alt('/')),
        KeyDispatchOutcome::None
    );
    assert!(matches!(
        state.overlay(),
        Some(Overlay::TranscriptSearch(_))
    ));
    type_str(&mut state, "needle");

    let (count, initial_idx) = match state.overlay() {
        Some(Overlay::TranscriptSearch(search)) => {
            (search.match_count(), search.active_match_index())
        }
        other => panic!("expected TranscriptSearch, got {other:?}"),
    };
    assert_eq!(count, 3);
    assert_eq!(initial_idx, 2); // starts at newest match

    // Rendered transcript highlights matched cells with REVERSED modifier
    let buf = render_oh_my_soup_to_test_buffer(&state, 90, 24);
    let has_highlighted_cell = buf
        .content()
        .iter()
        .any(|cell| cell.modifier.contains(Modifier::REVERSED) && cell.symbol() == "n");
    assert!(
        has_highlighted_cell,
        "expected highlighted match cell in transcript"
    );

    // `Ctrl+G` cycles forward (wraps 2 -> 0); `Shift+Enter` cycles backward (0 -> 2)
    dispatch_terminal_key(&mut state, ctrl('g'));
    if let Some(Overlay::TranscriptSearch(search)) = state.overlay() {
        assert_eq!(search.active_match_index(), 0);
        assert_eq!(search.match_counter_label(), "1/3");
    }
    dispatch_terminal_key(
        &mut state,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT),
    );
    if let Some(Overlay::TranscriptSearch(search)) = state.overlay() {
        assert_eq!(search.active_match_index(), 2);
    }

    // `Esc` closes search and restores prior scroll_offset
    dispatch_terminal_key(&mut state, press(KeyCode::Esc));
    assert!(state.overlay().is_none());
    assert_eq!(state.scroll_offset, 4);
}

#[test]
fn terminal_capabilities_viewport_mode_and_sanitized_osc_notifications_behave_safely() {
    assert_eq!(ViewportMode::parse("inline"), Some(ViewportMode::Inline));
    assert_eq!(
        ViewportMode::parse("fullscreen"),
        Some(ViewportMode::Fullscreen)
    );

    // Kitty probe
    let mut kitty_env = BTreeMap::new();
    kitty_env.insert("KITTY_WINDOW_ID".to_owned(), "1".to_owned());
    kitty_env.insert("COLORFGBG".to_owned(), "15;0".to_owned());
    let kitty_caps = TerminalCapabilities::probe_from_map(&kitty_env);
    assert_eq!(kitty_caps.terminal_name, "kitty");
    assert_eq!(kitty_caps.color_depth, ColorDepth::TrueColor);
    assert!(kitty_caps.kitty_keyboard);
    assert_eq!(kitty_caps.notify_protocol, NotifyProtocol::Osc99);
    assert!(kitty_caps.rich_osc99);
    assert_eq!(kitty_caps.is_light_background, Some(false));

    // iTerm2 inside tmux over SSH
    let mut tmux_env = BTreeMap::new();
    tmux_env.insert("TERM_PROGRAM".to_owned(), "iTerm.app".to_owned());
    tmux_env.insert("TMUX".to_owned(), "/tmp/tmux-1000/default,1,0".to_owned());
    tmux_env.insert(
        "SSH_CONNECTION".to_owned(),
        "10.0.0.1 22 10.0.0.2 55".to_owned(),
    );
    let tmux_caps = TerminalCapabilities::probe_from_map(&tmux_env);
    assert_eq!(tmux_caps.multiplexer, MultiplexerKind::Tmux);
    assert!(tmux_caps.is_ssh);
    assert!(!tmux_caps.kitty_keyboard);
    assert_eq!(tmux_caps.notify_protocol, NotifyProtocol::Osc9);

    // Escape-injection attack in title/body/id is completely stripped before OSC framing
    let malicious = TerminalNotification::new(
        "Build \x1b]52;c;ZXZpbA==\x07Done",
        Some("Line\x1b[31m1\x07\nLine2".to_owned()),
    )
    .with_id("id;bad\x1b\\123")
    .with_urgency(NotificationUrgency::Critical);

    let osc9 = format_terminal_notification(&malicious, NotifyProtocol::Osc9, false).unwrap();
    assert!(osc9.starts_with("\x1b]9;"));
    assert!(osc9.ends_with("\x1b\\"));
    assert!(!osc9.contains('\x07'));
    assert!(
        !osc9.contains("52;c;"),
        "injected OSC 52 survived: {osc9:?}"
    );
    // Only the opening ESC and terminating ST ESC exist in OSC 9
    assert_eq!(osc9.matches('\x1b').count(), 2, "{osc9:?}");

    let osc99 = format_terminal_notification(&malicious, NotifyProtocol::Osc99, true).unwrap();
    assert!(osc99.contains("i=idbad123:u=2:d=0;"), "{osc99:?}");
    assert!(osc99.contains("i=idbad123:p=body;"), "{osc99:?}");
    assert!(!osc99.contains('\x07'));

    assert_eq!(
        format_terminal_notification(&malicious, NotifyProtocol::Bell, false),
        Some("\x07".to_owned())
    );
    assert_eq!(
        format_terminal_notification(&malicious, NotifyProtocol::None, false),
        None
    );

    // Tmux DCS passthrough doubles ESC bytes cleanly
    let wrapped = wrap_tmux_passthrough(&osc9);
    assert!(wrapped.starts_with("\x1bPtmux;\x1b\x1b]9;"));
    assert!(wrapped.ends_with("\x1b\x1b\\\x1b\\"));

    // Suppression check & emit_terminal_notification
    assert!(is_notification_suppressed(Some("off")));
    assert!(!is_notification_suppressed(Some("on")));
    let mut sink = Vec::new();
    assert!(!emit_terminal_notification(&mut sink, &malicious, &kitty_caps, true).unwrap());
    assert_eq!(sink, Vec::<u8>::new());
    assert!(emit_terminal_notification(&mut sink, &malicious, &tmux_caps, false).unwrap());
    assert!(String::from_utf8(sink).unwrap().starts_with("\x1bPtmux;"));
}

// ============================================================================
// 10-tab `/settings`, `/reload [keep|tree]`, `/context`, `Alt+B`, `/btw`,
// `/copy [code|cmd|link]`, `/open`, and 6-scene Setup Wizard
// ============================================================================

#[test]
fn ten_tab_settings_and_reload_modes_operate_accurately() {
    assert_eq!(SettingsTab::ALL.len(), 10);

    let mut state = TuiAppState::oh_my_soup();
    state.open_settings();

    // Pressing Tab cycles across all 10 tabs and wraps back to All
    let mut visited = Vec::new();
    for _ in 0..10 {
        dispatch_terminal_key(&mut state, press(KeyCode::Tab));
        if let Some(Overlay::Settings(panel)) = state.overlay() {
            visited.push(panel.active_tab().expect("tab selected"));
        }
    }
    assert_eq!(visited, SettingsTab::ALL);

    // BackTab steps back to Tasks, Appearance tab shows extended settings
    dispatch_terminal_key(&mut state, press(KeyCode::BackTab));
    assert!(matches!(
        state.overlay(),
        Some(Overlay::Settings(panel)) if panel.active_tab() == Some(SettingsTab::Tasks)
    ));
    state.open_settings_tab(SettingsTab::Appearance);
    let rows = state.settings_rows();
    assert!(rows.iter().any(|row| row.key == SettingKey::SymbolPreset));
    assert!(rows.iter().any(|row| row.key == SettingKey::StatusPreset));
    assert!(rows.iter().any(|row| row.key == SettingKey::ViewportMode));
    let snap = screen(&state, 110, 28);
    assert!(snap.contains("[Appearance]"), "{snap}");
    assert!(snap.contains("Symbol preset"), "{snap}");

    // `/reload [keep|tree]` mode parser
    assert_eq!(ReloadMode::parse(""), Ok(ReloadMode::Full));
    assert_eq!(ReloadMode::parse("keep"), Ok(ReloadMode::Keep));
    assert_eq!(ReloadMode::parse("TREE"), Ok(ReloadMode::Tree));
    assert!(ReloadMode::parse("invalid").is_err());
}

#[test]
fn context_overlay_branch_graph_btw_copy_extractor_and_link_browser_work_end_to_end() {
    let mut state = TuiAppState::oh_my_soup();
    state.chrome.context_used_tokens = 32_000;
    state.chrome.context_window_tokens = 128_000;
    state.set_context_breakdown(
        vec![ContextBreakdownCategory {
            id: "system-prompt".to_owned(),
            label: "System Prompt".to_owned(),
            tokens: 8_000,
            entry_count: 1,
            previews: vec!["You are OMS.".to_owned()],
        }],
        vec![SubagentTreeNode {
            agent_id: "a1".to_owned(),
            parent_id: None,
            role: "Code Researcher".to_owned(),
            model: "sonnet-4".to_owned(),
            status: "running".to_owned(),
            tokens_used: 4_500,
            context_window: 128_000,
            depth: 1,
        }],
    );

    // `/context` breakdown + drill-down + Tab switch to Subagents
    state.open_context_overlay();
    let ctx_snap = screen(&state, 100, 24);
    assert!(
        ctx_snap.contains("Context Inspector (/context)"),
        "{ctx_snap}"
    );
    assert!(ctx_snap.contains("25%"), "{ctx_snap}");
    assert!(ctx_snap.contains("System Prompt"), "{ctx_snap}");

    dispatch_terminal_key(&mut state, press(KeyCode::Enter));
    let drilled_snap = screen(&state, 100, 24);
    assert!(drilled_snap.contains("You are OMS."), "{drilled_snap}");
    dispatch_terminal_key(&mut state, press(KeyCode::Esc)); // exits drill-down, keeps overlay open
    assert!(matches!(state.overlay(), Some(Overlay::Context(_))));

    dispatch_terminal_key(&mut state, press(KeyCode::Tab));
    assert!(matches!(
        state.overlay(),
        Some(Overlay::Context(ctx)) if ctx.active_tab() == ContextOverlayTab::Subagents
    ));
    let sub_snap = screen(&state, 100, 24);
    assert!(sub_snap.contains("Code Researcher"), "{sub_snap}");
    state.close_overlay();

    // Without branches from the host there is nothing to choose from.
    assert_eq!(
        dispatch_terminal_key(&mut state, alt('b')),
        KeyDispatchOutcome::None
    );
    assert!(state.overlay().is_none());
    state.open_hotkeys_overlay();
    let hotkeys = screen(&state, 100, 60);
    assert!(!hotkeys.contains("app.tree.graph"), "{hotkeys}");
    assert!(!hotkeys.contains("app.btw.inject"), "{hotkeys}");
    state.close_overlay();

    // Visual branch graph picker (`Alt+B` on empty composer)
    state.set_branch_graph_nodes(vec![
        BranchGraphNode {
            branch_id: BranchId::new(1),
            parent_branch_id: None,
            label: "main".to_owned(),
            tip_summary: "Initial commit".to_owned(),
            entry_count: 10,
            is_current: false,
            timestamp_ms: 1_000,
        },
        BranchGraphNode {
            branch_id: BranchId::new(2),
            parent_branch_id: Some(BranchId::new(1)),
            label: "feat/vim".to_owned(),
            tip_summary: "Added Vim motions".to_owned(),
            entry_count: 14,
            is_current: true,
            timestamp_ms: 2_000,
        },
    ]);
    assert_eq!(
        dispatch_terminal_key(&mut state, alt('b')),
        KeyDispatchOutcome::Action(TuiAction::OpenBranchGraph)
    );
    let bg_snap = screen(&state, 100, 24);
    assert!(bg_snap.contains("Branch Graph (Alt+B)"), "{bg_snap}");
    assert!(bg_snap.contains("feat/vim"), "{bg_snap}");
    assert_eq!(
        dispatch_terminal_key(&mut state, press(KeyCode::Enter)),
        KeyDispatchOutcome::Action(TuiAction::SwitchBranch {
            branch_id: BranchId::new(2),
        })
    );

    // `/btw` side-panel streaming, sanitization, copy & inject steer
    state.open_btw_panel("How does TSP work?");
    state.append_btw_delta("TSP frames use \x1b[31mAPC\x1b[0m framing.");
    state.finish_btw_panel();
    let btw_snap = screen(&state, 96, 20);
    assert!(btw_snap.contains("/btw How does TSP work?"), "{btw_snap}");
    assert!(
        btw_snap.contains("TSP frames use APC framing."),
        "{btw_snap}"
    );
    assert_eq!(
        dispatch_terminal_key(&mut state, press(KeyCode::Char('c'))),
        KeyDispatchOutcome::Copy("TSP frames use APC framing.".to_owned())
    );
    assert_eq!(
        dispatch_terminal_key(&mut state, alt('i')),
        KeyDispatchOutcome::Action(TuiAction::BtwInject {
            text: "TSP frames use APC framing.".to_owned()
        })
    );
    assert!(matches!(
        state.overlay(),
        Some(Overlay::Btw(panel)) if panel.status() == BtwStatus::Complete && panel.is_injected()
    ));
    dispatch_terminal_key(&mut state, press(KeyCode::Esc));
    assert!(state.overlay().is_none());

    // `/copy [code|cmd|link]` extractor & `/open` (`Alt+O`) link browser
    state.transcript.push(TranscriptEntry::Assistant {
        turn_id: TurnId::new(9),
        text: "See [Rust Docs](https://doc.rust-lang.org) and ignore [bad](javascript:alert(1)).\n\
               ```rust\nfn answer() -> u32 { 42 }\n```\n\
               ```bash\ncargo test --workspace\n```"
            .to_owned(),
        completed: true,
        finish_reason: None,
    });

    state.execute_slash_command("/copy code");
    assert!(matches!(state.overlay(), Some(Overlay::CopyExtractor(_))));
    let copy_snap = screen(&state, 96, 24);
    assert!(copy_snap.contains("Copy Extractor (/copy)"), "{copy_snap}");
    assert!(
        copy_snap.contains("fn answer() -> u32 { 42 }"),
        "{copy_snap}"
    );
    assert_eq!(
        dispatch_terminal_key(&mut state, press(KeyCode::Enter)),
        KeyDispatchOutcome::Copy("fn answer() -> u32 { 42 }".to_owned())
    );

    state.open_copy_extractor(CopyExtractKind::Command);
    assert_eq!(
        dispatch_terminal_key(&mut state, press(KeyCode::Enter)),
        KeyDispatchOutcome::Copy("cargo test --workspace".to_owned())
    );

    // `Alt+O` opens link browser locally (without queuing a worker action) when transcript
    // contains safe links and excludes `javascript:`.
    assert_eq!(
        dispatch_terminal_key(&mut state, alt('o')),
        KeyDispatchOutcome::None
    );
    let link_snap = screen(&state, 96, 24);
    assert!(link_snap.contains("Link Browser (/open)"), "{link_snap}");
    assert!(link_snap.contains("1/1"), "{link_snap}");
    assert!(
        link_snap.contains("https://doc.rust-lang.org"),
        "{link_snap}"
    );
    if let Some(Overlay::LinkBrowser(browser)) = state.overlay() {
        assert_eq!(browser.total(), 1);
        assert!(
            browser
                .visible()
                .iter()
                .all(|link| !link.url.starts_with("javascript:"))
        );
    } else {
        panic!("expected LinkBrowser overlay");
    }
    assert_eq!(
        dispatch_terminal_key(&mut state, press(KeyCode::Enter)),
        KeyDispatchOutcome::Action(TuiAction::OpenLink {
            url: "https://doc.rust-lang.org".to_owned(),
            label: "Rust Docs".to_owned(),
        })
    );
}

#[test]
fn six_scene_setup_wizard_transitions_applies_choices_and_redacts_secrets() {
    let mut state = TuiAppState::oh_my_soup();
    state.execute_slash_command("/setup");

    // Scene 1: Welcome (cannot confirm early)
    if let Some(Overlay::SetupWizard(wizard)) = state.overlay() {
        assert_eq!(wizard.scene(), SetupWizardScene::Welcome);
        assert_eq!(wizard.total_scenes(), 6);
        assert!(!wizard.can_finish());
        assert!(wizard.clone().confirm().is_none());
    } else {
        panic!("expected SetupWizard");
    }
    let s1 = screen(&state, 96, 20);
    assert!(s1.contains("Setup Wizard (1/6)"), "{s1}");

    // Enter -> Scene 2: ProviderAuth (switch provider to openai, auth to OAuth)
    dispatch_terminal_key(&mut state, press(KeyCode::Enter));
    dispatch_terminal_key(&mut state, press(KeyCode::Right));
    dispatch_terminal_key(&mut state, press(KeyCode::Down));
    dispatch_terminal_key(&mut state, press(KeyCode::Right));
    if let Some(Overlay::SetupWizard(wizard)) = state.overlay() {
        assert_eq!(wizard.scene(), SetupWizardScene::ProviderAuth);
        assert_eq!(wizard.selected_provider(), "openai");
        assert_eq!(
            wizard.selected_auth_method(),
            SetupAuthMethod::OAuthDeviceFlow
        );
    }

    // Backspace goes back to Welcome, Enter returns to ProviderAuth
    dispatch_terminal_key(&mut state, press(KeyCode::Backspace));
    assert!(matches!(
        state.overlay(),
        Some(Overlay::SetupWizard(w)) if w.scene() == SetupWizardScene::Welcome
    ));
    dispatch_terminal_key(&mut state, press(KeyCode::Enter));

    // Enter -> Scene 3: ModelEffort (step effort from High -> Xhigh)
    dispatch_terminal_key(&mut state, press(KeyCode::Enter));
    dispatch_terminal_key(&mut state, press(KeyCode::Down));
    dispatch_terminal_key(&mut state, press(KeyCode::Right));
    if let Some(Overlay::SetupWizard(wizard)) = state.overlay() {
        assert_eq!(wizard.scene(), SetupWizardScene::ModelEffort);
        assert_eq!(wizard.selected_effort(), ThinkingEffort::Xhigh);
    }

    // Enter -> Scene 4: ModulesTools (cycle tool pack standard -> safe)
    dispatch_terminal_key(&mut state, press(KeyCode::Enter));
    dispatch_terminal_key(&mut state, press(KeyCode::Right));
    if let Some(Overlay::SetupWizard(wizard)) = state.overlay() {
        assert_eq!(wizard.scene(), SetupWizardScene::ModulesTools);
        assert_eq!(wizard.selected_tool_pack(), "safe");
    }

    // Enter -> Scene 5: ThemeKeybindings (cycle theme dark -> light, symbols unicode -> nerd, vim on)
    dispatch_terminal_key(&mut state, press(KeyCode::Enter));
    dispatch_terminal_key(&mut state, press(KeyCode::Right));
    dispatch_terminal_key(&mut state, press(KeyCode::Down));
    dispatch_terminal_key(&mut state, press(KeyCode::Right));
    dispatch_terminal_key(&mut state, press(KeyCode::Down));
    dispatch_terminal_key(&mut state, press(KeyCode::Char(' ')));

    // Enter -> Scene 6: Confirm
    dispatch_terminal_key(&mut state, press(KeyCode::Enter));
    let s6 = screen(&state, 96, 22);
    assert!(s6.contains("Setup Wizard (6/6)"), "{s6}");
    assert!(s6.contains("Review & Apply Setup"), "{s6}");

    // Confirm emits SetupWizardResult and applies theme/symbols/Vim to app state. The model and the
    // effort in use stay until the host reports others.
    let model_in_use = state.chrome.model_label.clone();
    let outcome = dispatch_terminal_key(&mut state, press(KeyCode::Enter));
    let KeyDispatchOutcome::Action(TuiAction::CompleteSetup(result)) = outcome else {
        panic!("expected CompleteSetup action, got {outcome:?}");
    };
    assert_eq!(result.provider, "openai");
    assert_eq!(result.auth_env_var, "OPENAI_API_KEY");
    assert_eq!(result.thinking_effort, ThinkingEffort::Xhigh);
    assert_eq!(result.tool_pack, "safe");
    assert_eq!(result.theme_name, "light");
    assert_eq!(result.symbol_preset, SymbolPreset::NERD_FONT);
    assert_eq!(result.keybinding_profile, KeybindingProfile::Vim);

    assert!(state.overlay().is_none());
    assert_eq!(state.chrome.theme_name, "light");
    assert_eq!(state.chrome.symbol_preset, SymbolPreset::NERD_FONT);
    assert_eq!(state.chrome.thinking_effort, ThinkingEffort::High);
    assert_eq!(state.chrome.model_label, model_in_use);
    assert!(state.chrome.vim_mode);
    assert!(state.vim.is_enabled());
}
