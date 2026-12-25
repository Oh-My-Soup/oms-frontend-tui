//! Behavior-named regression tests for interactive TUI state, rendering, overlays, and `R16` isolation.

#![forbid(unsafe_code)]

use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use oms_contracts::{
    BranchId, EngineEvent, HostUiRequest, HostUiResponse, ProviderFinishReason, RunId, SessionId,
    TurnId,
};
use oms_frontend_tui::{
    AtomDocument, AtomKind, ComposerAttachment, ComposerEditor, FrameLayoutMetrics,
    InteractiveRuntimeUpdate, InteractiveTuiSession, KeyDispatchOutcome, MAX_ATOMS_PER_DOCUMENT,
    ModelPickerEntry, NoticeLevel, Overlay, PendingSecretPaste, RewindEntry, SessionEntry,
    TerminalInputEvent, ThinkingEffort, TranscriptEntry, TreeFilter, TreeNodeEntry, TreeNodeRole,
    TrustedTuiApprovalChannel, TuiAction, TuiAppState, UiChromeConfig, UntrustedFrontendUiHandle,
    WorkerRequest, buffer_to_string, dispatch_terminal_key, format_latex_math,
    render_oh_my_soup_frame_with_metrics, render_oh_my_soup_to_test_buffer, scan_pasted_secrets,
    write_osc8_hyperlinks,
};
use ratatui::{
    Terminal,
    backend::{Backend, ClearType, TestBackend, WindowSize},
    buffer::Cell,
    layout::{Position, Size},
};
use tokio::sync::mpsc;

fn press(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ctrl(ch: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL)
}

fn alt(ch: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(ch), KeyModifiers::ALT)
}

fn ctrl_shift(ch: char) -> KeyEvent {
    KeyEvent::new(
        KeyCode::Char(ch),
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    )
}

fn type_str(state: &mut TuiAppState, text: &str) {
    for ch in text.chars() {
        dispatch_terminal_key(state, press(KeyCode::Char(ch)));
    }
}

/// Wrapper around `TestBackend` counting `Backend::clear` calls to verify full terminal redraws.
struct CountingTestBackend {
    inner: TestBackend,
    clear_count: Arc<AtomicUsize>,
}

impl CountingTestBackend {
    fn new(width: u16, height: u16) -> (Self, Arc<AtomicUsize>) {
        let counter = Arc::new(AtomicUsize::new(0));
        (
            Self {
                inner: TestBackend::new(width, height),
                clear_count: Arc::clone(&counter),
            },
            counter,
        )
    }
}

