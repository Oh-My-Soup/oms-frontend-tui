//! Behavior regression tests for custom theme sanitization, custom/auto theme resolution,
//! link browser and copy extractor sanitization, Vim Normal-mode `Esc` passthrough,
//! queue-full steering/follow-up/dequeue rollback, and transcript search highlighting/cap focus.

#![forbid(unsafe_code)]

use std::{
    fmt::Write as _,
    fs,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use oms_contracts::{EngineEvent, RunId, SessionId, TurnId};
use oms_frontend_tui::{
    AutoThemeSelector, ComposerEditor, CopyExtractKind, CopyExtractorOverlay,
    InteractiveRuntimeUpdate, InteractiveTuiSession, KeyDispatchOutcome, KeybindingProfile,
    KeybindingScope, LinkBrowserOverlay, MAX_TRANSCRIPT_SEARCH_MATCHES, NoticeLevel, OmsTheme,
    Overlay, RgbColor, SetupAuthMethod, SetupWizardResult, SteeringKind, SymbolPreset,
    ThemeAppearance, ThemeError, ThinkingEffort, TranscriptEntry, TranscriptSearchOverlay,
    TrustedTuiApprovalChannel, TuiAction, TuiAppState, UiChromeConfig, VimCommandAction,
    VimComposerState, VimDispatchResult, VimMode, WorkerRequest, buffer_to_string,
    dispatch_terminal_key, encode_osc8_hyperlink, load_custom_theme_from_dir,
    render_oh_my_soup_to_test_buffer,
};
use ratatui::style::Modifier;
use tokio::sync::{mpsc, watch};

fn press(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ctrl(ch: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL)
}

fn alt(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::ALT)
}

