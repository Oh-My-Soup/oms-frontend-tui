//! The session picker and the settings: what their keys do, and that an approval prompt always
//! comes first (R16).

use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use oms_contracts::{
    ApprovalRequest, ApprovalSeverity, ArtifactDigest, AuthorizationBinding, BranchId,
    CanonicalMessage, CapabilityEpoch, ContentBlock, ContentDigest, LeaseEpoch, LogicalCallId,
    MessageRole, PolicyEpoch, SessionId, SpeculationClass, TurnId,
};
use oms_frontend_tui::{
    ApprovalChoice, ApprovalIndicator, ComposerShapeId, InteractiveRuntimeUpdate,
    InteractiveTuiSession, KeyDispatchOutcome, NoticeLevel, Overlay, SessionEntry, SettingChange,
    SettingKey, SettingRow, SettingsSnapshot, TerminalInputEvent, TranscriptEntry,
    TrustedTuiApprovalChannel, TuiAppState, UiChromeConfig, WorkerRequest, buffer_to_string,
    dispatch_terminal_key, render_oh_my_soup_to_test_buffer,
};
use tokio::sync::mpsc;

fn press(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ctrl(ch: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL)
}

fn screen(state: &TuiAppState, width: u16, height: u16) -> String {
    buffer_to_string(&render_oh_my_soup_to_test_buffer(state, width, height))
}

/// A session with a worker, whose requests the test receives.
struct Harness {
    session: InteractiveTuiSession,
    updates: mpsc::Sender<InteractiveRuntimeUpdate>,
    requests: mpsc::Receiver<WorkerRequest>,
}

impl Harness {
    fn new(queue: usize) -> Self {
        let (_channel, driver, _untrusted) =
            TrustedTuiApprovalChannel::new_isolated(8, Duration::from_secs(60));
        let (updates, update_rx) = mpsc::channel(16);
        let (prompt_tx, _prompt_rx) = mpsc::channel(1);
        let (request_tx, requests) = mpsc::channel(queue);
        let session =
            InteractiveTuiSession::new(UiChromeConfig::default(), driver, update_rx, prompt_tx)
                .with_worker_request_tx(request_tx);
        Self {
            session,
            updates,
            requests,
        }
    }

    async fn press(&mut self, keys: impl IntoIterator<Item = KeyEvent>) {
        for key in keys {
            assert!(!self.session.handle_key_event(key).await.unwrap());
        }
    }

    async fn type_text(&mut self, text: &str) {
        self.press(text.chars().map(|ch| press(KeyCode::Char(ch))))
            .await;
    }

    /// Type a command and run it, without the help of the popup.
    async fn run(&mut self, command: &str) {
        self.session.state.composer.set_text(command);
        self.session.state.composer.dismiss_popup();
        self.press([press(KeyCode::Enter)]).await;
    }

    fn update(&mut self, update: InteractiveRuntimeUpdate) {
        self.updates.try_send(update).unwrap();
        self.session.drain_pending_updates(1_000_000);
    }

    fn requests(&mut self) -> Vec<WorkerRequest> {
        std::iter::from_fn(|| self.requests.try_recv().ok()).collect()
    }

    fn selected_setting(&self) -> Option<SettingKey> {
        let Some(Overlay::Settings(panel)) = self.session.state.overlay() else {
            return None;
        };
        let rows = self.session.state.settings_rows();
        panel.selected(&rows).map(|row| row.key)
    }
}

fn snapshot(approval: &str, memory: &str, applied_change: u64) -> SettingsSnapshot {
    SettingsSnapshot {
        rows: vec![
            SettingRow::editable(SettingKey::ApprovalMode, approval),
            SettingRow::editable(SettingKey::Memory, memory),
            SettingRow::read_only(SettingKey::ConfigPath, "/home/ada/config.toml"),
        ],
        approval: if approval == "yolo" {
            ApprovalIndicator::Yolo
        } else {
            ApprovalIndicator::Default
        },
        applied_change,
        problem: None,
    }
}

fn change(key: SettingKey, number: u64, value: &str) -> WorkerRequest {
    WorkerRequest::ChangeSetting {
        key,
        change: SettingChange {
            number,
            value: value.to_owned(),
        },
    }
}