impl Backend for CountingTestBackend {
    fn draw<'a, I>(&mut self, content: I) -> io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        self.inner.draw(content)
    }

    fn hide_cursor(&mut self) -> io::Result<()> {
        self.inner.hide_cursor()
    }

    fn show_cursor(&mut self) -> io::Result<()> {
        self.inner.show_cursor()
    }

    fn get_cursor_position(&mut self) -> io::Result<Position> {
        self.inner.get_cursor_position()
    }

    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> io::Result<()> {
        self.inner.set_cursor_position(position)
    }

    fn clear(&mut self) -> io::Result<()> {
        self.clear_count.fetch_add(1, Ordering::Relaxed);
        self.inner.clear()
    }

    fn clear_region(&mut self, clear_type: ClearType) -> io::Result<()> {
        if matches!(clear_type, ClearType::All) {
            self.clear_count.fetch_add(1, Ordering::Relaxed);
        }
        self.inner.clear_region(clear_type)
    }

    fn size(&self) -> io::Result<Size> {
        self.inner.size()
    }

    fn window_size(&mut self) -> io::Result<WindowSize> {
        self.inner.window_size()
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

// ============================================================================
// Issue 1: Strict UntrustedFrontendUiHandle routing & full-channel preservation
// ============================================================================

#[tokio::test]
async fn host_ui_response_routes_strictly_through_untrusted_handle_without_worker_duplication() {
    let (_ch, driver, _unused_untrusted) =
        TrustedTuiApprovalChannel::new_isolated(4, Duration::from_secs(10));
    let (untrusted_handle, mut host_ui_rx) = UntrustedFrontendUiHandle::new_channel(1);
    let (upd_tx, upd_rx) = mpsc::channel(8);
    let (prompt_tx, _prompt_rx) = mpsc::channel(4);
    let (worker_tx, mut worker_rx) = mpsc::channel(8);

    let mut session =
        InteractiveTuiSession::new(UiChromeConfig::default(), driver, upd_rx, prompt_tx)
            .with_untrusted_ui_handle(untrusted_handle)
            .with_worker_request_tx(worker_tx);

    // 1. Normal reply delivers ONCE to host_ui_rx and NEVER duplicates onto worker_request_tx.
    upd_tx
        .send(InteractiveRuntimeUpdate::Engine(
            EngineEvent::HostUiRequested(HostUiRequest::SelectOption {
                request_id: "ask-route-1".to_owned(),
                prompt: "Pick mode".to_owned(),
                options: vec!["fast".to_owned(), "safe".to_owned()],
            }),
        ))
        .await
        .unwrap();
    session.drain_pending_updates(1_000);
    session
        .handle_key_event(press(KeyCode::Down))
        .await
        .unwrap();
    session
        .handle_key_event(press(KeyCode::Enter))
        .await
        .unwrap();

    assert!(session.state.dock.pending_host_ui.is_none());
    assert_eq!(
        worker_rx.try_recv(),
        Err(mpsc::error::TryRecvError::Empty),
        "HostUiResponded MUST NEVER be duplicated on worker_request_tx"
    );

    // 2. While host_ui_rx (capacity 1) is FULL, answering a second request restores the dialog!
    upd_tx
        .send(InteractiveRuntimeUpdate::Engine(
            EngineEvent::HostUiRequested(HostUiRequest::PromptInput {
                request_id: "ask-route-2".to_owned(),
                prompt: "Enter label".to_owned(),
                placeholder: None,
            }),
        ))
        .await
        .unwrap();
    session.drain_pending_updates(1_100);
    for ch in "release".chars() {
        session
            .handle_key_event(press(KeyCode::Char(ch)))
            .await
            .unwrap();
    }
    session
        .handle_key_event(press(KeyCode::Enter))
        .await
        .unwrap();

    assert!(
        session.state.dock.pending_host_ui.is_some(),
        "pending_host_ui MUST be restored when channel is full (Ok(false))"
    );
    assert_eq!(session.state.host_ui_dialog.input_text(), "release");
    assert!(matches!(
        session.state.transcript.last(),
        Some(TranscriptEntry::Notice {
            level: NoticeLevel::Warning,
            code,
            ..
        }) if code == "HOST_UI_QUEUE_FULL"
    ));
    assert_eq!(worker_rx.try_recv(), Err(mpsc::error::TryRecvError::Empty));

    // Drain the first response, then retry Enter — second response now delivers cleanly!
    assert_eq!(
        host_ui_rx.try_recv().ok(),
        Some(HostUiResponse::OptionSelected {
            request_id: "ask-route-1".to_owned(),
            index: 1,
        })
    );
    session
        .handle_key_event(press(KeyCode::Enter))
        .await
        .unwrap();
    assert!(session.state.dock.pending_host_ui.is_none());
    assert_eq!(
        host_ui_rx.try_recv().ok(),
        Some(HostUiResponse::InputProvided {
            request_id: "ask-route-2".to_owned(),
            value: "release".to_owned(),
        })
    );
    assert_eq!(worker_rx.try_recv(), Err(mpsc::error::TryRecvError::Empty));

    // 3. Closed channel emits HOST_UI_CLOSED warning and still never forwards to worker_request_tx.
    drop(host_ui_rx);
    upd_tx
        .send(InteractiveRuntimeUpdate::Engine(
            EngineEvent::HostUiRequested(HostUiRequest::Notify {
                request_id: "ask-route-3".to_owned(),
                title: "Notice".to_owned(),
                body: "Done".to_owned(),
            }),
        ))
        .await
        .unwrap();
    session.drain_pending_updates(1_200);
    session
        .handle_key_event(press(KeyCode::Char(' ')))
        .await
        .unwrap();
    assert!(matches!(
        session.state.transcript.last(),
        Some(TranscriptEntry::Notice {
            level: NoticeLevel::Warning,
            code,
            ..
        }) if code == "HOST_UI_CLOSED"
    ));
    assert_eq!(worker_rx.try_recv(), Err(mpsc::error::TryRecvError::Empty));
}

#[tokio::test]
async fn host_ui_response_without_untrusted_handle_never_forwards_to_worker_channel() {
    let (_ch, driver, _unused_untrusted) =
        TrustedTuiApprovalChannel::new_isolated(4, Duration::from_secs(10));
    let (_upd_tx, upd_rx) = mpsc::channel(4);
    let (prompt_tx, _prompt_rx) = mpsc::channel(4);
    let (worker_tx, mut worker_rx) = mpsc::channel(8);

    let mut session =
        InteractiveTuiSession::new(UiChromeConfig::default(), driver, upd_rx, prompt_tx)
            .with_worker_request_tx(worker_tx);
    session
        .state
        .apply_event(&EngineEvent::HostUiRequested(HostUiRequest::Notify {
            request_id: "ask-unconnected".to_owned(),
            title: "Info".to_owned(),
            body: "Ping".to_owned(),
        }));
    session
        .handle_key_event(press(KeyCode::Enter))
        .await
        .unwrap();

    assert_eq!(
        worker_rx.try_recv(),
        Err(mpsc::error::TryRecvError::Empty),
        "HostUiResponded MUST NEVER fall back to worker_request_tx when untrusted_ui_handle is None"
    );
    assert!(matches!(
        session.state.transcript.last(),
        Some(TranscriptEntry::Notice {
            level: NoticeLevel::Warning,
            code,
            ..
        }) if code == "HOST_UI_UNCONNECTED"
    ));
}

// ============================================================================
// Issue 2: Thinking Effort Selector interactively reachable via Alt+T & /effort
// ============================================================================

#[tokio::test]
async fn thinking_selector_is_reachable_via_alt_t_and_bare_effort_slash_commands() {
    let mut state = TuiAppState::oh_my_soup();
    state.chrome.thinking_effort = ThinkingEffort::Medium;

    // 1. Alt+T opens ThinkingSelector locally without enqueuing a worker action.
    assert_eq!(
        dispatch_terminal_key(&mut state, alt('t')),
        KeyDispatchOutcome::None
    );
    assert!(matches!(state.overlay(), Some(Overlay::Thinking(_))));
    dispatch_terminal_key(&mut state, press(KeyCode::Down));
    assert_eq!(
        dispatch_terminal_key(&mut state, press(KeyCode::Enter)),
        KeyDispatchOutcome::Action(TuiAction::SelectThinkingEffort {
            effort: ThinkingEffort::High,
        })
    );
    assert_eq!(state.chrome.thinking_effort, ThinkingEffort::High);
    assert!(state.overlay().is_none());

    // 2. Standalone `/effort` and `/think` without arguments open ThinkingSelector.
    for cmd in ["/effort", "/think"] {
        state.composer.set_text(cmd);
        state.composer.dismiss_popup();
        dispatch_terminal_key(&mut state, press(KeyCode::Enter));
        assert!(
            matches!(state.overlay(), Some(Overlay::Thinking(_))),
            "{cmd} should open ThinkingSelector"
        );
        state.close_overlay();
    }

    // 3. InteractiveTuiSession with worker also opens ThinkingSelector on bare `/effort` & `/think`,
    //    while `/effort low` with an explicit argument delegates without opening the selector.
    let (_ch, driver, _untrusted) =
        TrustedTuiApprovalChannel::new_isolated(4, Duration::from_secs(10));
    let (_upd_tx, upd_rx) = mpsc::channel(4);
    let (prompt_tx, _prompt_rx) = mpsc::channel(4);
    let (worker_tx, mut worker_rx) = mpsc::channel(8);
    let mut session =
        InteractiveTuiSession::new(UiChromeConfig::default(), driver, upd_rx, prompt_tx)
            .with_worker_request_tx(worker_tx);

    session.state.composer.set_text("/think");
    session.state.composer.dismiss_popup();
    session
        .handle_key_event(press(KeyCode::Enter))
        .await
        .unwrap();
    assert!(matches!(
        session.state.overlay(),
        Some(Overlay::Thinking(_))
    ));
    assert_eq!(
        worker_rx.try_recv().ok(),
        Some(WorkerRequest::Command("/think".to_owned()))
    );
    session.state.close_overlay();

    session.state.composer.set_text("/effort low");
    session.state.composer.dismiss_popup();
    session
        .handle_key_event(press(KeyCode::Enter))
        .await
        .unwrap();
    assert!(session.state.overlay().is_none());
    assert_eq!(
        worker_rx.try_recv().ok(),
        Some(WorkerRequest::Command("/effort low".to_owned()))
    );
}

// ============================================================================
// Local-only shortcuts never consume worker queue capacity
// ============================================================================

#[tokio::test]
async fn local_ui_shortcuts_never_consume_worker_queue_and_alt_t_opens_when_queue_is_full() {
    let (_ch, driver, _untrusted) =
        TrustedTuiApprovalChannel::new_isolated(4, Duration::from_secs(10));
    let (_upd_tx, upd_rx) = mpsc::channel(4);
    let (prompt_tx, _prompt_rx) = mpsc::channel(4);
    let (worker_tx, mut worker_rx) = mpsc::channel(32);

    let mut session =
        InteractiveTuiSession::new(UiChromeConfig::default(), driver, upd_rx, prompt_tx)
            .with_worker_request_tx(worker_tx);

    // Pressing Ctrl+T 40 times, plus Ctrl+Shift+O, Alt+O, and Alt+/ must NEVER enqueue onto worker_rx.
    for _ in 0..40 {
        session.handle_key_event(ctrl('t')).await.unwrap();
    }
    session.handle_key_event(ctrl_shift('O')).await.unwrap();
    session.handle_key_event(alt('o')).await.unwrap();
    session.handle_key_event(alt('/')).await.unwrap();
    assert!(matches!(
        session.state.overlay(),
        Some(Overlay::TranscriptSearch(_))
    ));
    session.state.close_overlay();
    assert_eq!(worker_rx.try_recv(), Err(mpsc::error::TryRecvError::Empty));

    // Subsequent prompt submission succeeds cleanly without QUEUE_FULL!
    session.state.composer.set_text("hello after toggles");
    session
        .handle_key_event(press(KeyCode::Enter))
        .await
        .unwrap();
    assert_eq!(
        worker_rx.try_recv().ok(),
        Some(WorkerRequest::Prompt("hello after toggles".to_owned()))
    );

    // Fill the entire 32-slot worker queue, then press Alt+T: ThinkingSelector still opens cleanly!
    let (full_tx, _full_rx) = mpsc::channel(1);
    full_tx
        .try_send(WorkerRequest::Prompt("busy".to_owned()))
        .unwrap();
    let (_ch2, driver2, _untrusted2) =
        TrustedTuiApprovalChannel::new_isolated(4, Duration::from_secs(10));
    let (_upd_tx2, upd_rx2) = mpsc::channel(4);
    let (prompt_tx2, _prompt_rx2) = mpsc::channel(4);
    let mut full_session =
        InteractiveTuiSession::new(UiChromeConfig::default(), driver2, upd_rx2, prompt_tx2)
            .with_worker_request_tx(full_tx);
    let notices_before = full_session.state.transcript.len();
    full_session.handle_key_event(alt('t')).await.unwrap();
    assert!(matches!(
        full_session.state.overlay(),
        Some(Overlay::Thinking(_))
    ));
    assert_eq!(full_session.state.transcript.len(), notices_before);
}

// ============================================================================
// Issue 4: #undo prompt action undoes prior edit instead of restoring #und / #
// ============================================================================

#[test]
fn hash_undo_typed_char_by_char_undoes_prior_edit_cleanly() {
    let mut state = TuiAppState::oh_my_soup();
    state.composer.set_text("hello ");
    state.composer.insert_str("world ");
    assert_eq!(state.composer.text(), "hello world ");

    // Type `#undo` char-by-char and press Enter to run the `#undo` prompt action.
    type_str(&mut state, "#undo");
    assert!(state.active_completion_popup().is_some());
    dispatch_terminal_key(&mut state, press(KeyCode::Enter));
    assert_eq!(
        state.composer.text(),
        "hello ",
        "#undo must undo `world `, never restore `#und` or `#`"
    );

    // Redo (`Ctrl+^`) restores `"hello world "`, NOT `"hello world #undo"`.
    dispatch_terminal_key(&mut state, ctrl('^'));
    assert_eq!(state.composer.text(), "hello world ");

    // Typing `#unx<BS>do` (with typo correction) still cleanly undoes the prior edit!
    type_str(&mut state, "#unx");
    dispatch_terminal_key(&mut state, press(KeyCode::Backspace));
    type_str(&mut state, "do");
    assert!(state.active_completion_popup().is_some());
    dispatch_terminal_key(&mut state, press(KeyCode::Enter));
    assert_eq!(state.composer.text(), "hello ");

    // Also works with partial prefix `#u` + Tab after a space!
    state.composer.set_text("alpha");
    state.composer.insert_str(" beta");
    type_str(&mut state, " #u");
    assert!(state.active_completion_popup().is_some());
    dispatch_terminal_key(&mut state, press(KeyCode::Tab));
    assert_eq!(state.composer.text(), "alpha beta");
    dispatch_terminal_key(&mut state, ctrl('-'));
    assert_eq!(state.composer.text(), "alpha");

    // Typing `#undo` from an empty draft stays empty (never leaves `#und` or `#`).
    let mut empty = TuiAppState::oh_my_soup();
    type_str(&mut empty, "#undo");
    dispatch_terminal_key(&mut empty, press(KeyCode::Enter));
    assert_eq!(empty.composer.text(), "");
}

// ============================================================================
// Issue 6: Interactive Alt+E paste chip expansion, UTF-8 boundary safety & atom cap
// ============================================================================

#[tokio::test]
async fn alt_e_expands_paste_chip_interactively_and_atom_doc_handles_mid_char_and_atom_cap() {
    let (_ch, driver, _untrusted) =
        TrustedTuiApprovalChannel::new_isolated(4, Duration::from_secs(10));
    let (_upd_tx, upd_rx) = mpsc::channel(4);
    let (prompt_tx, _prompt_rx) = mpsc::channel(4);
    let mut session =
        InteractiveTuiSession::new(UiChromeConfig::default(), driver, upd_rx, prompt_tx);

    let big_paste = (1..=14)
        .map(|num| format!("line-{num:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    session.handle_paste(&big_paste);
    assert_eq!(session.state.composer.text(), "[Paste #1 · 14 lines]");

    // Alt+E expands the collapsed `[Paste #1]` chip interactively via keyboard!
    session.handle_key_event(alt('e')).await.unwrap();
    assert_eq!(session.state.composer.text(), big_paste);
    assert_eq!(session.state.composer.document().atoms(), []);

    // Ctrl+- restores the collapsed chip cleanly.
    session.handle_key_event(ctrl('-')).await.unwrap();
    assert_eq!(session.state.composer.text(), "[Paste #1 · 14 lines]");

    // Non-char-boundary offsets on multi-byte UTF-8 MUST NEVER panic across public APIs!
    let sample = "a🦀é€z";
    for offset in 0..=sample.len() + 4 {
        let mut doc = AtomDocument::from_plain_text(sample);
        let _ = doc.insert_atom(
            offset,
            "[chip]",
            AtomKind::Attachment(ComposerAttachment::file(1, "chip", "chip", None, None)),
        );
        assert!(doc.text().contains("[chip]"));

        let mut doc2 = AtomDocument::from_plain_text(sample);
        let _ = doc2.replace_plain_range(offset, offset.saturating_add(1), "X");
        assert!(doc2.text().contains('X'));

        let mut editor = ComposerEditor::new();
        editor.set_text(sample);
        editor.replace_range(offset, offset.saturating_add(2), "Y");
        assert!(editor.text().contains('Y'));
    }

    // Reaching MAX_ATOMS_PER_DOCUMENT MUST insert subsequent large pastes verbatim (never drop content!).
    let mut doc = AtomDocument::new();
    for idx in 0..MAX_ATOMS_PER_DOCUMENT {
        let pos = doc.text().len();
        let id = u64::try_from(idx + 1).unwrap_or(u64::MAX);
        let name = format!("f{idx}");
        let _ = doc.insert_atom(
            pos,
            format!("[{name}]"),
            AtomKind::Attachment(ComposerAttachment::file(id, &name, &name, None, None)),
        );
    }
    assert_eq!(doc.atoms().len(), MAX_ATOMS_PER_DOCUMENT);
    let (_, paste_num) = doc.insert_collapsed_paste(doc.text().len(), big_paste.clone());
    assert_eq!(paste_num, 0);
    assert!(
        doc.expand_for_submission().ends_with(&big_paste),
        "pasted content MUST NOT be silently dropped at MAX_ATOMS_PER_DOCUMENT"
    );

    let mut editor = ComposerEditor::new();
    for idx in 0..MAX_ATOMS_PER_DOCUMENT {
        let id = u64::try_from(idx + 1).unwrap_or(u64::MAX);
        let name = format!("f{idx}");
        let _ = editor.insert_atom(
            format!("[{name}]"),
            AtomKind::Attachment(ComposerAttachment::file(id, &name, &name, None, None)),
        );
    }
    assert_eq!(editor.insert_pasted_text(&big_paste, false), None);
    assert!(editor.expanded_text().ends_with(&big_paste));
}

// ============================================================================
// Issue 7: OSC 8 Markdown wiring & bounded LaTeX recursion
// ============================================================================

#[test]
fn markdown_links_populate_osc8_hyperlinks_without_link_hints_and_format_latex_bounds_depth() {
    let mut state = TuiAppState::oh_my_soup();
    state.chrome.show_welcome = false;
    state.chrome.show_link_hints = false;
    let sid = SessionId::initial();
    let tid = TurnId::initial();
    state.apply_event(&EngineEvent::AssistantTextDelta {
        session_id: sid,
        turn_id: tid,
        delta: "Read [OMS Docs](https://oms.dev/docs) now.".to_owned(),
    });
    state.apply_event(&EngineEvent::TurnCompleted {
        session_id: sid,
        run_id: RunId::initial(),
        turn_id: tid,
        finish_reason: ProviderFinishReason::Stop,
    });

    let mut terminal = Terminal::new(TestBackend::new(80, 12)).unwrap();
    let mut metrics = FrameLayoutMetrics::default();
    terminal
        .draw(|frame| {
            metrics = render_oh_my_soup_frame_with_metrics(frame, &state);
        })
        .unwrap();
    let snap = buffer_to_string(terminal.backend().buffer());
    assert!(snap.contains("Read OMS Docs now."), "{snap}");
    assert!(
        !snap.contains("[1]"),
        "link hints are off, so prose stays clean:\n{snap}"
    );

    assert_eq!(metrics.hyperlinks.len(), 1);
    let link = &metrics.hyperlinks[0];
    assert_eq!(link.label, "OMS Docs");
    assert_eq!(link.url, "https://oms.dev/docs");
    assert_eq!(link.id, "oms-link-e0-1");
    assert_eq!(
        link.osc8,
        "\x1b]8;id=oms-link-e0-1;https://oms.dev/docs\x1b\\OMS Docs\x1b]8;;\x1b\\"
    );

    let mut wire = Vec::new();
    let theme = state.chrome.resolved_theme();
    write_osc8_hyperlinks(
        &mut wire,
        &metrics.hyperlinks,
        &theme,
        false,
        metrics.cursor_pos,
    )
    .unwrap();
    let emitted = String::from_utf8(wire).unwrap();
    assert!(emitted.contains(&link.osc8), "{emitted:?}");

    // Deeply nested LaTeX math MUST NOT stack overflow!
    let deep_sqrt = format!("{}x{}", "\\sqrt{".repeat(2_000), "}".repeat(2_000));
    let deep_frac = format!("{}1{}", "\\frac{".repeat(2_000), "}{2}".repeat(2_000));
    let deep_superscript = format!("a{}1{}", "^{".repeat(2_000), "}".repeat(2_000));
    let deep_subscript = format!("a{}1{}", "_{".repeat(2_000), "}".repeat(2_000));
    for expr in [&deep_sqrt, &deep_frac, &deep_superscript, &deep_subscript] {
        let formatted = format_latex_math(expr);
        assert_ne!(formatted, "");
    }
}

#[test]
fn multiple_visible_assistant_messages_emit_distinct_osc8_hyperlink_ids() {
    use std::collections::HashSet;

    let mut state = TuiAppState::oh_my_soup();
    state.chrome.show_welcome = false;
    state.chrome.show_link_hints = false;
    let sid = SessionId::initial();
    let first_turn = TurnId::initial();
    let second_turn = TurnId::new(2);

    // Entry 0: user prompt
    state.push_user_message("Show the references.");
    // Entry 1: first assistant message with two distinct links
    state.apply_event(&EngineEvent::AssistantTextDelta {
        session_id: sid,
        turn_id: first_turn,
        delta: "See [Docs](https://oms.dev/docs) and [Specs](https://oms.dev/specs).".to_owned(),
    });
    state.apply_event(&EngineEvent::TurnCompleted {
        session_id: sid,
        run_id: RunId::initial(),
        turn_id: first_turn,
        finish_reason: ProviderFinishReason::Stop,
    });
    // Entry 2: second user prompt
    state.push_user_message("And the guide?");
    // Entry 3: second assistant message with a different URI
    state.apply_event(&EngineEvent::AssistantTextDelta {
        session_id: sid,
        turn_id: second_turn,
        delta: "Open [Guide](https://oms.dev/guide) next.".to_owned(),
    });
    state.apply_event(&EngineEvent::TurnCompleted {
        session_id: sid,
        run_id: RunId::initial(),
        turn_id: second_turn,
        finish_reason: ProviderFinishReason::Stop,
    });
    // Entry 4: third assistant message sharing `second_turn` and identical label/URI
    state.transcript.push(TranscriptEntry::Assistant {
        turn_id: second_turn,
        text: "Repeat [Guide](https://oms.dev/guide) link.".to_owned(),
        completed: true,
        finish_reason: Some(ProviderFinishReason::Stop),
    });

    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    let mut metrics = FrameLayoutMetrics::default();
    terminal
        .draw(|frame| {
            metrics = render_oh_my_soup_frame_with_metrics(frame, &state);
        })
        .unwrap();

    assert_eq!(metrics.hyperlinks.len(), 4);
    let ids: Vec<&str> = metrics
        .hyperlinks
        .iter()
        .map(|link| link.id.as_str())
        .collect();
    assert_eq!(
        ids,
        vec![
            "oms-link-e1-1",
            "oms-link-e1-2",
            "oms-link-e3-1",
            "oms-link-e4-1"
        ]
    );
    let unique_ids: HashSet<&str> = ids.iter().copied().collect();
    assert_eq!(unique_ids.len(), metrics.hyperlinks.len());

    let mut wire = Vec::new();
    let theme = state.chrome.resolved_theme();
    write_osc8_hyperlinks(
        &mut wire,
        &metrics.hyperlinks,
        &theme,
        false,
        metrics.cursor_pos,
    )
    .unwrap();
    let emitted = String::from_utf8(wire).unwrap();
    for expected in [
        "\x1b]8;id=oms-link-e1-1;https://oms.dev/docs\x1b\\Docs\x1b]8;;\x1b\\",
        "\x1b]8;id=oms-link-e1-2;https://oms.dev/specs\x1b\\Specs\x1b]8;;\x1b\\",
        "\x1b]8;id=oms-link-e3-1;https://oms.dev/guide\x1b\\Guide\x1b]8;;\x1b\\",
        "\x1b]8;id=oms-link-e4-1;https://oms.dev/guide\x1b\\Guide\x1b]8;;\x1b\\",
    ] {
        assert!(emitted.contains(expected), "{emitted:?}");
    }

    // Shifting transcript entries updates cached entry-scoped IDs without collisions.
    state.transcript.remove(0);
    terminal
        .draw(|frame| {
            metrics = render_oh_my_soup_frame_with_metrics(frame, &state);
        })
        .unwrap();
    let shifted_ids: Vec<&str> = metrics
        .hyperlinks
        .iter()
        .map(|link| link.id.as_str())
        .collect();
    assert_eq!(
        shifted_ids,
        vec![
            "oms-link-e0-1",
            "oms-link-e0-2",
            "oms-link-e2-1",
            "oms-link-e3-1"
        ]
    );
}

// ============================================================================
// Issue 8: Alt+L terminal.clear(), Ctrl+G suspend/edit/resume & ExternalEditApplied
// ============================================================================

#[tokio::test]
async fn alt_l_clears_terminal_and_ctrl_g_suspends_applies_edit_and_resumes() {
    let (_ch, driver, _untrusted) =
        TrustedTuiApprovalChannel::new_isolated(4, Duration::from_secs(10));
    let (upd_tx, upd_rx) = mpsc::channel(8);
    let (prompt_tx, _prompt_rx) = mpsc::channel(4);
    let (input_tx, mut input_rx) = mpsc::channel(16);

    let mut session =
        InteractiveTuiSession::new(UiChromeConfig::default(), driver, upd_rx, prompt_tx)
            .with_frame_interval(Duration::from_millis(10));
    session.state.composer.set_text("before editor");

    // Queue Alt+L (must trigger terminal.clear), then Ctrl+G (must suspend, invoke editor, clear, resume),
    // then Ctrl+Q to exit cleanly.
    let feeder = tokio::spawn(async move {
        input_tx
            .send(Ok(TerminalInputEvent::Key(alt('l'))))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(30)).await;
        input_tx
            .send(Ok(TerminalInputEvent::Key(ctrl('g'))))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(30)).await;
        input_tx
            .send(Ok(TerminalInputEvent::Key(ctrl('q'))))
            .await
            .unwrap();
    });

    let (backend, clear_count) = CountingTestBackend::new(80, 24);
    let mut terminal = Terminal::new(backend).unwrap();
    let mut seen_drafts = Vec::new();
    tokio::time::timeout(
        Duration::from_secs(2),
        session.run_with_external_editor_handler(&mut terminal, &mut input_rx, |draft| {
            seen_drafts.push(draft);
            Ok("edited via $EDITOR\r\n\x1b[31mclean\x1b[0m".to_owned())
        }),
    )
    .await
    .expect("session exits promptly on Ctrl+Q")
    .unwrap();
    feeder.await.unwrap();

    assert_eq!(seen_drafts, vec!["before editor".to_owned()]);
    assert_eq!(session.state.composer.text(), "edited via $EDITOR\nclean");
    // At least 2 clears: one for Alt+L redraw and one upon resuming after Ctrl+G external edit!
    assert!(
        clear_count.load(Ordering::Relaxed) >= 2,
        "expected >= 2 terminal.clear() calls (Alt+L + Ctrl+G resume), got {}",
        clear_count.load(Ordering::Relaxed)
    );

    // Runtime update return path (`InteractiveRuntimeUpdate::ExternalEditApplied`) also sanitizes & applies!
    upd_tx
        .send(InteractiveRuntimeUpdate::ExternalEditApplied(
            "host edited\r\n\x1b[32mline 2\x1b[0m".to_owned(),
        ))
        .await
        .unwrap();
    session.drain_pending_updates(5_000);
    assert_eq!(session.state.composer.text(), "host edited\nline 2");
}

// ============================================================================
// Issue 9: Sound Eq for ModelPickerEntry over Option<f64> cost fields
// ============================================================================

#[test]
fn model_picker_entry_eq_is_total_across_nan_infinities_and_signed_zero() {
    let make = |inp: Option<f64>, out: Option<f64>| ModelPickerEntry {
        model_id: "claude".to_owned(),
        display_name: "Claude".to_owned(),
        provider: "anthropic".to_owned(),
        context_window: 200_000,
        input_cost_per_million: inp,
        output_cost_per_million: out,
        supports_thinking: true,
        supports_vision: true,
        is_active: false,
    };

    let with_nan = make(Some(f64::NAN), Some(-f64::NAN));
    let with_nan_two = make(Some(f64::NAN), Some(f64::NAN));
    assert_eq!(with_nan, with_nan);
    assert_eq!(with_nan, with_nan_two);
    assert_eq!(with_nan_two, with_nan);
    assert_eq!(make(Some(-0.0), Some(0.0)), make(Some(0.0), Some(-0.0)));
    assert_eq!(
        make(Some(f64::INFINITY), Some(f64::NEG_INFINITY)),
        make(Some(f64::INFINITY), Some(f64::NEG_INFINITY))
    );
    assert_ne!(with_nan, make(None, None));
}

// ============================================================================
// Collapsed paste preservation across history navigation and kill-ring yank/pop
// ============================================================================

#[tokio::test]
async fn history_navigation_and_kill_ring_preserve_collapsed_paste_atoms() {
    let (_ch, driver, _untrusted) =
        TrustedTuiApprovalChannel::new_isolated(4, Duration::from_secs(10));
    let (_upd_tx, upd_rx) = mpsc::channel(4);
    let (prompt_tx, mut prompt_rx) = mpsc::channel(8);
    let mut session =
        InteractiveTuiSession::new(UiChromeConfig::default(), driver, upd_rx, prompt_tx);

    // Record one prompt in history so Up/Down navigates history.
    session.state.composer.set_text("previous prompt");
    assert_eq!(session.state.composer.take_submission(), "previous prompt");

    let big_paste = (1..=12)
        .map(|num| format!("pasted-line-{num:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    session.handle_paste(&big_paste);
    assert_eq!(session.state.composer.text(), "[Paste #1 · 12 lines]");
    assert_eq!(session.state.composer.document().atoms().len(), 1);

    // 1. History Up -> Down must preserve the AtomDocument, NOT flatten into literal label text!
    session.handle_key_event(press(KeyCode::Up)).await.unwrap();
    assert_eq!(session.state.composer.text(), "previous prompt");
    session
        .handle_key_event(press(KeyCode::Down))
        .await
        .unwrap();
    assert_eq!(session.state.composer.text(), "[Paste #1 · 12 lines]");
    assert_eq!(session.state.composer.document().atoms().len(), 1);
    assert_eq!(session.state.composer.expanded_text(), big_paste);

    // 2. Ctrl+U over a paste chip followed by Ctrl+Y must preserve the full paste payload!
    session.handle_key_event(ctrl('u')).await.unwrap();
    assert!(session.state.composer.is_empty());
    session.handle_key_event(ctrl('y')).await.unwrap();
    assert_eq!(session.state.composer.text(), "[Paste #1 · 12 lines]");
    assert_eq!(session.state.composer.document().atoms().len(), 1);
    assert_eq!(session.state.composer.expanded_text(), big_paste);

    // 3. Ctrl+W over a paste chip after plain prefix, plus Alt+Y yank-pop rotation across a second kill!
    session.state.composer.move_home();
    session.state.composer.insert_str("review ");
    session.state.composer.move_end();
    session.handle_key_event(ctrl('w')).await.unwrap();
    assert_eq!(session.state.composer.text(), "review ");
    // Kill a plain word on a separate chain, then yank and rotate back to the paste chip!
    session.state.composer.insert_str("plain");
    session.handle_key_event(ctrl('w')).await.unwrap();
    session.handle_key_event(ctrl('y')).await.unwrap();
    assert_eq!(session.state.composer.text(), "review plain");
    session.handle_key_event(alt('y')).await.unwrap();
    assert_eq!(
        session.state.composer.text(),
        "review [Paste #1 · 12 lines]"
    );
    assert_eq!(session.state.composer.document().atoms().len(), 1);

    // Submitting expands the yanked chip into the full 12-line payload.
    session
        .handle_key_event(press(KeyCode::Enter))
        .await
        .unwrap();
    assert_eq!(
        prompt_rx.try_recv().ok(),
        Some(format!("review {big_paste}"))
    );
}

// ============================================================================
// Unconnected worker sends prefix drafts as prompts and warns on worker actions
// ============================================================================

#[tokio::test]
async fn unconnected_worker_sends_prefix_drafts_as_prompts_and_warns_on_worker_actions() {
    let (_ch, driver, _untrusted) =
        TrustedTuiApprovalChannel::new_isolated(4, Duration::from_secs(10));
    let (_upd_tx, upd_rx) = mpsc::channel(4);
    let (prompt_tx, mut prompt_rx) = mpsc::channel(16);
    // Deliberately omit `.with_worker_request_tx(...)` (matches `oms tui` in `oms-engine`).
    let mut session =
        InteractiveTuiSession::new(UiChromeConfig::default(), driver, upd_rx, prompt_tx);

    let drafts = [
        "$5 per seat is too much, propose tiers",
        "!important note for the model",
        "-> continue explaining the architecture",
        ".",
        "$$budget summary",
        "!!urgent question",
    ];
    for draft in drafts {
        session.state.composer.set_text(draft);
        session
            .handle_key_event(press(KeyCode::Enter))
            .await
            .unwrap();
        assert_eq!(
            prompt_rx.try_recv().ok().as_deref(),
            Some(draft),
            "prefix draft `{draft}` must be sent as a prompt when no worker is connected"
        );
    }

    // Non-text worker actions (RetryLastTurn, OpenModelPicker, Suspend) revert local UI mutations
    // and emit a clear WORKER_UNCONNECTED warning notice.
    for key in [press(KeyCode::F(5)), alt('p'), ctrl('z')] {
        let notices_before = session.state.transcript.len();
        session.handle_key_event(key).await.unwrap();
        assert!(
            session.state.overlay().is_none(),
            "overlay must not remain open when no worker can handle {key:?}"
        );
        assert_eq!(session.state.transcript.len(), notices_before + 1);
        assert!(matches!(
            session.state.transcript.last(),
            Some(TranscriptEntry::Notice {
                level: NoticeLevel::Warning,
                code,
                ..
            }) if code == "WORKER_UNCONNECTED"
        ));
    }

    // Purely local UI toggles (Ctrl+T, Alt+O, Alt+/) continue working without spurious errors.
    let len_before_local = session.state.transcript.len();
    session.handle_key_event(ctrl('t')).await.unwrap();
    assert!(session.state.chrome.show_thinking);
    session.handle_key_event(alt('o')).await.unwrap();
    assert!(session.state.chrome.show_link_hints);
    session.handle_key_event(alt('/')).await.unwrap();
    assert!(matches!(
        session.state.overlay(),
        Some(Overlay::TranscriptSearch(_))
    ));
    assert_eq!(session.state.transcript.len(), len_before_local);
}

// ============================================================================
// HostUiDialog scrolling, reserved input row, multi-line prompts, strict responses
// ============================================================================

#[test]
fn host_ui_dialog_scrolls_selected_option_reserves_input_and_splits_multiline_prompts() {
    let mut state = TuiAppState::oh_my_soup();
    state.chrome.show_welcome = false;

    // 1. 30 options on a 24-row terminal: moving to option 25 keeps option 25 visible on screen!
    let options: Vec<String> = (1..=30).map(|idx| format!("option-{idx:02}")).collect();
    state.apply_event(&EngineEvent::HostUiRequested(HostUiRequest::SelectOption {
        request_id: "scroll-opts".to_owned(),
        prompt: "Line one of prompt\nLine two of prompt\nLine three of prompt".to_owned(),
        options,
    }));
    for _ in 0..24 {
        dispatch_terminal_key(&mut state, press(KeyCode::Down));
    }
    let snap = buffer_to_string(&render_oh_my_soup_to_test_buffer(&state, 80, 24));
    assert!(
        snap.contains("option-25"),
        "option 25 must scroll into view:\n{snap}"
    );
    assert!(snap.contains("Line one of prompt"), "{snap}");
    assert!(snap.contains("Line two of prompt"), "{snap}");
    assert!(snap.contains("Line three of prompt"), "{snap}");
    // Every boxed dialog row must keep its right border at column 79 (no border shift from `\n`).
    for line in snap.lines().filter(|line| line.starts_with('│')) {
        assert!(
            line.ends_with('│'),
            "dialog row broke right border alignment: {line:?}"
        );
        assert_eq!(line.chars().count(), 80, "unexpected row width: {line:?}");
    }

    // 2. PromptInput with a 30-line prompt on a 16-row terminal always keeps the input row visible!
    let long_prompt = (1..=30)
        .map(|idx| format!("prompt-paragraph-{idx:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    state.apply_event(&EngineEvent::HostUiRequested(HostUiRequest::PromptInput {
        request_id: "long-input".to_owned(),
        prompt: long_prompt,
        placeholder: Some("enter value".to_owned()),
    }));
    type_str(&mut state, "typed-value-42");
    let input_snap = buffer_to_string(&render_oh_my_soup_to_test_buffer(&state, 80, 16));
    assert!(
        input_snap.contains("> typed-value-42_"),
        "PromptInput field must remain visible under a long prompt:\n{input_snap}"
    );

    // 3. Multi-line Notify body splits at `\n` with aligned right borders.
    state.apply_event(&EngineEvent::HostUiRequested(HostUiRequest::Notify {
        request_id: "multi-notify".to_owned(),
        title: "Build Status".to_owned(),
        body: "Alpha row\nBeta row\nGamma row".to_owned(),
    }));
    let notify_snap = buffer_to_string(&render_oh_my_soup_to_test_buffer(&state, 70, 20));
    assert!(notify_snap.contains("Alpha row"), "{notify_snap}");
    assert!(notify_snap.contains("Beta row"), "{notify_snap}");
    assert!(notify_snap.contains("Gamma row"), "{notify_snap}");
    for line in notify_snap.lines().filter(|line| line.starts_with('│')) {
        assert!(line.ends_with('│'), "notify row broke border: {line:?}");
        assert_eq!(line.chars().count(), 70, "unexpected row width: {line:?}");
    }
}

#[test]
fn host_ui_dialog_scrolls_long_notify_and_select_option_prompt_with_overflow_indicators() {
    let mut state = TuiAppState::oh_my_soup();
    state.chrome.show_welcome = false;

    // 1. Long 40-line Notify on a 24-row terminal: shows overflow indicator and scrolls via PageDown/PageUp/Up/Down/End/Home.
    let body = (1..=40)
        .map(|idx| format!("notify-line-{idx:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    state.apply_event(&EngineEvent::HostUiRequested(HostUiRequest::Notify {
        request_id: "long-notify".to_owned(),
        title: "Release Notes".to_owned(),
        body,
    }));

    let top_snap = buffer_to_string(&render_oh_my_soup_to_test_buffer(&state, 80, 24));
    assert!(top_snap.contains("notify-line-01"), "{top_snap}");
    assert!(!top_snap.contains("notify-line-40"), "{top_snap}");
    assert!(
        top_snap.contains("more lines below") && top_snap.contains("PgUp/PgDn"),
        "expected visible overflow indicator on long Notify:\n{top_snap}"
    );
    assert!(
        top_snap.contains("/40"),
        "expected line range total in Notify title:\n{top_snap}"
    );

    // PageDown advances to later lines and reveals both above/below indicators.
    dispatch_terminal_key(&mut state, press(KeyCode::PageDown));
    let mid_snap = buffer_to_string(&render_oh_my_soup_to_test_buffer(&state, 80, 24));
    assert!(!mid_snap.contains("notify-line-01"), "{mid_snap}");
    assert!(
        mid_snap.contains("above") && mid_snap.contains("below"),
        "expected above+below scroll indicator mid-document:\n{mid_snap}"
    );

    // End jumps all the way to line 40; Home returns cleanly to line 1.
    dispatch_terminal_key(&mut state, press(KeyCode::End));
    let end_snap = buffer_to_string(&render_oh_my_soup_to_test_buffer(&state, 80, 24));
    assert!(end_snap.contains("notify-line-40"), "{end_snap}");
    assert!(end_snap.contains("more lines above"), "{end_snap}");

    dispatch_terminal_key(&mut state, press(KeyCode::Home));
    let back_top = buffer_to_string(&render_oh_my_soup_to_test_buffer(&state, 80, 24));
    assert!(back_top.contains("notify-line-01"), "{back_top}");

    // 2. Long 30-line SelectOption prompt on 24-row terminal: PageDown scrolls prompt text while
    //    Up/Down still select options and never silently truncate without scrollability.
    let long_prompt = (1..=30)
        .map(|idx| format!("question-detail-{idx:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    state.apply_event(&EngineEvent::HostUiRequested(HostUiRequest::SelectOption {
        request_id: "long-select".to_owned(),
        prompt: long_prompt,
        options: vec![
            "Approve Plan A".to_owned(),
            "Approve Plan B".to_owned(),
            "Cancel".to_owned(),
        ],
    }));

    let sel_top = buffer_to_string(&render_oh_my_soup_to_test_buffer(&state, 80, 24));
    assert!(sel_top.contains("question-detail-01"), "{sel_top}");
    assert!(!sel_top.contains("question-detail-30"), "{sel_top}");
    assert!(
        sel_top.contains("more lines below") && sel_top.contains("Approve Plan A"),
        "SelectOption must show both overflow indicator and options:\n{sel_top}"
    );

    // PageDown scrolls prompt text until line 30 is visible; Down still selects option 2!
    for _ in 0..4 {
        dispatch_terminal_key(&mut state, press(KeyCode::PageDown));
        let _ = render_oh_my_soup_to_test_buffer(&state, 80, 24);
    }
    let sel_bottom = buffer_to_string(&render_oh_my_soup_to_test_buffer(&state, 80, 24));
    assert!(
        sel_bottom.contains("question-detail-30"),
        "PageDown must scroll SelectOption prompt to its final line:\n{sel_bottom}"
    );
    dispatch_terminal_key(&mut state, press(KeyCode::Down));
    assert_eq!(
        dispatch_terminal_key(&mut state, press(KeyCode::Enter)),
        KeyDispatchOutcome::Action(TuiAction::HostUiResponded(HostUiResponse::OptionSelected {
            request_id: "long-select".to_owned(),
            index: 1,
        }))
    );

    // 3. Long PromptInput prompt also scrolls via PageDown/Up/Down while keeping input visible.
    let input_prompt = (1..=30)
        .map(|idx| format!("input-instruction-{idx:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    state.apply_event(&EngineEvent::HostUiRequested(HostUiRequest::PromptInput {
        request_id: "long-prompt-input".to_owned(),
        prompt: input_prompt,
        placeholder: Some("answer".to_owned()),
    }));
    let inp_top = buffer_to_string(&render_oh_my_soup_to_test_buffer(&state, 80, 18));
    assert!(inp_top.contains("input-instruction-01"), "{inp_top}");
    assert!(inp_top.contains("more lines below"), "{inp_top}");
    dispatch_terminal_key(&mut state, press(KeyCode::End));
    let inp_end = buffer_to_string(&render_oh_my_soup_to_test_buffer(&state, 80, 18));
    assert!(inp_end.contains("input-instruction-30"), "{inp_end}");
    assert!(inp_end.contains("> answer"), "{inp_end}");
}

