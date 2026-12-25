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

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use oms_contracts::{
    BranchId, EngineEvent, HostUiRequest, HostUiResponse, ProviderFinishReason, RunId, SessionId,
    TurnId,
};
use oms_frontend_tui::{
    AtomDocument, AtomKind, CompletionPopupKind, ComposerAttachment, ComposerEditor,
    FrameLayoutMetrics, InteractiveRuntimeUpdate, InteractiveTuiSession, KeyDispatchOutcome,
    MAX_ATOMS_PER_DOCUMENT, MentionCandidate, MentionScopeId, ModelPickerEntry,
    MouseDispatchOutcome, NoticeLevel, Overlay, RewindEntry, SessionEntry, TerminalInputEvent,
    ThinkingEffort, TranscriptEntry, TreeFilter, TreeNodeEntry, TreeNodeRole,
    TrustedTuiApprovalChannel, TuiAction, TuiAppState, UiChromeConfig, UntrustedFrontendUiHandle,
    WorkerRequest, buffer_to_string, dispatch_terminal_key, format_latex_math,
    render_oh_my_soup_frame_with_metrics, render_oh_my_soup_to_test_buffer, write_osc8_hyperlinks,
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

    // 1. Alt+T opens ThinkingSelector and emits OpenThinkingSelector.
    assert_eq!(
        dispatch_terminal_key(&mut state, alt('t')),
        KeyDispatchOutcome::Action(TuiAction::OpenThinkingSelector)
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
// Issue 3: PTY console Ctrl+C/Q/O passthrough & PtyOpened R16 non-clobbering
// ============================================================================

#[tokio::test]
async fn pty_console_forwards_ctrl_c_q_o_and_pty_opened_never_clobbers_secret_paste_overlay() {
    let (_ch, driver, _untrusted) =
        TrustedTuiApprovalChannel::new_isolated(4, Duration::from_secs(10));
    let (upd_tx, upd_rx) = mpsc::channel(8);
    let (prompt_tx, _prompt_rx) = mpsc::channel(4);
    let (worker_tx, mut worker_rx) = mpsc::channel(16);

    let mut session =
        InteractiveTuiSession::new(UiChromeConfig::default(), driver, upd_rx, prompt_tx)
            .with_worker_request_tx(worker_tx);

    session.state.composer.set_text("preserve draft");

    // Open SecretPasteOverlay via secret paste.
    let secret = "sk-ant-api03-SECRETTOKENVALUE9876543210abcdef";
    session.handle_paste(&format!("KEY={secret}"));
    assert!(matches!(
        session.state.overlay(),
        Some(Overlay::SecretPaste(_))
    ));

    // Incoming PtyOpened + PtyOutput MUST NOT open a panel or clobber SecretPasteOverlay!
    upd_tx
        .send(InteractiveRuntimeUpdate::PtyOpened {
            pty_id: "pty-safe".to_owned(),
            title: "bash".to_owned(),
            cols: 80,
            rows: 24,
        })
        .await
        .unwrap();
    upd_tx
        .send(InteractiveRuntimeUpdate::PtyOutput {
            pty_id: "pty-safe".to_owned(),
            chunk: "$ ".to_owned(),
        })
        .await
        .unwrap();
    session.drain_pending_updates(2_000);
    assert!(
        matches!(session.state.overlay(), Some(Overlay::SecretPaste(_))),
        "PtyOpened MUST NOT clobber active SecretPasteOverlay"
    );

    // Dismiss SecretPasteOverlay via Esc, then open the docked PTY console via F12.
    session.handle_key_event(press(KeyCode::Esc)).await.unwrap();
    assert!(session.state.overlay().is_none());
    assert!(matches!(
        worker_rx.try_recv().ok(),
        Some(WorkerRequest::Action(TuiAction::PastedSecretDecision {
            allow_paste: false,
            ..
        }))
    ));

    session
        .handle_key_event(press(KeyCode::F(12)))
        .await
        .unwrap();
    assert!(matches!(
        session.state.overlay(),
        Some(Overlay::PtyConsole(pty)) if pty.lines().front().map(String::as_str) == Some("$ ")
    ));

    // Ctrl+C, Ctrl+Q, Ctrl+O, and Ctrl+Shift+O MUST pass through to PTY, never quit/clear/toggle!
    let initial_expanded = session.state.chrome.expanded;
    let initial_visibility = session.state.chrome.tool_visibility;
    for (chord, expected_byte) in [
        (ctrl('c'), 0x03u8),
        (ctrl('q'), 0x11u8),
        (ctrl('o'), 0x0fu8),
        (ctrl_shift('O'), 0x0fu8),
    ] {
        let quit = session.handle_key_event(chord).await.unwrap();
        assert!(!quit, "live PTY console must forward {chord:?}, not quit");
        assert_eq!(
            worker_rx.try_recv().ok(),
            Some(WorkerRequest::Action(TuiAction::PtyInput {
                pty_id: "pty-safe".to_owned(),
                data: vec![expected_byte],
            }))
        );
    }
    assert_eq!(session.state.composer.text(), "preserve draft");
    assert_eq!(session.state.chrome.expanded, initial_expanded);
    assert_eq!(session.state.chrome.tool_visibility, initial_visibility);

    // Minimize via F12 -> normal Ctrl+C now clears draft as expected.
    session
        .handle_key_event(press(KeyCode::F(12)))
        .await
        .unwrap();
    assert!(session.state.overlay().is_none());
    assert!(!session.handle_key_event(ctrl('c')).await.unwrap());
    assert!(session.state.composer.is_empty());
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
// Issue 5: Bare '@' Tab scope cycling skips empty scopes and never gets stuck
// ============================================================================

#[test]
fn bare_at_tab_cycling_skips_empty_scopes_and_resets_lock_after_leaving_mention() {
    let mut state = TuiAppState::oh_my_soup();
    state.autocomplete.mentions.set_scope(
        MentionScopeId::Files,
        vec![MentionCandidate::new(
            MentionScopeId::Files,
            "src/lib.rs",
            "crate root",
        )],
    );
    state.autocomplete.mentions.set_scope(
        MentionScopeId::Git,
        vec![MentionCandidate::new(
            MentionScopeId::Git,
            "HEAD",
            "current commit",
        )],
    );

    type_str(&mut state, "@");
    let initial = state.active_completion_popup().expect("bare @ popup");
    assert_eq!(
        initial.kind,
        CompletionPopupKind::Mention { active_scope: None }
    );
    assert_eq!(initial.items.len(), 2);

    // Tab 1 -> Files
    dispatch_terminal_key(&mut state, press(KeyCode::Tab));
    let files_popup = state.active_completion_popup().expect("files scope popup");
    assert_eq!(
        files_popup.kind,
        CompletionPopupKind::Mention {
            active_scope: Some(MentionScopeId::Files)
        }
    );
    assert_eq!(files_popup.items.len(), 1);

    // Tab 2 -> skips empty Models & Chat straight to Git!
    dispatch_terminal_key(&mut state, press(KeyCode::Tab));
    let git_popup = state.active_completion_popup().expect("git scope popup");
    assert_eq!(
        git_popup.kind,
        CompletionPopupKind::Mention {
            active_scope: Some(MentionScopeId::Git)
        }
    );
    assert_eq!(git_popup.items[0].label, "@git:HEAD");

    // Tab 3 -> skips empty Integrations, SSH, Secrets and returns cleanly to All scopes (`None`)!
    dispatch_terminal_key(&mut state, press(KeyCode::Tab));
    let all_popup = state.active_completion_popup().expect("all scopes popup");
    assert_eq!(
        all_popup.kind,
        CompletionPopupKind::Mention { active_scope: None }
    );
    assert_eq!(all_popup.items.len(), 2);

    // Lock to Files, then clear the Git scope externally while locked to Git to verify fail-safe fallback.
    dispatch_terminal_key(&mut state, press(KeyCode::Tab)); // Files
    dispatch_terminal_key(&mut state, press(KeyCode::Tab)); // Git
    state
        .autocomplete
        .mentions
        .set_scope(MentionScopeId::Git, Vec::new());
    let fallback_popup = state
        .active_completion_popup()
        .expect("empty locked scope must fall back instead of breaking bare @");
    assert_eq!(
        fallback_popup.kind,
        CompletionPopupKind::Mention { active_scope: None }
    );
    assert_eq!(fallback_popup.items[0].label, "@src/lib.rs");

    // Backspace deletes `@` and resets lock; re-typing `@` opens cleanly.
    dispatch_terminal_key(&mut state, press(KeyCode::Backspace));
    type_str(&mut state, "@");
    assert!(state.active_completion_popup().is_some());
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
            "@chip",
            AtomKind::Mention {
                scope: "Files".to_owned(),
                target: "chip".to_owned(),
            },
        );
        assert!(doc.text().contains("@chip"));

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
        let _ = doc.insert_atom(
            pos,
            format!("@f{idx}"),
            AtomKind::Mention {
                scope: "Files".to_owned(),
                target: format!("f{idx}"),
            },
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
        let _ = editor.insert_atom(
            format!("@f{idx}"),
            AtomKind::Mention {
                scope: "Files".to_owned(),
                target: format!("f{idx}"),
            },
        );
    }
    assert_eq!(editor.insert_pasted_text(&big_paste, false), None);
    assert!(editor.expanded_text().ends_with(&big_paste));
}

// ============================================================================
// Issue 7: OSC 8 Markdown wiring, bounded LaTeX recursion, mouse safety & notices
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
            metrics = render_oh_my_soup_frame_with_metrics(frame, &state, None);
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
            metrics = render_oh_my_soup_frame_with_metrics(frame, &state, None);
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
            metrics = render_oh_my_soup_frame_with_metrics(frame, &state, None);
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

#[tokio::test]
async fn mouse_copy_on_select_never_appends_copy_notice_and_ignores_background_behind_modals() {
    let (_ch, driver, _untrusted) =
        TrustedTuiApprovalChannel::new_isolated(4, Duration::from_secs(10));
    let (_upd_tx, upd_rx) = mpsc::channel(4);
    let (prompt_tx, _prompt_rx) = mpsc::channel(4);

    // No clipboard_tx -> mouse selection uses OSC 52 fallback path.
    let chrome = UiChromeConfig {
        show_welcome: false,
        ..UiChromeConfig::default()
    };
    let mut session =
        InteractiveTuiSession::new(chrome, driver, upd_rx, prompt_tx).with_mouse_capture(true);
    for idx in 0..20 {
        session
            .state
            .push_user_message(format!("row_{idx:02} selectable_token"));
    }
    let transcript_len_before = session.state.transcript.len();

    let mut terminal = Terminal::new(TestBackend::new(60, 14)).unwrap();
    let mut metrics = FrameLayoutMetrics::default();
    terminal
        .draw(|frame| {
            metrics = render_oh_my_soup_frame_with_metrics(frame, &session.state, None);
        })
        .unwrap();
    session
        .mouse
        .record_viewport(metrics.transcript_rect, metrics.visible_transcript_rows);

    // 1. Drag selection on transcript must NOT append any misleading "last answer" COPY notice!
    for kind in [
        MouseEventKind::Down(MouseButton::Left),
        MouseEventKind::Drag(MouseButton::Left),
        MouseEventKind::Up(MouseButton::Left),
    ] {
        let col = if matches!(kind, MouseEventKind::Down(_)) {
            1
        } else {
            18
        };
        session
            .handle_input_event(TerminalInputEvent::Mouse(MouseEvent {
                kind,
                column: col,
                row: 1,
                modifiers: KeyModifiers::NONE,
            }))
            .await
            .unwrap();
    }
    assert_eq!(
        session.state.transcript.len(),
        transcript_len_before,
        "mouse selection MUST NOT append COPY notices to the transcript"
    );

    // 2. While an active overlay (Settings) is open, mouse wheel/drag/scrollbar MUST NOT touch transcript!
    session.state.scroll_offset = 3;
    session.state.open_settings();
    for event in [
        MouseEventKind::ScrollUp,
        MouseEventKind::ScrollDown,
        MouseEventKind::Down(MouseButton::Left),
        MouseEventKind::Drag(MouseButton::Left),
        MouseEventKind::Up(MouseButton::Left),
    ] {
        let outcome = session.mouse.handle_mouse_event(
            &mut session.state,
            MouseEvent {
                kind: event,
                column: 5,
                row: 1,
                modifiers: KeyModifiers::NONE,
            },
            3_000,
        );
        assert_eq!(outcome, MouseDispatchOutcome::None);
    }
    assert_eq!(session.state.scroll_offset, 3);
    assert_eq!(session.mouse.selection(), None);
    session.state.close_overlay();

    // 3. While a visible HostUiRequest dialog is open, mouse wheel/drag MUST NOT touch transcript!
    session
        .state
        .apply_event(&EngineEvent::HostUiRequested(HostUiRequest::SelectOption {
            request_id: "ask-mouse-block".to_owned(),
            prompt: "Confirm".to_owned(),
            options: vec!["yes".to_owned(), "no".to_owned()],
        }));
    session.mouse.handle_mouse_event(
        &mut session.state,
        MouseEvent {
            kind: MouseEventKind::ScrollUp,
            column: 5,
            row: 1,
            modifiers: KeyModifiers::NONE,
        },
        3_100,
    );
    assert_eq!(session.state.scroll_offset, 3);

    // Once hidden via Alt+H, scrolling the transcript works again.
    session.handle_key_event(alt('h')).await.unwrap();
    session.mouse.handle_mouse_event(
        &mut session.state,
        MouseEvent {
            kind: MouseEventKind::ScrollUp,
            column: 5,
            row: 1,
            modifiers: KeyModifiers::NONE,
        },
        3_200,
    );
    assert!(session.state.scroll_offset > 3);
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
        assigned_roles: Vec::new(),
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
            assigned_roles: Vec::new(),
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
            assigned_roles: Vec::new(),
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
        assigned_roles: Vec::new(),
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
// Inline Markdown renders shell variables verbatim without math mangling
// ============================================================================

#[test]
fn rendered_assistant_markdown_preserves_shell_paths_and_variables_verbatim() {
    let mut state = TuiAppState::oh_my_soup();
    state.chrome.show_welcome = false;
    state.apply_event(&EngineEvent::AssistantTextDelta {
        session_id: SessionId::initial(),
        turn_id: TurnId::initial(),
        delta: "Run PATH=$HOME/bin:$PATH and check $FOO_BAR/$BAZ before $\\alpha^2$.".to_owned(),
    });
    state.apply_event(&EngineEvent::TurnCompleted {
        session_id: SessionId::initial(),
        run_id: RunId::initial(),
        turn_id: TurnId::initial(),
        finish_reason: ProviderFinishReason::Stop,
    });

    let snap = buffer_to_string(&render_oh_my_soup_to_test_buffer(&state, 96, 12));
    assert!(snap.contains("PATH=$HOME/bin:$PATH"), "{snap}");
    assert!(snap.contains("$FOO_BAR/$BAZ"), "{snap}");
    assert!(snap.contains("α²"), "{snap}");
}