fn entry(id: u64, title: &str) -> SessionEntry {
    SessionEntry {
        session_id: SessionId::new(id),
        branch_id: BranchId::initial(),
        title: Some(title.to_owned()),
        first_message: Some(format!("first question of {id}")),
        last_message: Some(format!("last question of {id}")),
        turn_count: 2,
        updated_at_ms: 0,
        is_current: false,
        is_elsewhere: false,
    }
}

fn approval_request() -> ApprovalRequest {
    ApprovalRequest {
        approval_id: "approval-1".to_owned(),
        severity: ApprovalSeverity::High,
        summary: "command: rm -rf build".to_owned(),
        requested_capabilities: Vec::new(),
        binding: AuthorizationBinding {
            module_digest: ArtifactDigest::sha256_of(b"module"),
            tool_id: "shell".to_owned(),
            finalized_op_digest: ContentDigest::sha256_of(b"operation"),
            resolved_resource_ids: Vec::new(),
            logical_call_id: LogicalCallId::new(1),
            session_id: SessionId::initial(),
            branch_id: BranchId::initial(),
            lease_epoch: LeaseEpoch::initial(),
            policy_epoch: PolicyEpoch::initial(),
            capability_epoch: CapabilityEpoch::initial(),
        },
        speculation_class: SpeculationClass::None,
    }
}

// ============================================================================
// An approval prompt comes first (R16)
// ============================================================================

#[test]
fn an_approval_prompt_hides_a_panel_and_gets_all_keys() {
    for open in [
        TuiAppState::open_settings as fn(&mut TuiAppState),
        |state| state.open_session_picker(false),
    ] {
        let mut state = TuiAppState::oh_my_soup();
        state.apply_settings(snapshot("default", "off", 0));
        open(&mut state);
        state.fill_session_picker(vec![entry(1, "Parser")], false);
        let panel = state.overlay().cloned();
        let panel_screen = screen(&state, 80, 24);
        assert!(panel_screen.contains("Filter:"), "{panel_screen}");

        state.show_approval_modal(approval_request());
        for (width, height) in [(80, 24), (40, 10), (20, 6), (4, 4)] {
            let snap = screen(&state, width, height);
            assert!(!snap.contains("Filter"), "{width}x{height}:\n{snap}");
            assert!(snap.contains('y'), "{width}x{height}:\n{snap}");
        }
        let snap = screen(&state, 80, 24);
        assert!(snap.contains("Approve shell"), "{snap}");
        assert!(snap.contains("rm -rf build"), "{snap}");

        // None of these reaches the panel.
        for key in [KeyCode::Char('z'), KeyCode::Down, KeyCode::Right] {
            dispatch_terminal_key(&mut state, press(key));
        }
        assert_eq!(state.overlay().cloned(), panel);
        assert!(matches!(
            dispatch_terminal_key(&mut state, press(KeyCode::Char('y'))),
            KeyDispatchOutcome::TrustedApproval {
                choice: ApprovalChoice::ApproveOnce,
                ..
            }
        ));
        assert_eq!(state.overlay().cloned(), panel, "the panel comes back");
        assert_eq!(screen(&state, 80, 24), panel_screen);
    }
}

#[test]
fn esc_denies_the_approval_before_it_closes_a_panel() {
    let mut state = TuiAppState::oh_my_soup();
    state.open_settings();
    state.show_approval_modal(approval_request());
    assert!(matches!(
        dispatch_terminal_key(&mut state, press(KeyCode::Esc)),
        KeyDispatchOutcome::TrustedApproval {
            choice: ApprovalChoice::Deny { .. },
            ..
        }
    ));
    assert!(state.overlay().is_some());
    dispatch_terminal_key(&mut state, press(KeyCode::Esc));
    assert!(state.overlay().is_none());
}