#[test]
fn select_option_never_emits_input_provided_even_with_commas_or_space_and_n_keys() {
    let mut state = TuiAppState::oh_my_soup();
    state.apply_event(&EngineEvent::HostUiRequested(HostUiRequest::SelectOption {
        request_id: "strict-opt".to_owned(),
        prompt: "Pick one".to_owned(),
        options: vec![
            "alpha, beta".to_owned(),
            "gamma, delta".to_owned(),
            "epsilon".to_owned(),
        ],
    }));
    // Pressing Space or 'n' must NEVER toggle multi-select or attach notes.
    dispatch_terminal_key(&mut state, press(KeyCode::Char(' ')));
    dispatch_terminal_key(&mut state, press(KeyCode::Char('n')));
    type_str(&mut state, "ignored note");
    dispatch_terminal_key(&mut state, press(KeyCode::Down));
    dispatch_terminal_key(&mut state, press(KeyCode::Char(' ')));
    let outcome = dispatch_terminal_key(&mut state, press(KeyCode::Enter));
    assert_eq!(
        outcome,
        KeyDispatchOutcome::Action(TuiAction::HostUiResponded(HostUiResponse::OptionSelected {
            request_id: "strict-opt".to_owned(),
            index: 1,
        }))
    );
}

// ============================================================================
// SessionPicker delete confirmation & non-optimistic row retention
// ============================================================================