fn type_keys(state: &mut TuiAppState, keys: &str) {
    for ch in keys.chars() {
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
    let dir = std::env::temp_dir().join(format!(
        "oms-tui-reg-{label}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn custom_theme_json(name_json_escaped: &str, accent_hex: &str, bg_hex: &str) -> String {
    format!(
        r##"{{
        "name": "{name_json_escaped}",
        "terminal": {{ "background": "{bg_hex}", "foreground": "#eef0f8", "widget": "#191b26" }},
        "colors": {{
            "accent": "{accent_hex}",
            "border": "#33384a",
            "borderAccent": "{accent_hex}",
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
            "mdHeading": "{accent_hex}",
            "mdLink": "#7aa2f7",
            "mdLinkUrl": "#626a82",
            "mdCode": "#c792ea",
            "mdCodeBlock": "#89ddff",
            "mdCodeBlockBorder": "#33384a",
            "mdQuote": "#8e96b0",
            "mdQuoteBorder": "#33384a",
            "mdHr": "#33384a",
            "mdListBullet": "{accent_hex}",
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
            "thinkingXhigh": "{accent_hex}",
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
        }}
    }}"##
    )
}

fn new_session_with_worker(
    chrome: UiChromeConfig,
    worker_capacity: usize,
) -> (
    InteractiveTuiSession,
    mpsc::Sender<InteractiveRuntimeUpdate>,
    mpsc::Sender<WorkerRequest>,
    mpsc::Receiver<WorkerRequest>,
) {
    let (_channel, driver, _untrusted) =
        TrustedTuiApprovalChannel::new_isolated(4, Duration::from_secs(60));
    let (update_tx, update_rx) = mpsc::channel(8);
    let (prompt_tx, _prompt_rx) = mpsc::channel(4);
    let (worker_tx, worker_rx) = mpsc::channel(worker_capacity);
    let session = InteractiveTuiSession::new(chrome, driver, update_rx, prompt_tx)
        .with_worker_request_tx(worker_tx.clone());
    (session, update_tx, worker_tx, worker_rx)
}

#[test]
fn custom_theme_json_name_strips_terminal_escapes_and_rejects_empty_sanitized_names() {
    let dir = unique_temp_dir("theme-name-sanitize");

    let dirty_json = custom_theme_json(
        r"ocean\u001b]52;c;ZXZpbA==\u0007\u001b[31m\u202E\u2066-glow\n\t",
        "#ff8800",
        "#101218",
    );
    fs::write(dir.join("ocean-glow.json"), &dirty_json).expect("write dirty theme json");

    let parsed = load_custom_theme_from_dir(&dir, "ocean-glow").expect("parse sanitized theme");
    assert_eq!(parsed.name, "ocean-glow");
    assert!(
        !parsed
            .name
            .contains(['\x1b', '\x07', '\u{202E}', '\u{2066}', '\n', '\t'])
    );

    let mut state = TuiAppState::oh_my_soup();
    state.chrome.custom_themes_dir = Some(dir.clone());
    state
        .apply_theme_by_name("ocean-glow", Some(&dir))
        .expect("apply custom theme");
    assert_eq!(state.chrome.theme_name, "ocean-glow");
    assert_eq!(state.slash_badge_context().theme_name, "ocean-glow");

    state.open_settings();
    let settings_snap = screen(&state, 96, 24);
    assert!(
        settings_snap.contains("ocean-glow"),
        "sanitized theme name must appear in /settings:\n{settings_snap}"
    );
    assert!(
        !settings_snap.contains(['\x1b', '\x07', '\u{202E}', '\u{2066}']),
        "terminal escapes or bidi controls leaked into /settings:\n{settings_snap}"
    );
    state.close_overlay();

    // Names that become empty after stripping escapes/bidi/whitespace are rejected fail-closed.
    for empty_after_sanitize in [
        "",
        "   \\t\\n  ",
        r"\u001b]52;c;ZXZpbA==\u0007",
        r"\u001b[31m\u001b[0m",
        r"\u202E\u2066\u2069\u200F\u061C",
    ] {
        let bad_json = custom_theme_json(empty_after_sanitize, "#ff8800", "#101218");
        let err = OmsTheme::from_json_str(&bad_json)
            .expect_err("empty sanitized theme name must be rejected");
        assert!(
            matches!(err, ThemeError::InvalidName(_)),
            "expected InvalidName for `{empty_after_sanitize}`, got {err:?}"
        );
        let msg = err.to_string();
        assert!(
            !msg.contains(['\x1b', '\x07', '\u{202E}', '\u{2066}']),
            "error display leaked escapes: {msg:?}"
        );
    }

    // Bidi-spoofed custom theme filenames are also rejected by the loader.
    assert!(matches!(
        load_custom_theme_from_dir(&dir, "safe\u{202E}evil"),
        Err(ThemeError::InvalidName(_))
    ));

    fs::remove_dir_all(&dir).expect("clean up theme-name-sanitize temp dir");
}

#[test]
fn custom_theme_file_keeping_builtin_name_or_alias_retains_custom_palette() {
    let dir = unique_temp_dir("custom-builtin-collision");

    let my_dark_accent = RgbColor::new(0x12, 0x34, 0x56);
    let my_dark_bg = RgbColor::new(0x01, 0x02, 0x03);
    fs::write(
        dir.join("my-dark.json"),
        custom_theme_json("dark", "#123456", "#010203"),
    )
    .expect("write my-dark theme");

    let my_dracula_accent = RgbColor::new(0x65, 0x43, 0x21);
    let my_dracula_bg = RgbColor::new(0x03, 0x02, 0x01);
    fs::write(
        dir.join("my-dracula.json"),
        custom_theme_json("dracula", "#654321", "#030201"),
    )
    .expect("write my-dracula theme");

    let mut state = TuiAppState::oh_my_soup();
    state.chrome.custom_themes_dir = Some(dir.clone());

    state
        .apply_theme_by_name("my-dark", Some(&dir))
        .expect("apply custom my-dark");
    assert!(
        state.chrome.custom_theme.is_some(),
        "custom_theme must not be dropped when JSON internal name matches a built-in"
    );
    assert_eq!(state.chrome.resolved_theme().accent, my_dark_accent);
    assert_eq!(state.chrome.resolved_theme().terminal_bg, my_dark_bg);

    state
        .apply_theme_by_name("my-dracula", Some(&dir))
        .expect("apply custom my-dracula");
    assert!(
        state.chrome.custom_theme.is_some(),
        "custom_theme must not be dropped when JSON internal name matches a built-in alias"
    );
    assert_eq!(state.chrome.resolved_theme().accent, my_dracula_accent);
    assert_eq!(state.chrome.resolved_theme().terminal_bg, my_dracula_bg);

    // Selecting via `/theme my-dark` preserves the custom palette identically.
    state.execute_slash_command("/theme my-dark");
    assert!(state.chrome.custom_theme.is_some());
    assert_eq!(state.chrome.resolved_theme().accent, my_dark_accent);

    // Explicitly selecting the built-in `"dark"` restores the built-in palette and clears custom_theme.
    state
        .apply_theme_by_name("dark", Some(&dir))
        .expect("apply built-in dark");
    assert!(state.chrome.custom_theme.is_none());
    assert_eq!(
        state.chrome.resolved_theme().accent,
        OmsTheme::dark().accent
    );

    fs::remove_dir_all(&dir).expect("clean up custom-builtin-collision temp dir");
}

#[tokio::test]
async fn explicit_theme_selection_clears_auto_theme_and_frame_resolution_avoids_disk_io() {
    let dir = unique_temp_dir("auto-theme-resolution");
    let custom_accent = RgbColor::new(0xaa, 0x55, 0xee);
    let custom_bg = RgbColor::new(0x0b, 0x0c, 0x14);
    fs::write(
        dir.join("auto-night.json"),
        custom_theme_json("auto-night", "#aa55ee", "#0b0c14"),
    )
    .expect("write auto-night theme");

    // Auto theme targeting a custom JSON file is materialized once at construction so
    // subsequent frame renders never re-read the filesystem.
    let chrome = UiChromeConfig {
        custom_themes_dir: Some(dir.clone()),
        auto_theme: Some(AutoThemeSelector::new(
            ThemeAppearance::Dark,
            "auto-night",
            "light",
        )),
        show_welcome: false,
        ..UiChromeConfig::default()
    };
    let state = TuiAppState::with_chrome(chrome);
    assert_eq!(state.chrome.resolved_theme().accent, custom_accent);
    assert_eq!(state.chrome.resolved_theme().terminal_bg, custom_bg);
    let frame_before_delete = render_oh_my_soup_to_test_buffer(&state, 80, 16);

    // Delete the JSON file and directory before drawing subsequent frames.
    fs::remove_dir_all(&dir).expect("remove temp theme dir before subsequent frames");
    for _ in 0..5 {
        assert_eq!(state.chrome.resolved_theme().accent, custom_accent);
        let frame_after_delete = render_oh_my_soup_to_test_buffer(&state, 80, 16);
        assert_eq!(
            frame_after_delete, frame_before_delete,
            "frame draw must rely on materialized theme without hitting disk"
        );
    }

    // Explicit built-in theme selection via every UI/API path clears `chrome.auto_theme`.
    let selector = AutoThemeSelector::new(ThemeAppearance::Light, "dark-nord", "light-solarized");

    let mut slash_state = TuiAppState::oh_my_soup();
    slash_state.apply_auto_theme(selector.clone(), true);
    assert_eq!(slash_state.chrome.resolved_theme().name, "light-solarized");
    slash_state.execute_slash_command("/theme amethyst");
    assert_eq!(slash_state.chrome.auto_theme, None);
    assert_eq!(slash_state.chrome.resolved_theme().name, "amethyst");

    let mut settings_cmd_state = TuiAppState::oh_my_soup();
    settings_cmd_state.apply_auto_theme(selector.clone(), true);
    settings_cmd_state.execute_slash_command("/settings theme dark-gruvbox");
    assert_eq!(settings_cmd_state.chrome.auto_theme, None);
    assert_eq!(
        settings_cmd_state.chrome.resolved_theme().name,
        "dark-gruvbox"
    );

    let mut api_state = TuiAppState::oh_my_soup();
    api_state.apply_auto_theme(selector.clone(), true);
    api_state
        .apply_theme_by_name("dark-nord", None)
        .expect("apply explicit built-in");
    assert_eq!(api_state.chrome.auto_theme, None);
    assert_eq!(api_state.chrome.resolved_theme().name, "dark-nord");

    let mut wizard_state = TuiAppState::oh_my_soup();
    wizard_state.apply_auto_theme(selector.clone(), true);
    wizard_state.apply_setup_wizard_result(&SetupWizardResult {
        provider: "openai".to_owned(),
        auth_method: SetupAuthMethod::EnvApiKey,
        auth_env_var: "OPENAI_API_KEY".to_owned(),
        model_id: "gpt-5".to_owned(),
        thinking_effort: ThinkingEffort::High,
        tool_pack: "default".to_owned(),
        enabled_modules: Vec::new(),
        theme_name: "alabaster".to_owned(),
        symbol_preset: SymbolPreset::Unicode,
        keybinding_profile: KeybindingProfile::Standard,
        keybinding_scope_hint: KeybindingScope::Global,
    });
    assert_eq!(wizard_state.chrome.auto_theme, None);
    assert_eq!(wizard_state.chrome.resolved_theme().name, "alabaster");

    let mut panel_state = TuiAppState::oh_my_soup();
    panel_state.apply_auto_theme(selector.clone(), true);
    panel_state.open_settings();
    dispatch_terminal_key(&mut panel_state, press(KeyCode::Right));
    assert_eq!(panel_state.chrome.auto_theme, None);
    assert_ne!(panel_state.chrome.resolved_theme().name, "light-solarized");

    let session_chrome = UiChromeConfig {
        auto_theme: Some(selector),
        ..UiChromeConfig::default()
    };
    let (mut session, update_tx, _worker_tx, _worker_rx) =
        new_session_with_worker(session_chrome, 4);
    assert_eq!(
        session.state.chrome.resolved_theme().name,
        "light-solarized"
    );
    update_tx
        .try_send(InteractiveRuntimeUpdate::Appearance {
            theme_name: Some("amethyst".to_owned()),
            composer_shape: None,
        })
        .expect("queue appearance update");
    session.drain_pending_updates(5_000);
    assert_eq!(session.state.chrome.auto_theme, None);
    assert_eq!(session.state.chrome.resolved_theme().name, "amethyst");

    // Explicit `apply_auto_theme` honors `terminal_is_light` for `ThemeAppearance::Auto`
    // regardless of host `COLORFGBG` environment.
    let mut auto_polarity = TuiAppState::oh_my_soup();
    auto_polarity.apply_auto_theme(
        AutoThemeSelector::new(ThemeAppearance::Auto, "dark-nord", "light-solarized"),
        true,
    );
    assert_eq!(
        auto_polarity.chrome.resolved_theme().name,
        "light-solarized"
    );
    auto_polarity.apply_auto_theme(
        AutoThemeSelector::new(ThemeAppearance::Auto, "dark-nord", "light-solarized"),
        false,
    );
    assert_eq!(auto_polarity.chrome.resolved_theme().name, "dark-nord");
}

#[test]
fn link_browser_and_copy_extractor_reject_bidi_urls_and_sanitize_fence_languages() {
    let bidi_chars = [
        '\u{061C}', '\u{200E}', '\u{200F}', '\u{202A}', '\u{202B}', '\u{202C}', '\u{202D}',
        '\u{202E}', '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}',
    ];

    let mut link_doc = String::from("Clean [OMS Docs](https://oms.dev/safe)\n");
    for (idx, ch) in bidi_chars.iter().enumerate() {
        writeln!(
            link_doc,
            "[Spoof {idx}](https://example.com/{ch}gpj.exe) https://bare.example/{ch}file"
        )
        .expect("append spoofed link line");
    }

    let mut state = TuiAppState::oh_my_soup();
    state.chrome.show_welcome = false;
    state.transcript.push(TranscriptEntry::Assistant {
        turn_id: TurnId::new(1),
        text: link_doc,
        completed: true,
        finish_reason: None,
    });

    // LinkBrowser rejects every Bidi-spoofed Markdown and bare URL, keeping only the clean URL.
    let browser = LinkBrowserOverlay::from_transcript(&state.transcript);
    assert_eq!(browser.total(), 1, "all bidi-spoofed URLs must be rejected");
    let only_link = browser.selected().expect("clean link selected");
    assert_eq!(only_link.url, "https://oms.dev/safe");

    state.open_link_browser();
    let link_snap = screen(&state, 100, 18);
    assert!(link_snap.contains("https://oms.dev/safe"), "{link_snap}");
    for ch in bidi_chars {
        assert!(
            !link_snap.contains(ch),
            "bidi scalar U+{:04X} leaked into link browser:\n{link_snap}",
            ch as u32
        );
    }
    assert_eq!(
        dispatch_terminal_key(&mut state, press(KeyCode::Enter)),
        KeyDispatchOutcome::Action(TuiAction::OpenLink {
            url: "https://oms.dev/safe".to_owned(),
            label: "OMS Docs".to_owned(),
        })
    );

    // OSC 8 hyperlink encoder also fails closed on Bidi-spoofed URIs.
    assert_eq!(
        encode_osc8_hyperlink("safe", "https://example.com/\u{202E}gpj.exe", Some("id1")),
        "safe"
    );

    // CopyExtractor sanitizes fenced code-block language tokens and rejects Bidi URLs.
    let fenced_doc = concat!(
        "```rust\x1b]52;c;ZXZpbA==\x07\u{202E}\nfn main() {}\n```\n",
        "```py\x1b[31mthon\x1b[0m\u{2066}\nprint(1)\n```\n",
        "```bash\u{202E}\necho hi\n```\n",
        "```\x1b]52;c;ZXZpbA==\x07\u{202E}\nplain block\n```\n",
        "Bare spoof https://spoof.example/\u{202E}doc\n"
    );
    let mut copy_state = TuiAppState::oh_my_soup();
    copy_state.chrome.show_welcome = false;
    copy_state.transcript.push(TranscriptEntry::Assistant {
        turn_id: TurnId::new(2),
        text: fenced_doc.to_owned(),
        completed: true,
        finish_reason: None,
    });

    let extractor =
        CopyExtractorOverlay::from_transcript(&copy_state.transcript, CopyExtractKind::All);
    let items = extractor.visible();
    assert_eq!(items.len(), 4, "bidi URL must be excluded from copy links");
    assert_eq!(items[0].language.as_deref(), Some("rust"));
    assert_eq!(items[0].kind, CopyExtractKind::Code);
    assert_eq!(items[1].language.as_deref(), Some("python"));
    assert_eq!(items[1].kind, CopyExtractKind::Code);
    assert_eq!(items[2].language.as_deref(), Some("bash"));
    assert_eq!(items[2].kind, CopyExtractKind::Command);
    assert_eq!(items[3].language, None);
    assert_eq!(items[3].kind, CopyExtractKind::Code);
    for item in &items {
        if let Some(lang) = &item.language {
            assert!(!lang.contains(['\x1b', '\x07']));
            for ch in bidi_chars {
                assert!(!lang.contains(ch));
            }
        }
    }

    copy_state.open_copy_extractor(CopyExtractKind::All);
    let copy_snap = screen(&copy_state, 100, 18);
    assert!(copy_snap.contains("[code:rust]"), "{copy_snap}");
    assert!(copy_snap.contains("[code:python]"), "{copy_snap}");
    assert!(copy_snap.contains("[cmd:bash]"), "{copy_snap}");
    assert!(copy_snap.contains("[code] plain block"), "{copy_snap}");
    assert!(
        !copy_snap.contains(['\x1b', '\x07']),
        "escape leaked into copy extractor:\n{copy_snap}"
    );
    for ch in bidi_chars {
        assert!(
            !copy_snap.contains(ch),
            "bidi scalar U+{:04X} leaked into copy extractor:\n{copy_snap}",
            ch as u32
        );
    }
}

#[tokio::test]
async fn vim_normal_esc_passes_through_when_idle_to_cancel_turn_or_rewind_and_consumes_pending_state()
 {
    // Direct VimComposerState contract: Normal Esc passes through when nothing is pending
    // and consumes when any pending state (`count`, `pending_operator`, `operator_count`, `g`) exists.
    let mut vim = VimComposerState::new(true);
    vim.set_enabled(true);
    let mut editor = ComposerEditor::new();
    assert_eq!(vim.mode(), VimMode::Normal);
    assert_eq!(
        vim.handle_key(&mut editor, press(KeyCode::Esc)),
        VimDispatchResult::PassThrough
    );

    for pending_seq in ["2", "d", "2d", "g"] {
        for ch in pending_seq.chars() {
            let _ = vim.handle_key(&mut editor, press(KeyCode::Char(ch)));
        }
        assert_eq!(
            vim.handle_key(&mut editor, press(KeyCode::Esc)),
            VimDispatchResult::Consumed(VimCommandAction::None),
            "pending sequence `{pending_seq}` must be consumed by Esc"
        );
        assert_eq!(vim.pending_indicator(), "");
        assert_eq!(
            vim.handle_key(&mut editor, press(KeyCode::Esc)),
            VimDispatchResult::PassThrough,
            "second Esc after clearing `{pending_seq}` must pass through"
        );
    }

    // Active turn cancellation through InteractiveTuiSession when Vim Normal mode has no pending state.
    let (cancel_tx, cancel_rx) = watch::channel(None);
    let (mut session, _update_tx, _worker_tx, _worker_rx) =
        new_session_with_worker(UiChromeConfig::default(), 4);
    session = session.with_turn_cancel_tx(cancel_tx);
    session.state.set_vim_mode(true);
    session.state.apply_event(&EngineEvent::TurnStarted {
        session_id: SessionId::initial(),
        run_id: RunId::new(42),
        turn_id: TurnId::new(7),
    });

    // Pending operator `d` consumes first Esc without cancelling the active turn.
    session
        .handle_key_event(press(KeyCode::Char('d')))
        .await
        .expect("arm operator");
    session
        .handle_key_event(press(KeyCode::Esc))
        .await
        .expect("clear pending operator");
    assert_eq!(*cancel_rx.borrow(), None);
    assert_eq!(session.state.vim.pending_indicator(), "");

    // Next Esc (nothing pending) passes through to `handle_composer_esc` and cancels the turn.
    session
        .handle_key_event(press(KeyCode::Esc))
        .await
        .expect("cancel active turn");
    assert_eq!(*cancel_rx.borrow(), Some(RunId::new(42)));

    // Idle `Esc Esc` in Vim Normal mode opens `/rewind` and emits `TuiAction::TriggerRewind`.
    let mut idle_state = TuiAppState::oh_my_soup();
    idle_state.set_vim_mode(true);
    idle_state.push_user_message("first checkpoint");
    idle_state.chrome.now_ms = 1_000;
    assert_eq!(
        dispatch_terminal_key(&mut idle_state, press(KeyCode::Esc)),
        KeyDispatchOutcome::None
    );
    assert!(idle_state.overlay().is_none());

    idle_state.chrome.now_ms = 1_200;
    assert_eq!(
        dispatch_terminal_key(&mut idle_state, press(KeyCode::Esc)),
        KeyDispatchOutcome::Action(TuiAction::TriggerRewind)
    );
    assert!(matches!(idle_state.overlay(), Some(Overlay::Rewind(_))));
    idle_state.close_overlay();

    // Exiting Insert mode via Esc transitions to Normal without starting an idle rewind sequence.
    type_keys(&mut idle_state, "i");
    assert_eq!(idle_state.vim.mode(), VimMode::Insert);
    idle_state.chrome.now_ms = 2_000;
    assert_eq!(
        dispatch_terminal_key(&mut idle_state, press(KeyCode::Esc)),
        KeyDispatchOutcome::None
    );
    assert_eq!(idle_state.vim.mode(), VimMode::Normal);
    idle_state.chrome.now_ms = 2_100;
    assert_eq!(
        dispatch_terminal_key(&mut idle_state, press(KeyCode::Esc)),
        KeyDispatchOutcome::None,
        "Insert->Normal Esc must not count as first idle Esc for rewind"
    );
    assert!(idle_state.overlay().is_none());
}

#[tokio::test]
async fn steering_followup_and_dequeue_roll_back_atomically_when_worker_queue_is_full() {
    let (mut session, _update_tx, worker_tx, mut worker_rx) =
        new_session_with_worker(UiChromeConfig::default(), 1);
    session.state.apply_event(&EngineEvent::TurnStarted {
        session_id: SessionId::initial(),
        run_id: RunId::new(1),
        turn_id: TurnId::new(1),
    });

    // Saturate the worker channel so every subsequent `try_send` hits `TrySendError::Full`.
    worker_tx
        .try_send(WorkerRequest::Prompt("in-flight".to_owned()))
        .expect("fill capacity-1 worker channel");

    // Default `Ctrl+Enter` steering rolls back both composer draft and steering_queue.
    session.state.composer.set_text("urgent steering draft");
    let ctrl_enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL);
    assert!(
        !session
            .handle_key_event(ctrl_enter)
            .await
            .expect("steer full")
    );
    assert_eq!(session.state.composer.text(), "urgent steering draft");
    assert!(
        session.state.steering_queue.is_empty(),
        "failed steering send must not leave phantom HUD queue entry"
    );
    assert!(matches!(
        session.state.transcript.last(),
        Some(TranscriptEntry::Notice {
            level: NoticeLevel::Warning,
            code,
            ..
        }) if code == "QUEUE_FULL"
    ));

    // Default `Ctrl+Q` follow-up while turn is active rolls back composer and steering_queue.
    session.state.composer.set_text("next follow-up draft");
    assert!(
        !session
            .handle_key_event(ctrl('q'))
            .await
            .expect("follow-up full")
    );
    assert_eq!(session.state.composer.text(), "next follow-up draft");
    assert!(
        session.state.steering_queue.is_empty(),
        "failed follow-up send must not leave phantom HUD queue entry"
    );

    // Default `Alt+Up` dequeue rolls back both popped queue item and existing composer draft.
    session
        .state
        .enqueue_steering(SteeringKind::Steer, "queued steering item");
    session.state.composer.set_text("existing composer draft");
    assert!(
        !session
            .handle_key_event(alt(KeyCode::Up))
            .await
            .expect("dequeue full")
    );
    assert_eq!(session.state.composer.text(), "existing composer draft");
    assert_eq!(session.state.steering_queue.len(), 1);
    assert_eq!(
        session.state.steering_queue.items()[0].text,
        "queued steering item"
    );

    // Custom rebound steering/follow-up/dequeue chords also snapshot and roll back atomically.
    session
        .state
        .load_keybindings_yaml(
            "app.message.steer: \"f5\"\napp.message.followUp: \"f6\"\napp.message.dequeue: \"f8\"\n",
        )
        .expect("rebind steering shortcuts");
    session.state.steering_queue.clear();

    session.state.composer.set_text("rebound steer");
    assert!(
        !session
            .handle_key_event(press(KeyCode::F(5)))
            .await
            .expect("rebound steer full")
    );
    assert_eq!(session.state.composer.text(), "rebound steer");
    assert!(session.state.steering_queue.is_empty());

    session.state.composer.set_text("rebound follow-up");
    assert!(
        !session
            .handle_key_event(press(KeyCode::F(6)))
            .await
            .expect("rebound follow-up full")
    );
    assert_eq!(session.state.composer.text(), "rebound follow-up");
    assert!(session.state.steering_queue.is_empty());

    session
        .state
        .enqueue_steering(SteeringKind::FollowUp, "rebound queued item");
    session.state.composer.set_text("keep me");
    assert!(
        !session
            .handle_key_event(press(KeyCode::F(8)))
            .await
            .expect("rebound dequeue full")
    );
    assert_eq!(session.state.composer.text(), "keep me");
    assert_eq!(session.state.steering_queue.len(), 1);

    // Once worker capacity frees up, steering, follow-up, and dequeue deliver cleanly.
    let _ = worker_rx.try_recv().expect("drain saturating prompt");
    session.state.steering_queue.clear();
    session.state.composer.set_text("delivered steer");
    assert!(
        !session
            .handle_key_event(press(KeyCode::F(5)))
            .await
            .expect("rebound steer delivered")
    );
    assert!(session.state.composer.is_empty());
    assert_eq!(session.state.steering_queue.len(), 1);
    assert_eq!(
        worker_rx.try_recv().expect("receive steering action"),
        WorkerRequest::Action(TuiAction::SubmitSteering {
            text: "delivered steer".to_owned(),
        })
    );

    assert!(
        !session
            .handle_key_event(press(KeyCode::F(8)))
            .await
            .expect("rebound dequeue delivered")
    );
    assert_eq!(session.state.composer.text(), "delivered steer");
    assert!(session.state.steering_queue.is_empty());
    assert_eq!(
        worker_rx.try_recv().expect("receive dequeue action"),
        WorkerRequest::Action(TuiAction::DequeueToComposer {
            kind: SteeringKind::Steer,
            text: "delivered steer".to_owned(),
        })
    );
}