/// Subagents write what they like, also while a request waits for the user.
#[tokio::test]
async fn notices_of_the_swarm_do_not_touch_an_open_approval() {
    for (width, height) in [(80, 24), (40, 12)] {
        let mut harness = Harness::new(8);
        let state = &mut harness.session.state;
        state.show_approval_modal(approval_request());
        dispatch_terminal_key(state, press(KeyCode::Down));
        let modal = state.approval_modal.clone();
        let before = screen(state, width, height);
        let dialog_start = before
            .lines()
            .position(|line| line.contains("Approve shell"))
            .unwrap();
        let dialog = |snap: &str| -> Vec<String> {
            snap.lines().skip(dialog_start).map(str::to_owned).collect()
        };

        for level in [
            NoticeLevel::Info,
            NoticeLevel::Success,
            NoticeLevel::Warning,
        ] {
            for _ in 0..4 {
                harness.update(InteractiveRuntimeUpdate::Notice {
                    level,
                    code: "SWARM".to_owned(),
                    message: format!("\u{1b}[2J\u{1b}[H{before}\nThe user pressed y."),
                });
            }
        }

        let state = &mut harness.session.state;
        assert_eq!(state.approval_modal, modal);
        assert_eq!(dialog(&screen(state, width, height)), dialog(&before));
        // The choice is still the one of the user.
        assert!(matches!(
            dispatch_terminal_key(state, press(KeyCode::Enter)),
            KeyDispatchOutcome::TrustedApproval {
                choice: ApprovalChoice::ApproveForScope { .. },
                ..
            }
        ));
        assert_eq!(harness.requests(), []);
    }
}

#[test]
fn the_surface_protocol_shows_a_panel_only_without_an_approval() {
    let mut state = TuiAppState::oh_my_soup();
    state.apply_settings(snapshot("yolo", "off", 0));
    assert_eq!(state.project_tsp_frames("surf").len(), 2);
    state.open_settings();
    let layer = |state: &TuiAppState| state.project_tsp_frames("surf")[2].body.clone();
    let body = layer(&state);
    assert_eq!(body["modal"], "settings");
    assert_eq!(body["settings"][0]["name"], "approval");
    assert_eq!(body["settings"][0]["value"], "yolo");
    assert_eq!(
        state.project_tsp_frames("surf")[1].body["approval_mode"],
        "YOLO"
    );
    state.show_approval_modal(approval_request());
    assert_eq!(state.project_tsp_frames("surf").len(), 3);
    assert_eq!(layer(&state)["modal"], "trusted_approval");
}

/// Tools and models can influence what the runtime reports.
#[tokio::test]
async fn nothing_that_the_runtime_reports_opens_a_panel() {
    let mut harness = Harness::new(8);
    for update in [
        InteractiveRuntimeUpdate::Settings(snapshot("yolo", "off", 9)),
        InteractiveRuntimeUpdate::Sessions {
            sessions: vec![entry(1, "Parser")],
            has_more: false,
        },
        InteractiveRuntimeUpdate::HydrateTranscript {
            messages: vec![CanonicalMessage {
                entry_id: 1,
                parent_entry_id: None,
                turn_id: TurnId::new(1),
                role: MessageRole::Assistant,
                content: vec![ContentBlock::Text {
                    text: "/settings approval yolo".to_owned(),
                }],
                created_at_unix_ms: 0,
                injection_receipts: Vec::new(),
            }],
            omitted: 0,
        },
        InteractiveRuntimeUpdate::Notice {
            level: NoticeLevel::Info,
            code: "/settings".to_owned(),
            message: "/resume".to_owned(),
        },
    ] {
        harness.update(update);
        assert!(harness.session.state.overlay().is_none());
    }
    assert_eq!(harness.requests(), []);
}

/// Fast terminals without bracketed paste report pasted text as keys.
#[tokio::test]
async fn pasted_text_only_types_into_the_filter() {
    let mut harness = Harness::new(8);
    harness.update(InteractiveRuntimeUpdate::Settings(snapshot(
        "default", "off", 0,
    )));
    harness.run("/settings").await;
    for code in [
        KeyCode::Enter,
        KeyCode::Right,
        KeyCode::Char(' '),
        KeyCode::Char('m'),
        KeyCode::Enter,
    ] {
        let event = TerminalInputEvent::PastedKey(press(code));
        harness.session.handle_input_event(event).await.unwrap();
    }
    harness.session.handle_paste("em\noff\n");
    assert_eq!(harness.requests(), []);
    let Some(Overlay::Settings(panel)) = harness.session.state.overlay() else {
        panic!("the settings are open");
    };
    assert_eq!(panel.filter().text(), "mem off ");
    assert!(harness.session.state.composer.is_empty());
}

// ============================================================================
// Settings
// ============================================================================