#[tokio::test]
async fn session_picker_delete_requires_confirmation_and_keeps_row_until_host_refresh() {
    let (_ch, driver, _untrusted) =
        TrustedTuiApprovalChannel::new_isolated(4, Duration::from_secs(10));
    let (_upd_tx, upd_rx) = mpsc::channel(4);
    let (prompt_tx, _prompt_rx) = mpsc::channel(4);
    let (worker_tx, mut worker_rx) = mpsc::channel(8);

    let mut session =
        InteractiveTuiSession::new(UiChromeConfig::default(), driver, upd_rx, prompt_tx)
            .with_worker_request_tx(worker_tx);
    let make_session = |id: u64, title: &str| SessionEntry {
        session_id: SessionId::new(id),
        branch_id: BranchId::initial(),
        title: Some(title.to_owned()),
        first_message: None,
        last_message: None,
        turn_count: 2,
        updated_at_ms: 100,
        is_current: false,
        is_elsewhere: false,
    };
    session.state.open_session_picker(false);
    session.state.fill_session_picker(
        vec![make_session(10, "First"), make_session(20, "Second")],
        false,
    );

    // 1. Pressing Delete alone arms confirmation and does NOT emit DeleteSession or remove the row.
    session
        .handle_key_event(press(KeyCode::Delete))
        .await
        .unwrap();
    assert_eq!(worker_rx.try_recv(), Err(mpsc::error::TryRecvError::Empty));
    assert!(matches!(
        session.state.overlay(),
        Some(Overlay::Sessions(picker))
            if picker.pending_delete() == Some(SessionId::new(10)) && picker.visible().len() == 2
    ));

    // PastedKey('y') / PastedKey(Enter) MUST NOT confirm deletion!
    session
        .handle_input_event(TerminalInputEvent::PastedKey(press(KeyCode::Char('y'))))
        .await
        .unwrap();
    session
        .handle_input_event(TerminalInputEvent::PastedKey(press(KeyCode::Enter)))
        .await
        .unwrap();
    assert_eq!(worker_rx.try_recv(), Err(mpsc::error::TryRecvError::Empty));

    // Pressing Esc cancels confirmation without closing the picker or deleting.
    session.handle_key_event(press(KeyCode::Esc)).await.unwrap();
    assert!(matches!(
        session.state.overlay(),
        Some(Overlay::Sessions(picker))
            if picker.pending_delete().is_none() && picker.visible().len() == 2
    ));

    // 2. Ctrl+D -> 'y' emits DeleteSession while keeping the row until the host refreshes the list!
    session.handle_key_event(ctrl('d')).await.unwrap();
    session
        .handle_key_event(press(KeyCode::Char('y')))
        .await
        .unwrap();
    assert_eq!(
        worker_rx.try_recv().ok(),
        Some(WorkerRequest::Action(TuiAction::DeleteSession {
            session_id: SessionId::new(10),
        }))
    );
    assert!(matches!(
        session.state.overlay(),
        Some(Overlay::Sessions(picker)) if picker.visible().len() == 2
    ));

    // 3. Only when the host sends a refreshed session list does the deleted session disappear.
    session
        .state
        .fill_session_picker(vec![make_session(20, "Second")], false);
    assert!(matches!(
        session.state.overlay(),
        Some(Overlay::Sessions(picker)) if picker.visible().len() == 1
    ));
}

