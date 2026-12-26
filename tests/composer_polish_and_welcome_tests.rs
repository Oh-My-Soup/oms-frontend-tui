//! Integration tests for composer polish (`GhostPredictionState`, `MagicKeywordHighlighter`,
//! `SpellingSuggestionPort`), feature-aware welcome tip filtering, `UpdateNoticeBanner`, and
//! bounded `TuiRenderOptions` clamping.

use std::time::{Duration, Instant};

use oms_frontend_tui::{
    ComposerEditor, DictionarySpellingProvider, FeatureAwareTipsFilter, GhostPredictionState,
    GhostSourceKind, MAX_RENDER_FPS, MAX_SPINNER_INTERVAL_MS, MAX_UPDATE_COMMAND_BYTES,
    MAX_UPDATE_VERSION_BYTES, MIN_RENDER_FPS, MIN_SPINNER_INTERVAL_MS, MagicKeywordHighlighter,
    MotionMode, OmsTheme, PrepaintMode, REDUCED_SPINNER_INTERVAL_MS, SPINNER_INTERVAL_STATIC_MS,
    SpellingSuggestion, SpellingSuggestionPort, TuiRenderOptions, TypoSpan, UpdateNoticeBanner,
    WelcomeCardSpec, WelcomeTipFeature, damerau_levenshtein, render_ghost_span,
    render_welcome_card_with_filter, scan_prepaint_argv,
};
use ratatui::style::Style;

#[test]
fn ghost_prediction_supports_alternatives_tab_right_accept_and_prose_word_completion() {
    let mut ghost = GhostPredictionState::new();
    let mut editor = ComposerEditor::new();

    // Offer >4 predictions with duplicates and ANSI escape sequences -> sanitized & capped to 4.
    ghost.offer_predictions(
        "turn-1",
        vec![
            "Run cargo test\x1b[31m".to_owned(),
            "Run cargo test".to_owned(),
            "Check git diff".to_owned(),
            "Inspect logs".to_owned(),
            "Open settings".to_owned(),
            "Dropped fifth".to_owned(),
        ],
    );
    assert_eq!(ghost.alternatives().len(), 4);
    assert_eq!(ghost.alternatives()[0], "Run cargo test");

    // Empty draft shows full first alternative; cycling switches active suggestion.
    let first = ghost
        .active_suggestion(editor.text(), editor.cursor_byte())
        .expect("active prediction");
    assert_eq!(first.source, GhostSourceKind::TurnPrediction);
    assert_eq!(first.suffix, "Run cargo test");
    assert!(ghost.cycle_alternative());
    assert_eq!(
        ghost
            .active_suggestion(editor.text(), editor.cursor_byte())
            .expect("second prediction")
            .suffix,
        "Check git diff"
    );

    // Typing a matching prefix projects only the remaining suffix; Tab inserts it cleanly.
    editor.insert_str("Check ");
    assert_eq!(
        ghost
            .active_suggestion(editor.text(), editor.cursor_byte())
            .expect("remaining suffix")
            .suffix,
        "git diff"
    );
    let accepted = ghost.accept_tab(&mut editor);
    assert_eq!(accepted.as_deref(), Some("git diff"));
    assert_eq!(editor.text(), "Check git diff");
    assert_eq!(ghost.accepted_count(), 1);

    // Anchor invalidation clears stale predictions.
    ghost.offer_predictions("turn-2", vec!["Next step".to_owned()]);
    assert!(!ghost.invalidate_if_anchor_changed("turn-2"));
    assert!(ghost.invalidate_if_anchor_changed("turn-3"));
    assert_eq!(ghost.alternatives(), &[] as &[String]);

    // Prose word completion completes standalone words at end of line via Right arrow,
    // skips slash commands, inline code spans, and mid-line cursor positions.
    let mut word_editor = ComposerEditor::new();
    word_editor.insert_str("Please opt");
    let suffix = ghost.update_word_completion_from_dictionary(
        word_editor.text(),
        word_editor.cursor_byte(),
        &["optimize", "option", "optional"],
    );
    assert_eq!(suffix.as_deref(), Some("ion"));
    assert_eq!(ghost.accept_right(&mut word_editor).as_deref(), Some("ion"));
    assert_eq!(word_editor.text(), "Please option");

    // Inline code and slash commands never trigger prose word completion.
    assert_eq!(
        ghost.update_word_completion_from_dictionary("Run `opt", 8, &["optimize"]),
        None
    );
    assert_eq!(
        ghost.update_word_completion_from_dictionary("/opt", 4, &["option"]),
        None
    );

    let span = render_ghost_span(&OmsTheme::dark(), "suggestion\x1b[2J");
    assert_eq!(span.content.as_ref(), "suggestion");
}