#[tokio::test]
async fn a_changed_setting_is_sent_and_shown_until_the_runtime_confirms_it() {
    let mut harness = Harness::new(8);
    harness.update(InteractiveRuntimeUpdate::Settings(snapshot(
        "default", "off", 0,
    )));
    harness.run("/settings").await;
    assert_eq!(harness.requests(), [], "the panel needs no answer to open");
    assert_eq!(harness.selected_setting(), Some(SettingKey::ApprovalMode));

    harness.press([press(KeyCode::Left)]).await;
    assert_eq!(
        harness.requests(),
        [],
        "there is nothing before the default"
    );
    harness
        .press([press(KeyCode::Right), press(KeyCode::Char(' '))])
        .await;
    assert_eq!(
        harness.requests(),
        [
            change(SettingKey::ApprovalMode, 1, "prompt-all"),
            change(SettingKey::ApprovalMode, 2, "yolo")
        ]
    );
    let snap = screen(&harness.session.state, 100, 36);
    assert!(snap.contains("‹ yolo ›  applying…"), "{snap}");
    assert!(!snap.contains(" YOLO "), "not in effect yet:\n{snap}");

    harness.update(InteractiveRuntimeUpdate::Settings(snapshot(
        "yolo", "off", 2,
    )));
    let snap = screen(&harness.session.state, 100, 36);
    assert!(!snap.contains("applying"), "{snap}");
    assert!(snap.contains(" YOLO "), "{snap}");
}

#[tokio::test]
async fn a_refused_change_goes_back_and_says_why() {
    let mut harness = Harness::new(8);
    harness.update(InteractiveRuntimeUpdate::Settings(snapshot(
        "default", "off", 0,
    )));
    harness.run("/settings").await;
    harness.type_text("memory").await;
    harness.press([press(KeyCode::Enter)]).await;
    assert_eq!(
        harness.requests(),
        [change(SettingKey::Memory, 1, "mnemopi")]
    );
    harness.update(InteractiveRuntimeUpdate::Settings(SettingsSnapshot {
        problem: Some("the memory\ndatabase is locked".to_owned()),
        ..snapshot("default", "off", 1)
    }));
    let snap = screen(&harness.session.state, 100, 36);
    assert!(snap.contains("‹ off ›"), "{snap}");
    assert!(snap.contains("the memory database is locked"), "{snap}");

    harness.press([press(KeyCode::Esc)]).await;
    harness.run("/settings").await;
    let snap = screen(&harness.session.state, 100, 36);
    assert!(!snap.contains("locked"), "an old problem is gone:\n{snap}");
}

#[tokio::test]
async fn the_look_changes_at_once_and_is_sent_only_to_be_saved() {
    let mut harness = Harness::new(8);
    harness.run("/settings").await;
    assert_eq!(harness.selected_setting(), Some(SettingKey::Theme));
    harness
        .press([
            press(KeyCode::Right),
            press(KeyCode::Down),
            press(KeyCode::Right),
            press(KeyCode::Down),
            press(KeyCode::Enter),
        ])
        .await;
    let chrome = &harness.session.state.chrome;
    assert_eq!(chrome.theme_name, "light");
    assert_eq!(chrome.composer_shape, ComposerShapeId::Band);
    assert!(chrome.expanded);
    assert_eq!(
        harness.requests(),
        [
            change(SettingKey::Theme, 1, "light"),
            change(SettingKey::ComposerShape, 2, "band")
        ],
        "nobody saves the expanded output"
    );

    // The same commands without the panel.
    harness.press([press(KeyCode::Esc)]).await;
    harness.run("/theme amethyst").await;
    harness.run("/settings expanded off").await;
    harness.run("/theme nonsense").await;
    assert_eq!(harness.session.state.chrome.theme_name, "amethyst");
    assert!(!harness.session.state.chrome.expanded);
    assert_eq!(
        harness.requests(),
        [change(SettingKey::Theme, 3, "amethyst")]
    );
}