// ============================================================================
// Reverting EVERY undelivered action on full or closed worker channel
// ============================================================================

async fn assert_actions_revert(session: &mut InteractiveTuiSession, expected_code: &str) {
    // 1. SelectModel reverts model_label and keeps ModelPicker open
    session.state.open_model_picker(false);
    session
        .handle_key_event(press(KeyCode::Down))
        .await
        .unwrap();
    session
        .handle_key_event(press(KeyCode::Enter))
        .await
        .unwrap();
    assert_eq!(session.state.chrome.model_label, "Original Model");
    assert!(matches!(
        session.state.overlay(),
        Some(Overlay::ModelPicker(_))
    ));
    assert!(matches!(
        session.state.transcript.last(),
        Some(TranscriptEntry::Notice { code, .. }) if code == expected_code
    ));
    session.state.close_overlay();

    // 2. SelectThinkingEffort reverts thinking_effort and keeps ThinkingSelector open
    session.state.open_thinking_selector();
    session
        .handle_key_event(press(KeyCode::Down))
        .await
        .unwrap();
    session
        .handle_key_event(press(KeyCode::Enter))
        .await
        .unwrap();
    assert_eq!(session.state.chrome.thinking_effort, ThinkingEffort::Medium);
    assert!(matches!(
        session.state.overlay(),
        Some(Overlay::Thinking(_))
    ));
    session.state.close_overlay();

    // 3. TogglePinSession reverts pin flag
    session.state.open_session_picker(false);
    session.state.fill_session_picker(
        vec![SessionEntry {
            session_id: SessionId::new(42),
            branch_id: BranchId::initial(),
            title: Some("Saved".to_owned()),
            first_message: None,
            last_message: None,
            turn_count: 1,
            updated_at_ms: 100,
            is_current: false,
            is_elsewhere: false,
        }],
        false,
    );
    session.handle_key_event(ctrl('s')).await.unwrap();
    assert!(matches!(
        session.state.overlay(),
        Some(Overlay::Sessions(picker)) if !picker.is_pinned(SessionId::new(42))
    ));
    session.state.close_overlay();

    // 4. TreeLabel reverts node label and preserves label editing buffer
    session.state.open_tree_overlay(TreeFilter::All);
    session.handle_key_event(ctrl('l')).await.unwrap();
    session
        .handle_key_event(press(KeyCode::Char('!')))
        .await
        .unwrap();
    session
        .handle_key_event(press(KeyCode::Enter))
        .await
        .unwrap();
    assert!(matches!(
        session.state.overlay(),
        Some(Overlay::Tree(tree))
            if tree.selected().and_then(|node| node.label.as_deref()) == Some("old-label")
                && tree.editing_label() == Some("old-label!")
    ));
    session.state.close_overlay();

    // 5. RewindTo reverts composer text & attachments and keeps RewindOverlay open
    session.state.composer.set_text("current unsent draft");
    session.state.composer.set_attachments(Vec::new());
    session.state.open_rewind_overlay();
    session
        .handle_key_event(press(KeyCode::Enter))
        .await
        .unwrap();
    assert_eq!(session.state.composer.text(), "current unsent draft");
    assert_eq!(session.state.composer.attachments(), []);
    assert!(matches!(session.state.overlay(), Some(Overlay::Rewind(_))));
    session.state.close_overlay();

    // 6. Inline submission (`!ls`) reverts composer draft on BOTH Full and Closed!
    session.state.composer.set_text("!ls -la");
    session
        .handle_key_event(press(KeyCode::Enter))
        .await
        .unwrap();
    assert_eq!(session.state.composer.text(), "!ls -la");
}