#[test]
fn transcript_search_highlights_trimmed_queries_and_focuses_newest_match_at_cap() {
    // Queries with trailing/leading spaces match the counter, visible rows, and highlighted cells.
    let mut state = TuiAppState::oh_my_soup();
    state.chrome.show_welcome = false;
    state.push_user_message("first line ends with needle");
    state.push_user_message("second line also has needle");
    state.open_transcript_search();
    type_keys(&mut state, "needle ");

    if let Some(Overlay::TranscriptSearch(search)) = state.overlay() {
        assert_eq!(search.active_query(), "needle");
        assert_eq!(search.match_count(), 2);
        assert_eq!(search.match_counter_label(), "2/2");
        assert_eq!(search.visible().len(), 2);
    } else {
        panic!("expected TranscriptSearch overlay");
    }

    let theme = state.chrome.resolved_theme();
    let accent_bg = theme.accent.to_ratatui();
    let buf = render_oh_my_soup_to_test_buffer(&state, 80, 22);
    let highlighted_cells = buf
        .content()
        .iter()
        .filter(|cell| {
            cell.bg == accent_bg
                && cell.modifier.contains(Modifier::BOLD)
                && cell.modifier.contains(Modifier::REVERSED)
        })
        .count();
    assert!(
        highlighted_cells >= "needle".len(),
        "trimmed query must highlight transcript cells matching counter; highlighted={highlighted_cells}"
    );

    // Exceeding MAX_TRANSCRIPT_SEARCH_MATCHES still focuses the newest indexed match and
    // synchronizes overlay selection to that match's entry.
    let mut many_entries = Vec::new();
    let repeated_line = "hit ".repeat(100);
    for _ in 0..30 {
        many_entries.push(TranscriptEntry::User {
            text: repeated_line.clone(),
        });
    }
    let mut capped = TranscriptSearchOverlay::from_transcript(&many_entries);
    capped.set_query("  hit  ");
    assert_eq!(capped.active_query(), "hit");
    assert_eq!(capped.match_count(), MAX_TRANSCRIPT_SEARCH_MATCHES);
    assert_eq!(
        capped.active_match_index(),
        MAX_TRANSCRIPT_SEARCH_MATCHES - 1
    );
    assert_eq!(
        capped.match_counter_label(),
        format!("{MAX_TRANSCRIPT_SEARCH_MATCHES}/{MAX_TRANSCRIPT_SEARCH_MATCHES}")
    );
    let active_span = capped.active_match().expect("active match at cap");
    let selected_hit = capped.selected().expect("selected hit synced at cap");
    assert_eq!(
        selected_hit.entry_index, active_span.entry_index,
        "selection must sync to the newest indexed match when match cap is hit"
    );
}