#[test]
fn magic_keyword_highlighter_detects_only_standalone_prose_and_renders_gradient_spans() {
    let mut highlighter = MagicKeywordHighlighter::new();
    let sample = concat!(
        "Please ultrathink about this, or chillax.\n",
        "Ignore `ultrathink` inline and <tag>chillax</tag> XML.\n",
        "Ignore my_orchestrate, foo::workflowz, jevify(), and path/ultrathink.rs.\n",
        "```rust\n",
        "let x = \"orchestrate\";\n",
        "```\n",
        "Now orchestrate and workflowz and jevify!"
    );

    let hits = highlighter.detect(sample);
    let matched_words: Vec<&str> = hits.iter().map(|hit| hit.word.as_str()).collect();
    assert_eq!(
        matched_words,
        vec![
            "ultrathink",
            "chillax",
            "orchestrate",
            "workflowz",
            "jevify"
        ]
    );

    // Highlighting sanitizes untrusted escapes and produces per-character colored spans.
    let animated =
        highlighter.highlight_line("Try ultrathink\x1b[31m now", Style::default(), 0.25, true);
    let rendered: String = animated.iter().map(|span| span.content.as_ref()).collect();
    assert_eq!(rendered, "Try ultrathink now");
    assert!(animated.len() >= 12);

    // Stationary mode (animate=false) produces deterministic offset-0 colors regardless of offset.
    let still_a = highlighter.highlight_line("chillax", Style::default(), 0.1, false);
    let still_b = highlighter.highlight_line("chillax", Style::default(), 0.9, false);
    assert_eq!(still_a, still_b);

    // Disabling one keyword or global highlighting suppresses matches cleanly.
    assert!(highlighter.set_keyword_enabled("chillax", false));
    assert_eq!(highlighter.detect("chillax now").len(), 0);
    highlighter.set_enabled(false);
    assert_eq!(highlighter.detect("ultrathink now").len(), 0);
}

struct StubSpellingPort;

impl SpellingSuggestionPort for StubSpellingPort {
    fn typo_spans(&self, _text: &str, _cursor_byte: Option<usize>) -> Vec<TypoSpan> {
        vec![TypoSpan {
            byte_start: 0,
            byte_end: 3,
            word: "foo".to_owned(),
        }]
    }

    fn suggest_replacements(
        &self,
        _word: &str,
        _max_suggestions: usize,
    ) -> Vec<SpellingSuggestion> {
        vec![SpellingSuggestion {
            replacement: "for".to_owned(),
            edit_distance: 1,
        }]
    }
}

#[test]
fn spelling_port_and_dictionary_fallback_detect_typos_preserve_case_and_skip_code_or_caret() {
    assert_eq!(damerau_levenshtein(&['t', 'e', 'h'], &['t', 'h', 'e']), 1);

    let provider = DictionarySpellingProvider::new();

    // Misspelled prose words flagged; code spans, magic keywords, acronyms, and word at cursor skipped.
    let draft = "Please fix teh `wroong` typo in ultrathink HTTP terinal";
    let typos_away = provider.typo_spans(draft, Some(0));
    let words_away: Vec<&str> = typos_away.iter().map(|span| span.word.as_str()).collect();
    assert_eq!(words_away, vec!["teh", "terinal"]);

    // When caret touches `terinal` at end of draft, it is NOT flagged yet.
    let typos_at_end = provider.typo_spans(draft, Some(draft.len()));
    let words_at_end: Vec<&str> = typos_at_end.iter().map(|span| span.word.as_str()).collect();
    assert_eq!(words_at_end, vec!["teh"]);

    // Ranked suggestions preserve capitalization style.
    let suggestions = provider.suggest_replacements("Terinal", 3);
    assert!(
        suggestions
            .iter()
            .any(|cand| cand.replacement == "Terminal" && cand.edit_distance == 1)
    );
    let upper = provider.suggest_replacements("TEH", 3);
    assert!(upper.iter().any(|cand| cand.replacement == "THE"));

    // Pluggable trait polymorphism works cleanly with custom providers.
    let port: Box<dyn SpellingSuggestionPort> = Box::new(StubSpellingPort);
    assert_eq!(port.autocorrect("foo").as_deref(), Some("for"));
}