#[tokio::test]
async fn undelivered_worker_actions_revert_ui_state_when_channel_is_full_or_closed() {
    let (_ch, driver, _untrusted) =
        TrustedTuiApprovalChannel::new_isolated(4, Duration::from_secs(10));
    let (_upd_tx, upd_rx) = mpsc::channel(4);
    let (prompt_tx, _prompt_rx) = mpsc::channel(4);
    let (worker_tx, worker_rx) = mpsc::channel(1);
    // Fill the capacity-1 worker channel so every subsequent try_send returns Full.
    worker_tx
        .try_send(WorkerRequest::Prompt("occupy queue".to_owned()))
        .unwrap();

    let mut session =
        InteractiveTuiSession::new(UiChromeConfig::default(), driver, upd_rx, prompt_tx)
            .with_worker_request_tx(worker_tx);
    session.state.chrome.model_label = "Original Model".to_owned();
    session.state.chrome.thinking_effort = ThinkingEffort::Medium;

    let models = vec![
        ModelPickerEntry {
            model_id: "orig".to_owned(),
            display_name: "Original Model".to_owned(),
            provider: "anthropic".to_owned(),
            context_window: 200_000,
            input_cost_per_million: None,
            output_cost_per_million: None,
            supports_thinking: true,
            supports_vision: true,
            is_active: true,
        },
        ModelPickerEntry {
            model_id: "next".to_owned(),
            display_name: "Next Model".to_owned(),
            provider: "openai".to_owned(),
            context_window: 200_000,
            input_cost_per_million: None,
            output_cost_per_million: None,
            supports_thinking: true,
            supports_vision: true,
            is_active: false,
        },
    ];
    session.state.set_available_models(models);
    session.state.set_tree_nodes(vec![TreeNodeEntry {
        entry_id: 7,
        parent_entry_id: None,
        branch_id: BranchId::initial(),
        depth: 0,
        role: TreeNodeRole::User,
        summary: "initial".to_owned(),
        label: Some("old-label".to_owned()),
        is_current: true,
        timestamp_ms: 100,
    }]);
    let att = ComposerAttachment::file(1, "a.rs", "src/a.rs", Some(128), None);
    session.state.set_rewind_points(vec![RewindEntry {
        entry_id: 5,
        turn_id: TurnId::new(5),
        prompt_text: "rewound prompt".to_owned(),
        attachments: vec![att],
        summary: "rewound prompt".to_owned(),
        timestamp_ms: 100,
    }]);

    // Part A: Queue FULL
    assert_actions_revert(&mut session, "QUEUE_FULL").await;

    // Part B: Channel CLOSED
    drop(worker_rx);
    assert_actions_revert(&mut session, "WORKER_CLOSED").await;
}

// ============================================================================
// External editor active flag RAII lifecycle
// ============================================================================

#[tokio::test]
async fn external_editor_active_flag_tracks_lifecycle_across_success_and_error() {
    let (_ch, driver, _untrusted) =
        TrustedTuiApprovalChannel::new_isolated(4, Duration::from_secs(10));
    let (_upd_tx, upd_rx) = mpsc::channel(4);
    let (prompt_tx, _prompt_rx) = mpsc::channel(4);
    let (input_tx, mut input_rx) = mpsc::channel(16);

    let mut session =
        InteractiveTuiSession::new(UiChromeConfig::default(), driver, upd_rx, prompt_tx)
            .with_frame_interval(Duration::from_millis(10));
    let active_flag = session.external_editor_active_flag();
    assert!(!active_flag.load(Ordering::SeqCst));

    let feeder = tokio::spawn(async move {
        input_tx
            .send(Ok(TerminalInputEvent::Key(ctrl('g'))))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(25)).await;
        input_tx
            .send(Ok(TerminalInputEvent::Key(ctrl('g'))))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(25)).await;
        input_tx
            .send(Ok(TerminalInputEvent::Key(ctrl('q'))))
            .await
            .unwrap();
    });

    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    let flag_inside = Arc::clone(&active_flag);
    let mut call_num = 0usize;
    let mut observed_inside = Vec::new();
    tokio::time::timeout(
        Duration::from_secs(2),
        session.run_with_external_editor_handler(&mut terminal, &mut input_rx, |_draft| {
            observed_inside.push(flag_inside.load(Ordering::SeqCst));
            call_num += 1;
            if call_num == 1 {
                Ok("first edit".to_owned())
            } else {
                Err(io::Error::other("simulated editor failure"))
            }
        }),
    )
    .await
    .expect("session exits promptly")
    .unwrap();
    feeder.await.unwrap();

    assert_eq!(observed_inside, vec![true, true]);
    assert!(!active_flag.load(Ordering::SeqCst));
    assert_eq!(session.state.composer.text(), "first edit");
}

#[tokio::test]
async fn external_editor_active_flag_holds_post_exit_grace_window_while_session_stays_open() {
    let (_ch, driver, _untrusted) =
        TrustedTuiApprovalChannel::new_isolated(4, Duration::from_secs(10));
    let (_upd_tx, upd_rx) = mpsc::channel(4);
    let (prompt_tx, _prompt_rx) = mpsc::channel(4);
    let (input_tx, mut input_rx) = mpsc::channel(16);

    let mut session =
        InteractiveTuiSession::new(UiChromeConfig::default(), driver, upd_rx, prompt_tx)
            .with_frame_interval(Duration::from_millis(10));
    let active_flag = session.external_editor_active_flag();
    let probe_flag = Arc::clone(&active_flag);

    let (done_tx, done_rx) = tokio::sync::oneshot::channel::<()>();
    let probe = tokio::spawn(async move {
        input_tx
            .send(Ok(TerminalInputEvent::Key(ctrl('g'))))
            .await
            .unwrap();
        done_rx.await.unwrap();
        // Immediately after editor returns (within 250ms grace window), flag MUST still be true!
        tokio::time::sleep(Duration::from_millis(20)).await;
        let during_grace = probe_flag.load(Ordering::SeqCst);
        // After the 250ms grace window elapses, flag clears while session is still open.
        tokio::time::sleep(Duration::from_millis(320)).await;
        let after_grace = probe_flag.load(Ordering::SeqCst);
        input_tx
            .send(Ok(TerminalInputEvent::Key(ctrl('q'))))
            .await
            .unwrap();
        (during_grace, after_grace)
    });

    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    let mut notify_done = Some(done_tx);
    tokio::time::timeout(
        Duration::from_secs(3),
        session.run_with_external_editor_handler(&mut terminal, &mut input_rx, |_draft| {
            if let Some(tx) = notify_done.take() {
                tx.send(()).unwrap();
            }
            Ok("edited".to_owned())
        }),
    )
    .await
    .expect("session exits promptly")
    .unwrap();
    let (during_grace, after_grace) = probe.await.unwrap();
    assert!(
        during_grace,
        "external_editor_active_flag must stay true during post-exit grace window"
    );
    assert!(
        !after_grace,
        "external_editor_active_flag must clear after post-exit grace window elapses"
    );
    assert!(!active_flag.load(Ordering::SeqCst));
}