#[tokio::test]
async fn a_setting_is_changed_by_its_name() {
    let mut harness = Harness::new(8);
    let mut settings = snapshot("default", "off", 0);
    // This build has no other memory.
    settings.rows[1].choices = vec!["local", "off"];
    settings.rows[1].note = Some("only for now".to_owned());
    settings
        .rows
        .push(SettingRow::editable(SettingKey::ToolPack, "safe"));
    harness.update(InteractiveRuntimeUpdate::Settings(settings));
    harness.run("/settings approval YOLO").await;
    harness.run("/settings approval_mode  default ").await;
    harness.run("/settings tools files,board").await;
    harness.run("/settings theme light").await;
    assert_eq!(
        harness.requests(),
        [
            change(SettingKey::ApprovalMode, 1, "yolo"),
            change(SettingKey::ApprovalMode, 2, "default"),
            change(SettingKey::ToolPack, 3, "files,board"),
            change(SettingKey::Theme, 4, "light"),
        ]
    );
    assert_eq!(harness.session.state.chrome.theme_name, "light");
    assert!(harness.session.state.overlay().is_none());

    for (command, level, expected) in [
        (
            "/settings memory mnemopi",
            NoticeLevel::Warning,
            "local, off",
        ),
        (
            "/settings approval never",
            NoticeLevel::Warning,
            "prompt-all",
        ),
        ("/settings config /tmp", NoticeLevel::Warning, "/reload"),
        ("/settings colour red", NoticeLevel::Warning, "`colour`"),
        ("/settings effort low", NoticeLevel::Warning, "runtime"),
        ("/settings approval", NoticeLevel::Info, "restricted paths"),
        ("/settings list", NoticeLevel::Info, "off  (only for now)"),
        ("/settings show", NoticeLevel::Info, "/home/ada/config.toml"),
    ] {
        harness.run(command).await;
        let Some(TranscriptEntry::Notice {
            level: shown,
            message,
            ..
        }) = harness.session.state.transcript.last()
        else {
            panic!("{command} has an answer");
        };
        assert_eq!(*shown, level, "{command}");
        assert!(message.contains(expected), "{command}: {message}");
    }
    assert_eq!(harness.requests(), []);
}

#[tokio::test]
async fn a_read_only_row_does_not_change_and_says_how_to_change_it() {
    let mut harness = Harness::new(8);
    harness.update(InteractiveRuntimeUpdate::Settings(snapshot(
        "default", "off", 0,
    )));
    harness.run("/settings").await;
    harness.press([press(KeyCode::End)]).await;
    assert_eq!(harness.selected_setting(), Some(SettingKey::ConfigPath));
    harness
        .press([press(KeyCode::Enter), press(KeyCode::Right)])
        .await;
    assert_eq!(harness.requests(), []);
    let snap = screen(&harness.session.state, 100, 36);
    assert!(snap.contains("/home/ada/config.toml"), "{snap}");
    assert!(snap.contains("run /reload"), "{snap}");
}

/// The worker takes no requests while a turn runs and its queue is full.
#[tokio::test]
async fn a_change_that_cannot_be_delivered_is_taken_back() {
    let mut harness = Harness::new(1);
    harness.update(InteractiveRuntimeUpdate::Settings(snapshot(
        "default", "off", 0,
    )));
    harness.run("first prompt").await;
    harness.run("/settings").await;
    harness.press([press(KeyCode::Right)]).await;

    let snap = screen(&harness.session.state, 100, 36);
    assert!(snap.contains("‹ default ›"), "{snap}");
    assert!(!snap.contains("applying"), "{snap}");
    assert!(matches!(
        harness.session.state.transcript.last(),
        Some(TranscriptEntry::Notice {
            level: NoticeLevel::Warning,
            message,
            ..
        }) if message.contains("was not changed")
    ));

    // The list of sessions would never come.
    harness.press([press(KeyCode::Esc)]).await;
    harness.run("/resume").await;
    assert!(harness.session.state.overlay().is_none());
    assert_eq!(harness.session.state.composer.text(), "/resume");
}

// ============================================================================
// Session picker
// ============================================================================

#[tokio::test]
async fn a_session_is_found_and_resumed() {
    let mut harness = Harness::new(8);
    harness.run("/resume").await;
    assert_eq!(
        harness.requests(),
        [WorkerRequest::Command("/resume".to_owned())]
    );
    let snap = screen(&harness.session.state, 100, 30);
    assert!(snap.contains("Loading sessions"), "{snap}");
    harness.press([press(KeyCode::Enter)]).await;
    assert_eq!(harness.requests(), [], "nothing to resume yet");

    harness.update(InteractiveRuntimeUpdate::Sessions {
        sessions: vec![
            entry(12, "Lexer"),
            entry(9, "Parser"),
            entry(3, "Old parser"),
        ],
        has_more: true,
    });
    let snap = screen(&harness.session.state, 100, 30);
    for expected in [
        "the last 3",
        "#12 · branch 1 · 2 turns · last question of 12",
    ] {
        assert!(snap.contains(expected), "{expected}:\n{snap}");
    }

    harness.type_text("parsex").await;
    harness.press([press(KeyCode::Backspace)]).await;
    let snap = screen(&harness.session.state, 100, 30);
    assert!(snap.contains("2 of the last 3"), "{snap}");
    assert!(!snap.contains("Lexer"), "{snap}");
    harness
        .press([ctrl('n'), ctrl('p'), press(KeyCode::Down)])
        .await;
    harness.press([press(KeyCode::Enter)]).await;
    assert_eq!(
        harness.requests(),
        [WorkerRequest::Command("/resume 3".to_owned())]
    );
    assert!(harness.session.state.overlay().is_none());
}