#[test]
fn feature_aware_tips_filter_never_advertises_disabled_or_uncompiled_features() {
    let core_filter = FeatureAwareTipsFilter::core_only();
    let core_tips = core_filter.filtered_tips();
    assert_ne!(core_tips.len(), 0);

    // Core-only filter MUST NOT advertise optional runtime or Cargo-gated features.
    for tip in &core_tips {
        assert!(
            !tip.contains("/shake images"),
            "leaked inline-images tip: {tip}"
        );
        assert!(!tip.contains("/collab"), "leaked collab tip: {tip}");
        assert!(!tip.contains("/advisor"), "leaked advisor tip: {tip}");
        assert!(
            !tip.contains("ultrathink"),
            "leaked magic-keyword tip: {tip}"
        );
        assert!(!tip.contains("[NO-TERN]"), "leaked tsp-live tip: {tip}");
    }

    // Attempting to enable Cargo-gated features only succeeds if compiled into this binary.
    let requested = FeatureAwareTipsFilter::core_only()
        .with_feature(WelcomeTipFeature::InlineImages, true)
        .with_feature(WelcomeTipFeature::TspLive, true)
        .with_feature(WelcomeTipFeature::Advisor, true);

    assert_eq!(
        requested.is_feature_enabled(WelcomeTipFeature::InlineImages),
        cfg!(feature = "tui-inline-images")
    );
    assert_eq!(
        requested.is_feature_enabled(WelcomeTipFeature::TspLive),
        cfg!(feature = "tui-tsp-live")
    );
    assert!(requested.is_feature_enabled(WelcomeTipFeature::Advisor));

    let tips = requested.filtered_tips();
    assert_eq!(
        tips.iter().any(|tip| tip.contains("/shake images")),
        cfg!(feature = "tui-inline-images")
    );
    assert_eq!(
        tips.iter().any(|tip| tip.contains("tern")),
        cfg!(feature = "tui-tsp-live")
    );
    assert!(tips.iter().any(|tip| tip.contains("/advisor")));

    // Active TSP live session hides `[NO-TERN]` pitch even when `tui-tsp-live` is compiled.
    let inside_tern = requested.with_tsp_session_active(true);
    assert!(
        !inside_tern
            .filtered_tips()
            .iter()
            .any(|tip| tip.contains("[NO-TERN]"))
    );

    // Welcome card helper renders strictly filtered tips.
    let spec = WelcomeCardSpec {
        version: "0.3.0",
        tip_index: 24,
        custom_tip: None,
        intro_started_at_ms: None,
        now_ms: 3_000,
    };
    let lines = render_welcome_card_with_filter(&OmsTheme::dark(), 80, &spec, &core_filter);
    let rendered: String = lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!rendered.contains("/shake images"));
    assert!(!rendered.contains("/collab"));
}

#[test]
fn update_notice_banner_sanitizes_bounds_fields_and_suppresses_matching_versions() {
    let same = UpdateNoticeBanner::new("v1.2.3").with_current_version("1.2.3");
    assert!(!same.is_actionable());
    assert_eq!(same.render_lines(&OmsTheme::dark(), 80).len(), 0);

    let oversized_version = format!("2.0.0\x1b]0;pwn\x07\u{202E}{}", "x".repeat(200));
    let oversized_cmd = format!("oms update\x1b[31m {}", "a".repeat(300));
    let banner = UpdateNoticeBanner::new(&oversized_version)
        .with_current_version("1.9.0")
        .with_update_command(&oversized_cmd)
        .with_summary("Security\x1b[2J polish");

    assert!(banner.is_actionable());
    assert!(banner.latest_version().len() <= MAX_UPDATE_VERSION_BYTES);
    assert!(banner.update_command().len() <= MAX_UPDATE_COMMAND_BYTES);
    assert!(!banner.latest_version().contains('\x1b'));
    assert!(!banner.latest_version().contains('\x07'));
    assert!(!banner.latest_version().contains('\u{202E}'));
    assert_eq!(banner.summary(), Some("Security polish"));

    let lines = banner.render_lines(&OmsTheme::dark(), 64);
    // Long sanitized version causes the command to wrap cleanly onto its own row (6 rows total).
    assert_eq!(lines.len(), 6);
    let compact_lines = UpdateNoticeBanner::new("2.0.0")
        .with_current_version("1.9.0")
        .with_summary("Polish")
        .render_lines(&OmsTheme::dark(), 80);
    assert_eq!(compact_lines.len(), 5);
    let full_text: String = lines
        .iter()
        .flat_map(|line| line.spans.iter().map(|span| span.content.as_ref()))
        .collect();
    assert!(full_text.contains("Update Available"));
    assert!(!full_text.contains('\x1b'));
}