// ============================================================================
// Transcript search jumps to exact rendered row offset across variable-height entries
// ============================================================================

#[test]
fn transcript_search_jump_scrolls_to_exact_rendered_row_of_variable_height_entries() {
    let mut state = TuiAppState::oh_my_soup();
    state.chrome.show_welcome = false;
    let sid = SessionId::initial();

    // Entry 0: short message followed by ten 20-line messages (exact reproduction scenario).
    state.push_user_message("TARGET_SHORT_NEEDLE");
    for msg_idx in 1..=10u64 {
        let tag = if msg_idx == 5 {
            "MIDDLE_UNIQUE_ANCHOR"
        } else {
            "filler"
        };
        let body = (1..=20)
            .map(|line| format!("{tag}_msg_{msg_idx:02}_line_{line:02}"))
            .collect::<Vec<_>>()
            .join("\n");
        state.apply_event(&EngineEvent::AssistantTextDelta {
            session_id: sid,
            turn_id: TurnId::new(msg_idx),
            delta: body,
        });
        state.apply_event(&EngineEvent::TurnCompleted {
            session_id: sid,
            run_id: RunId::initial(),
            turn_id: TurnId::new(msg_idx),
            finish_reason: ProviderFinishReason::Stop,
        });
    }

    // Initial render records exact starting row of every transcript entry.
    let bottom = buffer_to_string(&render_oh_my_soup_to_test_buffer(&state, 80, 24));
    assert!(
        !bottom.contains("TARGET_SHORT_NEEDLE"),
        "at bottom, entry 0 should be scrolled off screen"
    );

    // Open Alt+/ transcript search, filter for entry 0, render with overlay open, press Enter.
    dispatch_terminal_key(&mut state, alt('/'));
    type_str(&mut state, "TARGET_SHORT_NEEDLE");
    let _ = render_oh_my_soup_to_test_buffer(&state, 80, 24);
    dispatch_terminal_key(&mut state, press(KeyCode::Enter));
    assert!(state.overlay().is_none());

    let jumped = buffer_to_string(&render_oh_my_soup_to_test_buffer(&state, 80, 24));
    assert!(
        jumped.contains("TARGET_SHORT_NEEDLE"),
        "Enter on search hit must scroll to exact entry 0 row:\n{jumped}"
    );

    // Search for a middle entry (#5) and confirm its first line is visible on screen.
    dispatch_terminal_key(&mut state, alt('/'));
    type_str(&mut state, "MIDDLE_UNIQUE_ANCHOR");
    let _ = render_oh_my_soup_to_test_buffer(&state, 80, 24);
    dispatch_terminal_key(&mut state, press(KeyCode::Enter));
    let jumped_mid = buffer_to_string(&render_oh_my_soup_to_test_buffer(&state, 80, 24));
    assert!(
        jumped_mid.contains("MIDDLE_UNIQUE_ANCHOR_msg_05_line_01"),
        "Enter on middle search hit must scroll to exact entry 5 row:\n{jumped_mid}"
    );

    // Also works on a small terminal where the search panel completely covers the transcript.
    state.scroll_to_bottom();
    let _ = render_oh_my_soup_to_test_buffer(&state, 80, 12);
    dispatch_terminal_key(&mut state, alt('/'));
    type_str(&mut state, "TARGET_SHORT_NEEDLE");
    let _ = render_oh_my_soup_to_test_buffer(&state, 80, 12);
    dispatch_terminal_key(&mut state, press(KeyCode::Enter));
    let jumped_small = buffer_to_string(&render_oh_my_soup_to_test_buffer(&state, 80, 12));
    assert!(
        jumped_small.contains("TARGET_SHORT_NEEDLE"),
        "search jump must still land on entry 0 after overlay hid transcript:\n{jumped_small}"
    );
}

// ============================================================================
// Tree label target binding and ID-preserving selection across overlay refreshes
// ============================================================================

#[test]
fn tree_label_binds_entry_id_and_all_pickers_preserve_selection_by_id_across_refresh() {
    let mut state = TuiAppState::oh_my_soup();

    // 1. TreeOverlay: start label on entry 10, prepend entry 99 during refresh, commit saves to 10!
    let make_node = |id: u64, summary: &str, is_current: bool| TreeNodeEntry {
        entry_id: id,
        parent_entry_id: None,
        branch_id: BranchId::initial(),
        depth: 0,
        role: TreeNodeRole::User,
        summary: summary.to_owned(),
        label: None,
        is_current,
        timestamp_ms: 100,
    };
    state.set_tree_nodes(vec![
        make_node(9, "nine", false),
        make_node(10, "ten", true),
    ]);
    state.open_tree_overlay(TreeFilter::All);
    dispatch_terminal_key(&mut state, ctrl('l'));
    type_str(&mut state, "checkpoint-ten");

    // Host sends a refreshed node list with a new entry prepended at index 0.
    state.set_tree_nodes(vec![
        make_node(99, "prepended", false),
        make_node(9, "nine", false),
        make_node(10, "ten", true),
    ]);
    if let Some(Overlay::Tree(tree)) = state.overlay() {
        assert_eq!(tree.selected().map(|node| node.entry_id), Some(10));
        assert_eq!(tree.editing_label_entry_id(), Some(10));
    } else {
        panic!("expected TreeOverlay");
    }
    let commit = dispatch_terminal_key(&mut state, press(KeyCode::Enter));
    assert_eq!(
        commit,
        KeyDispatchOutcome::Action(TuiAction::TreeLabel {
            entry_id: 10,
            label: "checkpoint-ten".to_owned(),
        })
    );
    state.close_overlay();

    // 2. ModelPicker preserves highlighted model across set_available_models refresh.
    let make_model = |provider: &str, id: &str, active: bool| ModelPickerEntry {
        model_id: id.to_owned(),
        display_name: id.to_owned(),
        provider: provider.to_owned(),
        context_window: 128_000,
        input_cost_per_million: None,
        output_cost_per_million: None,
        supports_thinking: true,
        supports_vision: false,
        is_active: active,
    };
    state.set_available_models(vec![
        make_model("anthropic", "claude-a", true),
        make_model("openai", "gpt-a", false),
        make_model("openai", "gpt-target", false),
    ]);
    state.open_model_picker(false);
    dispatch_terminal_key(&mut state, press(KeyCode::Down));
    dispatch_terminal_key(&mut state, press(KeyCode::Down));
    state.set_available_models(vec![
        make_model("anthropic", "claude-0-new", false),
        make_model("anthropic", "claude-a", true),
        make_model("openai", "gpt-a", false),
        make_model("openai", "gpt-target", false),
    ]);
    if let Some(Overlay::ModelPicker(picker)) = state.overlay() {
        assert_eq!(
            picker.selected().map(|entry| entry.model_id.as_str()),
            Some("gpt-target")
        );
    } else {
        panic!("expected ModelPicker");
    }
    state.close_overlay();

    // 3. RewindOverlay preserves highlighted entry_id across set_rewind_points refresh.
    let make_rewind = |id: u64, prompt: &str| RewindEntry {
        entry_id: id,
        turn_id: TurnId::new(id),
        prompt_text: prompt.to_owned(),
        attachments: Vec::new(),
        summary: prompt.to_owned(),
        timestamp_ms: 100,
    };
    state.set_rewind_points(vec![make_rewind(10, "first"), make_rewind(20, "second")]);
    state.open_rewind_overlay();
    dispatch_terminal_key(&mut state, press(KeyCode::Down));
    state.set_rewind_points(vec![
        make_rewind(30, "newest"),
        make_rewind(10, "first"),
        make_rewind(20, "second"),
    ]);
    if let Some(Overlay::Rewind(rewind)) = state.overlay() {
        assert_eq!(rewind.selected().map(|entry| entry.entry_id), Some(20));
    } else {
        panic!("expected RewindOverlay");
    }
    state.close_overlay();

    // 4. SessionPicker preserves highlighted session_id across fill_session_picker refresh.
    let make_sess = |id: u64, title: &str| SessionEntry {
        session_id: SessionId::new(id),
        branch_id: BranchId::initial(),
        title: Some(title.to_owned()),
        first_message: None,
        last_message: None,
        turn_count: 1,
        updated_at_ms: 100,
        is_current: false,
        is_elsewhere: false,
    };
    state.open_session_picker(false);
    state.fill_session_picker(vec![make_sess(10, "s10"), make_sess(20, "s20")], false);
    dispatch_terminal_key(&mut state, press(KeyCode::Down));
    state.fill_session_picker(
        vec![
            make_sess(30, "s30"),
            make_sess(10, "s10"),
            make_sess(20, "s20"),
        ],
        false,
    );
    if let Some(Overlay::Sessions(picker)) = state.overlay() {
        assert_eq!(
            picker.selected().map(|entry| entry.session_id),
            Some(SessionId::new(20))
        );
    } else {
        panic!("expected SessionPicker");
    }
}

// ============================================================================
// Overlay refresh defaults when selection untouched vs ID preservation when moved
// ============================================================================