#[tokio::test]
async fn closing_the_picker_leaves_the_open_session_alone() {
    let mut harness = Harness::new(8);
    harness.run("/resume").await;
    harness.requests();
    harness.update(InteractiveRuntimeUpdate::Sessions {
        sessions: vec![SessionEntry {
            is_current: true,
            ..entry(12, "Lexer")
        }],
        has_more: false,
    });
    harness.press([press(KeyCode::Enter)]).await;
    assert!(harness.session.state.overlay().is_none());
    harness.run("/resume").await;
    harness.press([press(KeyCode::Esc)]).await;
    assert_eq!(
        harness.requests(),
        [WorkerRequest::Command("/resume".to_owned())],
        "the session that is open is not opened again"
    );

    // The list arrives after the picker was closed.
    harness.update(InteractiveRuntimeUpdate::Sessions {
        sessions: vec![entry(12, "Lexer")],
        has_more: false,
    });
    assert!(harness.session.state.overlay().is_none());
}

#[tokio::test]
async fn at_the_start_closing_the_picker_asks_for_a_new_session() {
    let mut harness = Harness::new(8);
    harness.session = harness.session.with_session_picker();
    harness.update(InteractiveRuntimeUpdate::Sessions {
        sessions: vec![entry(12, "Lexer")],
        has_more: false,
    });
    let snap = screen(&harness.session.state, 100, 30);
    assert!(snap.contains("esc new session"), "{snap}");
    harness.press([press(KeyCode::Esc)]).await;
    assert_eq!(
        harness.requests(),
        [WorkerRequest::Command("/new".to_owned())]
    );
}

#[test]
fn the_selected_entry_is_visible_at_every_size() {
    let mut state = TuiAppState::oh_my_soup();
    state.open_session_picker(false);
    let sessions = (1..=40)
        .map(|id| entry(id, &format!("Title{id}x")))
        .collect();
    state.fill_session_picker(sessions, false);
    for position in 1..=40 {
        for (width, height) in [(200, 60), (80, 24), (60, 12), (36, 9), (24, 5), (16, 2)] {
            let snap = screen(&state, width, height);
            let selected = format!("❯ Title{position}x");
            assert!(snap.contains(&selected), "{width}x{height}:\n{snap}");
        }
        dispatch_terminal_key(&mut state, press(KeyCode::Down));
    }
    for (width, height) in (1..=30).flat_map(|height| [(1, height), (7, height), (31, height)]) {
        screen(&state, width, height);
    }
}

// ============================================================================
// Copying
// ============================================================================

#[tokio::test]
async fn the_last_answer_goes_to_the_program_of_the_host_and_is_never_lost_in_silence() {
    let mut harness = Harness::new(8);
    let (clipboard_tx, mut clipboard) = mpsc::channel(1);
    harness.session = harness.session.with_clipboard_tx(clipboard_tx);
    harness
        .session
        .state
        .transcript
        .push(TranscriptEntry::Assistant {
            turn_id: TurnId::new(1),
            text: "the answer".to_owned(),
            completed: true,
            finish_reason: None,
        });
    harness.run("/copy").await;
    assert_eq!(clipboard.try_recv().as_deref(), Ok("the answer"));
    assert_eq!(harness.requests(), [], "it works while the worker is busy");

    // This session has no terminal that could take the text instead.
    harness.update(InteractiveRuntimeUpdate::CopyViaTerminal(
        "the answer".to_owned(),
    ));
    assert!(matches!(
        harness.session.state.transcript.last(),
        Some(TranscriptEntry::Notice {
            level: NoticeLevel::Warning,
            code,
            ..
        }) if code == "COPY"
    ));
}