#[test]
fn tui_render_options_clamp_bounds_and_evaluate_motion_and_prepaint_policies() {
    let clamped_low = TuiRenderOptions::default()
        .with_max_fps(0)
        .with_spinner_interval_ms(1);
    assert_eq!(clamped_low.max_fps, MIN_RENDER_FPS);
    assert_eq!(clamped_low.spinner_interval_ms, MIN_SPINNER_INTERVAL_MS);
    assert_eq!(clamped_low.frame_interval(), Duration::from_secs(1));

    let clamped_high = TuiRenderOptions::default()
        .with_max_fps(9_999)
        .with_spinner_interval_ms(999_999);
    assert_eq!(clamped_high.max_fps, MAX_RENDER_FPS);
    assert_eq!(clamped_high.spinner_interval_ms, MAX_SPINNER_INTERVAL_MS);

    let reduced = TuiRenderOptions::default()
        .with_motion_mode(MotionMode::Reduced)
        .with_spinner_interval_ms(50);
    assert_eq!(reduced.spinner_interval_ms, REDUCED_SPINNER_INTERVAL_MS);
    assert!(!reduced.decorative_effects_enabled());

    let static_mode = TuiRenderOptions::default()
        .with_motion_mode(MotionMode::None)
        .with_spinner_interval_ms(120);
    assert_eq!(static_mode.spinner_interval_ms, SPINNER_INTERVAL_STATIC_MS);
    assert_eq!(static_mode.effective_spinner_interval(), None);

    let headless = TuiRenderOptions::default()
        .with_quiet(true)
        .with_no_title(true)
        .with_no_ui(true)
        .with_prepaint(PrepaintMode::Force);
    assert!(!headless.should_render_ui());
    assert!(!headless.title_updates_enabled());
    assert!(!headless.show_startup_chrome());
    assert!(!headless.should_prepaint(true));

    let forced_prepaint = TuiRenderOptions::default()
        .with_quiet(true)
        .with_prepaint(PrepaintMode::Force);
    assert!(forced_prepaint.should_prepaint(false));

    let parsed = scan_prepaint_argv(&[
        "--offline",
        "--config",
        "local.toml\x1b[31m",
        "--prepaint=force",
    ]);
    assert!(parsed.safe);
    assert_eq!(parsed.mode, PrepaintMode::Force);
    assert_eq!(parsed.overlays, vec!["local.toml"]);

    let unsafe_argv = scan_prepaint_argv(&["-p", "hello", "--prepaint=bogus"]);
    assert!(!unsafe_argv.safe);
    assert_eq!(unsafe_argv.mode, PrepaintMode::Off);
}

#[test]
fn prose_masking_handles_ten_thousand_unclosed_html_tags_and_backticks_in_linear_time() {
    let highlighter = MagicKeywordHighlighter::new();

    // 10,000 unclosed HTML tags followed by a standalone magic keyword.
    let unclosed_tags = format!("{} ultrathink", "<a>".repeat(10_000));
    let start_unclosed = Instant::now();
    let hits_unclosed = highlighter.detect(&unclosed_tags);
    assert!(
        start_unclosed.elapsed() < Duration::from_secs(2),
        "unclosed HTML tags must run in linear O(N) time"
    );
    assert_eq!(hits_unclosed.len(), 1);
    assert_eq!(hits_unclosed[0].word, "ultrathink");

    // 10,000 nested opens with a single closing tag at the end before the keyword.
    let single_close = format!("{}chillax</a> ultrathink", "<a>".repeat(10_000));
    let start_nested = Instant::now();
    let hits_nested = highlighter.detect(&single_close);
    assert!(
        start_nested.elapsed() < Duration::from_secs(2),
        "partially closed HTML tags must run in linear O(N) time"
    );
    assert_eq!(hits_nested.len(), 1);
    assert_eq!(hits_nested[0].word, "ultrathink");

    // 5,000 unmatched backticks also stay strictly linear.
    let many_backticks = format!("{} ultrathink", "` ".repeat(5_000));
    let start_bt = Instant::now();
    let hits_bt = highlighter.detect(&many_backticks);
    assert!(
        start_bt.elapsed() < Duration::from_secs(2),
        "unmatched backticks must run in linear O(N) time"
    );
    assert_eq!(hits_bt.len(), 1);
    assert_eq!(hits_bt[0].word, "ultrathink");
}