#[test]
fn overlay_refresh_uses_new_default_until_user_moves_selection_and_ignores_fallback_rewind_ids() {
    let mut state = TuiAppState::oh_my_soup();

    // 1. RewindOverlay: untouched selection resets to newest checkpoint (index 0) on refresh.
    let make_rewind = |id: u64, prompt: &str| RewindEntry {
        entry_id: id,
        turn_id: TurnId::new(id),
        prompt_text: prompt.to_owned(),
        attachments: Vec::new(),
        summary: prompt.to_owned(),
        timestamp_ms: 100,
    };
    state.set_rewind_points(vec![
        make_rewind(20, "second prompt"),
        make_rewind(10, "first prompt"),
    ]);
    state.open_rewind_overlay();
    // User did NOT move selection; host delivers fresher list with newer prompt #30 at top.
    state.set_rewind_points(vec![
        make_rewind(30, "newest prompt"),
        make_rewind(20, "second prompt"),
        make_rewind(10, "first prompt"),
    ]);
    if let Some(Overlay::Rewind(rewind)) = state.overlay() {
        assert_eq!(
            rewind.selected().map(|entry| entry.entry_id),
            Some(30),
            "untouched RewindOverlay must highlight the newest prompt after host refresh"
        );
    } else {
        panic!("expected RewindOverlay");
    }
    state.close_overlay();

    // 2. Fallback rewind ID collision: synthetic positional IDs (1, 2) MUST NEVER match real host entry IDs!
    let mut fresh = TuiAppState::oh_my_soup();
    fresh.push_user_message("older prompt");
    fresh.push_user_message("newer prompt");
    // No host rewind_points yet -> fallback creates synthetic IDs 2 ("newer") and 1 ("older").
    fresh.open_rewind_overlay();
    // Even if user moves selection to synthetic ID 1, real host data replaces fallback cleanly at index 0.
    dispatch_terminal_key(&mut fresh, press(KeyCode::Down));
    fresh.set_rewind_points(vec![
        make_rewind(50, "real newest"),
        make_rewind(2, "real older colliding with synthetic id 2"),
        make_rewind(1, "real oldest colliding with synthetic id 1"),
    ]);
    if let Some(Overlay::Rewind(rewind)) = fresh.overlay() {
        assert_eq!(
            rewind.selected().map(|entry| entry.entry_id),
            Some(50),
            "fallback positional IDs must never match real host entry_ids"
        );
    } else {
        panic!("expected RewindOverlay");
    }

    // 3. TreeOverlay: untouched selection switches to new list's `is_current` node on refresh.
    let make_node = |id: u64, summary: &str, is_current: bool| TreeNodeEntry {
        entry_id: id,
        parent_entry_id: None,
        branch_id: BranchId::initial(),
        depth: 0,
        role: TreeNodeRole::User,
        summary: summary.to_owned(),
        label: None,
        is_current,
        timestamp_ms: 100,
    };
    state.set_tree_nodes(vec![
        make_node(10, "old head", true),
        make_node(20, "other", false),
    ]);
    state.open_tree_overlay(TreeFilter::All);
    state.set_tree_nodes(vec![
        make_node(10, "old head", false),
        make_node(20, "new head", true),
    ]);
    if let Some(Overlay::Tree(tree)) = state.overlay() {
        assert_eq!(
            tree.selected().map(|node| node.entry_id),
            Some(20),
            "untouched TreeOverlay must highlight the new is_current node after refresh"
        );
    } else {
        panic!("expected TreeOverlay");
    }
    state.close_overlay();

    // 4. ModelPicker: untouched selection switches to new list's `is_active` model on refresh.
    let make_model = |provider: &str, id: &str, active: bool| ModelPickerEntry {
        model_id: id.to_owned(),
        display_name: id.to_owned(),
        provider: provider.to_owned(),
        context_window: 128_000,
        input_cost_per_million: None,
        output_cost_per_million: None,
        supports_thinking: true,
        supports_vision: false,
        is_active: active,
    };
    state.set_available_models(vec![
        make_model("anthropic", "claude-old", true),
        make_model("openai", "gpt-new", false),
    ]);
    state.open_model_picker(false);
    state.set_available_models(vec![
        make_model("anthropic", "claude-old", false),
        make_model("openai", "gpt-new", true),
    ]);
    if let Some(Overlay::ModelPicker(picker)) = state.overlay() {
        assert_eq!(
            picker.selected().map(|entry| entry.model_id.as_str()),
            Some("gpt-new"),
            "untouched ModelPicker must highlight the newly active model after refresh"
        );
    } else {
        panic!("expected ModelPicker");
    }
}

// ============================================================================
// Inline Markdown renders shell variables verbatim without math mangling
// ============================================================================

#[test]
fn rendered_assistant_markdown_preserves_shell_paths_and_variables_verbatim() {
    let mut state = TuiAppState::oh_my_soup();
    state.chrome.show_welcome = false;
    state.apply_event(&EngineEvent::AssistantTextDelta {
        session_id: SessionId::initial(),
        turn_id: TurnId::initial(),
        delta: [
            "Run PATH=$HOME/bin:$PATH and check $FOO_BAR/$BAZ before $\\alpha^2$.",
            "exec \"$BIN\" \"$@\"",
            "PATH=$HOME/bin:$(npm bin)",
            "Status $? count $# all $*",
        ]
        .join("\n"),
    });
    state.apply_event(&EngineEvent::TurnCompleted {
        session_id: SessionId::initial(),
        run_id: RunId::initial(),
        turn_id: TurnId::initial(),
        finish_reason: ProviderFinishReason::Stop,
    });

    let snap = buffer_to_string(&render_oh_my_soup_to_test_buffer(&state, 96, 16));
    assert!(snap.contains("PATH=$HOME/bin:$PATH"), "{snap}");
    assert!(snap.contains("$FOO_BAR/$BAZ"), "{snap}");
    assert!(snap.contains("exec \"$BIN\" \"$@\""), "{snap}");
    assert!(snap.contains("PATH=$HOME/bin:$(npm bin)"), "{snap}");
    assert!(snap.contains("Status $? count $# all $*"), "{snap}");
    assert!(snap.contains("α²"), "{snap}");
}

// ============================================================================
// Kill ring keeps oversized (>1 MiB) collapsed paste in full across Ctrl+U / Ctrl+Y
// ============================================================================

#[tokio::test]
async fn kill_ring_keeps_oversized_collapsed_paste_in_full_for_ctrl_u_and_ctrl_y() {
    let (_ch, driver, _untrusted) =
        TrustedTuiApprovalChannel::new_isolated(4, Duration::from_secs(10));
    let (_upd_tx, upd_rx) = mpsc::channel(4);
    let (prompt_tx, _prompt_rx) = mpsc::channel(4);
    let mut session =
        InteractiveTuiSession::new(UiChromeConfig::default(), driver, upd_rx, prompt_tx);

    // Build a >1 MiB multi-line paste (~1.2 MiB).
    let line = "x".repeat(1_024);
    let oversized = std::iter::repeat_n(line.as_str(), 1_200)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(oversized.len() > 1024 * 1024);

    session.handle_paste(&oversized);
    assert_eq!(session.state.composer.text(), "[Paste #1 · 1200 lines]");
    assert_eq!(session.state.composer.document().atoms().len(), 1);

    // Ctrl+U kills the >1 MiB collapsed paste; Ctrl+Y MUST restore the full payload!
    session.handle_key_event(ctrl('u')).await.unwrap();
    assert!(session.state.composer.is_empty());
    session.handle_key_event(ctrl('y')).await.unwrap();
    assert_eq!(session.state.composer.text(), "[Paste #1 · 1200 lines]");
    assert_eq!(session.state.composer.document().atoms().len(), 1);
    assert_eq!(session.state.composer.expanded_text(), oversized);
}

#[test]
fn alt_e_expands_the_second_of_two_equal_paste_chips() {
    let mut state = TuiAppState::oh_my_soup();
    let pasted = ["line"; 11].join("\n");
    let _ = state.composer.insert_pasted_text(&pasted, false);
    let chip = state.composer.text().to_owned();
    for key in [ctrl('u'), ctrl('y'), ctrl('y'), alt('e')] {
        dispatch_terminal_key(&mut state, key);
    }
    assert_eq!(state.composer.text(), format!("{chip}{pasted}"));
}

#[test]
fn an_edit_of_a_recalled_prompt_ends_redo() {
    let mut editor = ComposerEditor::new();
    editor.seed_history(vec!["A".to_owned()]);
    editor.set_text("A");
    editor.insert_char('B');
    editor.insert_char('C');
    assert!(editor.undo());
    editor.history_prev();
    editor.insert_char('X');
    assert!(!editor.redo());
    assert_eq!(editor.text(), "AX");
}

#[test]
fn accepting_a_command_in_the_popup_counts_as_one_use() {
    for accept in [press(KeyCode::Enter), ctrl('m')] {
        let mut state = TuiAppState::oh_my_soup();
        type_str(&mut state, "/help");
        assert!(state.active_completion_popup().is_some());
        dispatch_terminal_key(&mut state, accept);
        assert_eq!(state.slash_frecency.uses("/help"), 1);
    }
}

#[test]
fn a_page_key_goes_on_from_the_entry_that_a_search_has_shown() {
    let mut state = TuiAppState::oh_my_soup();
    state.chrome.show_welcome = false;
    for index in 0..60 {
        state.push_user_message(format!("message {index:02}"));
    }
    let screen =
        |state: &TuiAppState| buffer_to_string(&render_oh_my_soup_to_test_buffer(state, 80, 24));
    let _ = screen(&state);
    state.scroll_to_transcript_entry(10);
    assert!(screen(&state).contains("message 10"));
    dispatch_terminal_key(&mut state, press(KeyCode::PageDown));
    let after = screen(&state);
    assert!(after.contains("message 14"), "{after}");
    assert!(!after.contains("message 59"), "{after}");
}

#[test]
fn a_transcript_search_ends_when_another_session_is_shown() {
    let mut state = TuiAppState::oh_my_soup();
    state.push_user_message("before");
    state.open_transcript_search();
    state.hydrate_transcript(&[], 0);
    assert!(state.overlay().is_none());
}

#[test]
fn thinking_can_be_hidden_while_tool_output_is_expanded() {
    let mut state = TuiAppState::oh_my_soup();
    state.push_assistant_thinking(TurnId::initial(), "SECRET_PLAN", 3);
    let shows_thinking = |state: &TuiAppState| {
        buffer_to_string(&render_oh_my_soup_to_test_buffer(state, 80, 24)).contains("SECRET_PLAN")
    };
    dispatch_terminal_key(&mut state, ctrl('o'));
    assert!(shows_thinking(&state));
    dispatch_terminal_key(&mut state, ctrl('t'));
    assert!(!shows_thinking(&state));
}

#[test]
fn a_short_terminal_shows_the_chosen_answer_about_a_pasted_secret() {
    let mut state = TuiAppState::oh_my_soup();
    let secret = "sk-ant-api03-SECRETTOKENVALUE9876543210abcdef";
    let hits = scan_pasted_secrets(secret);
    state.open_secret_paste_prompt(PendingSecretPaste::new(secret.to_owned(), false, hits));
    for label in ["redacted", "Discard", "anyway"] {
        let screen = buffer_to_string(&render_oh_my_soup_to_test_buffer(&state, 80, 4));
        assert!(screen.contains(label), "{label}:\n{screen}");
        dispatch_terminal_key(&mut state, press(KeyCode::Down));
    }
}
