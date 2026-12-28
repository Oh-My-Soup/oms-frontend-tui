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
    SettingKey, SettingRow, SettingsSnapshot, SlashCommandEffect, TerminalInputEvent,
    ThinkingEffort, TranscriptEntry, TrustedTuiApprovalChannel, TuiAction, TuiAppState,
    UiChromeConfig, WorkerRequest, buffer_to_string, dispatch_terminal_key,
    render_oh_my_soup_to_test_buffer,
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

/// The answers come as notices, so a panel would stay empty.
#[tokio::test]
async fn commands_of_the_runtime_reach_it_and_open_no_panel() {
    let mut harness = Harness::new(4);
    for command in [
        "/btw why?",
        "/branch graph",
        "/retry",
        "/modelpreset use fast",
        "/shake",
        "/notes add keep the API stable",
        "/worktree",
        "/forget-approvals",
        "/ttsr",
        "/restart",
    ] {
        harness.run(command).await;
        assert_eq!(
            harness.requests(),
            [WorkerRequest::Command(command.to_owned())]
        );
        assert_eq!(harness.session.state.overlay(), None, "{command}");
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

/// While there is a draft, a letter may belong to it.
#[test]
fn the_prompt_names_only_the_keys_that_work() {
    for (width, height, with_letters, with_draft) in [
        (80, 24, "y approve", "enter select"),
        (40, 8, "y approve · s scope", "enter select"),
        (8, 6, "y/n?", "⏎/n?"),
    ] {
        let mut state = TuiAppState::oh_my_soup();
        state.show_approval_modal(approval_request());
        let snap = screen(&state, width, height);
        assert!(snap.contains(with_letters), "{width}x{height}:\n{snap}");

        state.composer.set_text("a draft");
        let snap = screen(&state, width, height);
        assert!(snap.contains(with_draft), "{width}x{height}:\n{snap}");
        assert!(!snap.contains(with_letters), "{width}x{height}:\n{snap}");
    }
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

#[tokio::test]
async fn a_waiting_change_is_shown_after_the_panel_was_closed() {
    for is_typed in [false, true] {
        let mut harness = Harness::new(8);
        harness.update(InteractiveRuntimeUpdate::Settings(snapshot(
            "default", "off", 0,
        )));
        if is_typed {
            harness.run("/settings approval yolo").await;
        } else {
            harness.run("/settings").await;
            harness
                .press([KeyCode::Right, KeyCode::Right, KeyCode::Esc].map(press))
                .await;
        }
        let number = u64::try_from(harness.requests().len()).unwrap();

        harness.run("/settings").await;
        let snap = screen(&harness.session.state, 100, 36);
        assert!(snap.contains("‹ yolo ›  applying…"), "{snap}");
        assert!(!snap.contains(" YOLO "), "not in effect yet:\n{snap}");
        harness.press([press(KeyCode::Esc)]).await;
        for command in ["/settings approval", "/settings list"] {
            harness.run(command).await;
            let last = harness.session.state.transcript.last();
            assert!(
                matches!(last, Some(TranscriptEntry::Notice { message, .. })
                    if message.contains("yolo  applying…  (now default)")),
                "{last:?}"
            );
        }

        harness.update(InteractiveRuntimeUpdate::Settings(snapshot(
            "yolo", "off", number,
        )));
        harness.session.state.transcript.clear();
        harness.run("/settings").await;
        let snap = screen(&harness.session.state, 100, 36);
        assert!(snap.contains("‹ yolo ›"), "{snap}");
        assert!(!snap.contains("applying"), "{snap}");
        assert!(snap.contains(" YOLO "), "{snap}");
    }
}

#[tokio::test]
async fn a_typed_change_says_that_it_waits_for_the_running_turn() {
    let mut harness = Harness::new(8);
    harness.update(InteractiveRuntimeUpdate::Settings(snapshot(
        "default", "off", 0,
    )));
    harness.session.state.dock.active_turn_id = Some(TurnId::new(1));
    harness.run("/settings approval yolo").await;
    assert_eq!(
        harness.requests(),
        [change(SettingKey::ApprovalMode, 1, "yolo")]
    );
    assert!(matches!(
        harness.session.state.transcript.last(),
        Some(TranscriptEntry::Notice {
            level: NoticeLevel::Info,
            message,
            ..
        }) if message.contains("when the running turn is over")
    ));
}

/// The host repeats the problem of the last change in every snapshot.
#[tokio::test]
async fn a_problem_that_was_seen_does_not_come_back() {
    let mut harness = Harness::new(8);
    let failed = |number| SettingsSnapshot {
        problem: Some("the database is locked".to_owned()),
        ..snapshot("default", "off", number)
    };
    harness.run("/settings").await;
    harness.update(InteractiveRuntimeUpdate::Settings(failed(1)));
    let is_shown = |harness: &Harness| screen(&harness.session.state, 100, 36).contains("locked");
    assert!(is_shown(&harness));

    harness.press([press(KeyCode::Esc)]).await;
    harness.run("/settings").await;
    let mut again = failed(1);
    again
        .rows
        .push(SettingRow::editable(SettingKey::ThinkingEffort, "low"));
    harness.update(InteractiveRuntimeUpdate::Settings(again));
    assert!(!is_shown(&harness));

    // The next change fails for the same reason.
    harness.update(InteractiveRuntimeUpdate::Settings(failed(2)));
    assert!(is_shown(&harness));
}

#[tokio::test]
async fn a_problem_that_arrived_while_closed_is_shown_when_settings_open() {
    let mut harness = Harness::new(8);
    let failed = |number| SettingsSnapshot {
        problem: Some("the database is locked".to_owned()),
        ..snapshot("default", "off", number)
    };
    let is_shown = |harness: &Harness| screen(&harness.session.state, 100, 36).contains("locked");

    // 1. Queued change fails after the user closed the settings panel with Esc.
    harness.update(InteractiveRuntimeUpdate::Settings(snapshot(
        "default", "off", 0,
    )));
    harness.run("/settings").await;
    harness.type_text("memory").await;
    harness
        .press([press(KeyCode::Enter), press(KeyCode::Esc)])
        .await;
    assert!(harness.session.state.overlay().is_none());

    harness.update(InteractiveRuntimeUpdate::Settings(failed(1)));

    // Opening and closing another overlay does not mark an unseen settings problem as seen.
    harness.session.state.open_session_picker(false);
    harness.press([press(KeyCode::Esc)]).await;

    harness.run("/settings").await;
    assert!(
        is_shown(&harness),
        "unseen problem arriving while closed must be shown when /settings opens"
    );

    // Closing the settings panel after viewing marks the problem as seen and suppresses repeats.
    harness.press([press(KeyCode::Esc)]).await;
    harness.run("/settings").await;
    assert!(!is_shown(&harness), "seen problem must not come back");
    harness.update(InteractiveRuntimeUpdate::Settings(failed(1)));
    assert!(
        !is_shown(&harness),
        "repeated snapshot for the same failed change stays suppressed"
    );

    // 2. A later failure arriving while closed (e.g. via `/settings <k> <v>`) is shown on open.
    harness.press([press(KeyCode::Esc)]).await;
    harness.run("/settings memory mnemopi").await;
    harness.update(InteractiveRuntimeUpdate::Settings(failed(2)));
    harness.run("/settings").await;
    assert!(is_shown(&harness));
}

/// The first pack on the list has the shell, and no key could bring the list of tools back.
#[tokio::test]
async fn a_key_does_not_replace_a_list_of_tools() {
    let mut harness = Harness::new(8);
    harness.update(InteractiveRuntimeUpdate::Settings(SettingsSnapshot {
        rows: vec![SettingRow::editable(SettingKey::ToolPack, "files")],
        ..SettingsSnapshot::default()
    }));
    harness.run("/settings").await;
    assert_eq!(harness.selected_setting(), Some(SettingKey::ToolPack));
    harness
        .press(
            [
                KeyCode::Left,
                KeyCode::Right,
                KeyCode::Char(' '),
                KeyCode::Enter,
            ]
            .map(press),
        )
        .await;
    assert_eq!(harness.requests(), []);
    let snap = screen(&harness.session.state, 100, 36);
    assert!(snap.contains("/settings tools <value>"), "{snap}");
}

#[test]
fn the_selected_setting_is_visible_at_every_size() {
    let mut state = TuiAppState::oh_my_soup();
    state.apply_settings(snapshot("default", "off", 0));
    state.open_settings();
    for row in state.settings_rows() {
        for (width, height) in [(100, 36), (80, 12), (80, 5), (80, 2), (80, 1)] {
            let snap = screen(&state, width, height);
            let selected = format!("❯ {}", row.key.label());
            assert!(snap.contains(&selected), "{width}x{height}:\n{snap}");
        }
        dispatch_terminal_key(&mut state, press(KeyCode::Down));
    }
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

#[tokio::test]
async fn modified_enter_does_not_accept_in_open_panel() {
    let modified_enters = [
        KeyModifiers::SHIFT,
        KeyModifiers::ALT,
        KeyModifiers::CONTROL,
    ]
    .map(|modifiers| KeyEvent::new(KeyCode::Enter, modifiers));

    let mut settings_harness = Harness::new(8);
    settings_harness.update(InteractiveRuntimeUpdate::Settings(snapshot(
        "default", "off", 0,
    )));
    settings_harness.run("/settings").await;
    settings_harness.press(modified_enters).await;
    assert_eq!(
        settings_harness.requests(),
        [],
        "modified Enter must not step settings"
    );
    settings_harness.press([press(KeyCode::Enter)]).await;
    assert_eq!(
        settings_harness.requests(),
        [change(SettingKey::ApprovalMode, 1, "prompt-all")]
    );

    let mut sessions_harness = Harness::new(8);
    sessions_harness.run("/resume").await;
    sessions_harness.requests();
    sessions_harness.update(InteractiveRuntimeUpdate::Sessions {
        sessions: vec![entry(12, "Lexer")],
        has_more: false,
    });
    sessions_harness.press(modified_enters).await;
    assert!(
        sessions_harness.session.state.overlay().is_some(),
        "modified Enter must not resume a session"
    );
    assert_eq!(sessions_harness.requests(), []);
    sessions_harness.press([press(KeyCode::Enter)]).await;
    assert_eq!(
        sessions_harness.requests(),
        [WorkerRequest::Command("/resume 12".to_owned())]
    );
}

#[tokio::test]
async fn shrinking_settings_snapshot_keeps_selection_keys_and_projection_in_sync() {
    // 1. Active filter matches a read-only row whose value changes, shrinking visible rows.
    let mut harness = Harness::new(8);
    harness.update(InteractiveRuntimeUpdate::Settings(SettingsSnapshot {
        rows: vec![
            SettingRow::editable(SettingKey::ToolPack, "standard"),
            SettingRow::read_only(SettingKey::DeniedTools, "none"),
            SettingRow::read_only(SettingKey::RestrictedPaths, "none"),
        ],
        ..SettingsSnapshot::default()
    }));
    harness.run("/settings").await;
    harness.type_text("none").await;
    harness.press([press(KeyCode::End)]).await;
    assert_eq!(
        harness.selected_setting(),
        Some(SettingKey::RestrictedPaths)
    );

    harness.update(InteractiveRuntimeUpdate::Settings(SettingsSnapshot {
        rows: vec![
            SettingRow::editable(SettingKey::ToolPack, "standard"),
            SettingRow::read_only(SettingKey::DeniedTools, "1: shell"),
            SettingRow::read_only(SettingKey::RestrictedPaths, "1: /etc"),
        ],
        ..SettingsSnapshot::default()
    }));
    let snap = screen(&harness.session.state, 100, 36);
    assert!(snap.contains("❯ Tool pack"), "{snap}");
    assert!(snap.contains("‹ standard ›"), "{snap}");
    assert_eq!(harness.selected_setting(), Some(SettingKey::ToolPack));
    let layer = &harness.session.state.project_tsp_frames("surf")[2].body;
    assert_eq!(layer["settings"].as_array().map(Vec::len), Some(1));
    assert_eq!(layer["selected"], 0);

    harness.press([press(KeyCode::Enter)]).await;
    assert_eq!(
        harness.requests(),
        [change(SettingKey::ToolPack, 1, "safe")]
    );

    // 2. Unfiltered snapshot with fewer rows clamps selection onto the last remaining editable row.
    let mut unfiltered = Harness::new(8);
    unfiltered.update(InteractiveRuntimeUpdate::Settings(snapshot(
        "default", "off", 0,
    )));
    unfiltered.run("/settings").await;
    unfiltered.press([press(KeyCode::End)]).await;
    assert_eq!(unfiltered.selected_setting(), Some(SettingKey::ConfigPath));

    unfiltered.update(InteractiveRuntimeUpdate::Settings(
        SettingsSnapshot::default(),
    ));
    assert_eq!(
        unfiltered.selected_setting(),
        Some(SettingKey::ExpandedOutput)
    );
    let layer = &unfiltered.session.state.project_tsp_frames("surf")[2].body;
    assert_eq!(layer["settings"].as_array().map(Vec::len), Some(3));
    assert_eq!(layer["selected"], 2);
    unfiltered.press([press(KeyCode::Enter)]).await;
    assert!(unfiltered.session.state.chrome.expanded);
}

/// The panel can be open before the host reports its settings, which come above the own ones.
#[tokio::test]
async fn rows_inserted_above_the_selection_do_not_redirect_a_key() {
    let mut harness = Harness::new(8);
    harness.run("/settings").await;
    harness.press([press(KeyCode::Down)]).await;
    assert_eq!(harness.selected_setting(), Some(SettingKey::ComposerShape));

    harness.update(InteractiveRuntimeUpdate::Settings(SettingsSnapshot {
        rows: vec![
            SettingRow::editable(SettingKey::ApprovalMode, "default"),
            SettingRow::editable(SettingKey::ShellSandbox, "on"),
        ],
        ..SettingsSnapshot::default()
    }));
    assert_eq!(harness.selected_setting(), Some(SettingKey::ComposerShape));

    harness.press([press(KeyCode::Enter)]).await;
    let requests = harness.requests();
    assert!(
        matches!(
            requests.as_slice(),
            [WorkerRequest::ChangeSetting {
                key: SettingKey::ComposerShape,
                ..
            }]
        ),
        "{requests:?}"
    );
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
            // A list without details names the session in the only row.
            let number = if width < 44 {
                format!("#{position} ")
            } else {
                String::new()
            };
            let selected = format!("❯ {number}Title{position}x");
            assert!(snap.contains(&selected), "{width}x{height}:\n{snap}");
        }
        dispatch_terminal_key(&mut state, press(KeyCode::Down));
    }
    for (width, height) in (1..=30).flat_map(|height| [(1, height), (7, height), (31, height)]) {
        screen(&state, width, height);
    }
}

#[test]
fn sessions_with_the_same_title_differ_by_their_number() {
    let mut state = TuiAppState::oh_my_soup();
    state.open_session_picker(false);
    state.fill_session_picker(vec![entry(12, "Parser"), entry(9, "Parser")], false);
    for width in [40, 80] {
        let snap = screen(&state, width, 24);
        assert!(snap.contains("#12 ") && snap.contains("#9 "), "{snap}");
    }
}

// ============================================================================
// The command popup
// ============================================================================

/// The rows of the host that the commands below are about, each with a value that is not the first.
fn careful_settings() -> SettingsSnapshot {
    SettingsSnapshot {
        rows: vec![
            SettingRow::editable(SettingKey::ApprovalMode, "prompt-all"),
            SettingRow::editable(SettingKey::ThinkingEffort, "high"),
            SettingRow::editable(SettingKey::ExecutionMode, "plan"),
            SettingRow::editable(SettingKey::ToolPack, "safe"),
        ],
        approval: ApprovalIndicator::AskAll,
        ..SettingsSnapshot::default()
    }
}

fn typed(text: &str) -> impl Iterator<Item = KeyEvent> + '_ {
    text.chars().map(|ch| press(KeyCode::Char(ch)))
}

/// `Tab` makes room for an argument, and `Enter` runs the command without one.
#[tokio::test]
async fn a_value_that_can_be_left_out_is_never_chosen_for_the_user() {
    let tab_enter = &[KeyCode::Tab, KeyCode::Enter][..];
    for (text, keys, expected) in [
        ("/settings to", tab_enter, "/settings tools"),
        ("/settings mode", tab_enter, "/settings mode"),
        ("/mode", tab_enter, "/mode"),
        // The whole name comes first now, so this is the other command.
        (
            "/mode",
            &[KeyCode::Down, KeyCode::Tab, KeyCode::Enter],
            "/model",
        ),
        ("/settings approval", tab_enter, "/settings approval"),
        ("/branch", tab_enter, "/branch"),
        ("/resume", tab_enter, "/resume"),
        ("/effort", tab_enter, "/effort"),
        ("/settings", tab_enter, "/settings"),
        ("/swarm channel", tab_enter, "/swarm channel"),
        ("/irc", tab_enter, "/irc"),
        // Another `Tab` chooses nothing either.
        (
            "/mode",
            &[KeyCode::Tab, KeyCode::Tab, KeyCode::Enter],
            "/mode",
        ),
        ("/settings tools ", &[KeyCode::Enter], "/settings tools"),
        ("/effort high ", &[KeyCode::Enter], "/effort high"),
    ] {
        let all_keys = || typed(text).chain(keys.iter().copied().map(press));

        let mut state = TuiAppState::oh_my_soup();
        state.apply_settings(careful_settings());
        for key in all_keys() {
            let outcome = dispatch_terminal_key(&mut state, key);
            assert_eq!(outcome, KeyDispatchOutcome::None, "{text} {keys:?}");
        }
        assert!(state.composer.is_empty(), "{text} {keys:?}");
        let ran = state.composer.history().last().map(|line| line.trim_end());
        assert_eq!(ran, Some(expected), "{text} {keys:?}");

        // What a runtime gets.
        let mut harness = Harness::new(8);
        harness.update(InteractiveRuntimeUpdate::Settings(careful_settings()));
        harness.press(all_keys()).await;
        let requests = if expected.starts_with("/settings") {
            Vec::new()
        } else if expected == "/model" {
            assert!(
                matches!(
                    harness.session.state.overlay(),
                    Some(Overlay::ModelPicker(picker)) if picker.is_persistent()
                ),
                "{text} {keys:?}"
            );
            vec![WorkerRequest::Action(TuiAction::OpenModelPicker {
                persistent: true,
            })]
        } else {
            vec![WorkerRequest::Command(expected.to_owned())]
        };
        assert_eq!(harness.requests(), requests, "{text} {keys:?}");
    }
}

#[tokio::test]
async fn bare_model_and_models_commands_open_picker_while_arguments_delegate_to_runtime() {
    for bare in ["/model", "/models", "/models   "] {
        let mut harness = Harness::new(8);
        harness.run(bare).await;
        assert!(
            matches!(
                harness.session.state.overlay(),
                Some(Overlay::ModelPicker(picker)) if picker.is_persistent()
            ),
            "connected runtime `{bare}` should open persistent ModelPicker"
        );
        assert_eq!(
            harness.requests(),
            vec![WorkerRequest::Action(TuiAction::OpenModelPicker {
                persistent: true,
            })],
            "connected runtime `{bare}` should request OpenModelPicker"
        );
    }

    for with_arg in ["/model gpt-5", "/models rainserver/qwen4-fp8-base-vllm"] {
        let mut harness = Harness::new(8);
        harness.run(with_arg).await;
        assert!(
            harness.session.state.overlay().is_none(),
            "connected runtime `{with_arg}` must not open ModelPicker"
        );
        assert_eq!(
            harness.requests(),
            vec![WorkerRequest::Command(with_arg.to_owned())],
            "connected runtime `{with_arg}` must dispatch RuntimeCommand"
        );
    }

    // Offline / no-worker fallback: bare `/model` and `/models` open the picker instead of cycling
    // thinking effort.
    for bare in ["/model", "/models"] {
        let mut state = TuiAppState::oh_my_soup();
        state.chrome.thinking_effort = ThinkingEffort::Medium;
        assert_eq!(
            state.execute_slash_command(bare),
            SlashCommandEffect::Handled,
            "offline `{bare}`"
        );
        assert!(
            matches!(
                state.overlay(),
                Some(Overlay::ModelPicker(picker)) if picker.is_persistent()
            ),
            "offline `{bare}` should open persistent ModelPicker"
        );
        assert_eq!(
            state.chrome.thinking_effort,
            ThinkingEffort::Medium,
            "offline `{bare}` must not cycle thinking_effort"
        );
    }

    // Offline with standalone terminal key dispatch.
    for bare in ["/model", "/models"] {
        let mut state = TuiAppState::oh_my_soup();
        state.chrome.thinking_effort = ThinkingEffort::Medium;
        state.composer.set_text(bare);
        state.composer.dismiss_popup();
        assert_eq!(
            dispatch_terminal_key(&mut state, press(KeyCode::Enter)),
            KeyDispatchOutcome::None
        );
        assert!(
            matches!(
                state.overlay(),
                Some(Overlay::ModelPicker(picker)) if picker.is_persistent()
            ),
            "standalone `{bare}` should open persistent ModelPicker"
        );
        assert_eq!(state.chrome.thinking_effort, ThinkingEffort::Medium);
    }

    // Offline `/model <arg>` still handles effort and model labels without opening the overlay.
    let mut offline_arg = TuiAppState::oh_my_soup();
    assert_eq!(
        offline_arg.execute_slash_command("/models low"),
        SlashCommandEffect::Handled
    );
    assert!(offline_arg.overlay().is_none());
    assert_eq!(offline_arg.chrome.thinking_effort, ThinkingEffort::Low);
    assert_eq!(
        offline_arg.execute_slash_command("/model custom-model"),
        SlashCommandEffect::Handled
    );
    assert!(offline_arg.overlay().is_none());
    assert_eq!(offline_arg.chrome.model_label, "custom-model");
}

#[tokio::test]
async fn looking_at_a_setting_explains_it() {
    let mut harness = Harness::new(8);
    harness.update(InteractiveRuntimeUpdate::Settings(careful_settings()));
    harness.type_text("/settings to").await;
    harness.press([press(KeyCode::Tab)]).await;
    let snap = screen(&harness.session.state, 100, 36);
    assert!(snap.contains("/settings tools standard"), "{snap}");
    assert!(!snap.contains("❯ 🔧"), "nothing is chosen yet:\n{snap}");
    harness.press([press(KeyCode::Enter)]).await;
    assert!(matches!(
        harness.session.state.transcript.last(),
        Some(TranscriptEntry::Notice {
            level: NoticeLevel::Info,
            message,
            ..
        }) if message.starts_with("Tool pack: safe")
    ));
}

#[test]
fn a_list_of_values_starts_at_the_current_one() {
    for (text, keys, expected) in [
        (
            "/settings tools ",
            &[KeyCode::Down][..],
            "/settings tools safe",
        ),
        ("/settings tools ", &[KeyCode::Up], "/settings tools safe"),
        (
            "/settings approval_mode ",
            &[KeyCode::Down, KeyCode::Down],
            "/settings approval yolo",
        ),
        ("/mode ", &[KeyCode::Down], "/mode plan"),
        ("/think ", &[KeyCode::Down, KeyCode::Up], "/effort medium"),
        (
            "/settings theme ",
            &[KeyCode::Down],
            "/settings theme light",
        ),
        ("/settings ", &[KeyCode::Down], "/settings list"),
        ("/branch ", &[KeyCode::Down], "/branch new"),
        ("/resume l", &[], "/resume last"),
        ("/mode n", &[], "/mode normal"),
    ] {
        let mut state = TuiAppState::oh_my_soup();
        state.apply_settings(careful_settings());
        state.chrome.theme_name = "light".to_owned();
        let accept = [KeyCode::Tab, KeyCode::Enter];
        for key in typed(text).chain(keys.iter().chain(&accept).copied().map(press)) {
            dispatch_terminal_key(&mut state, key);
        }
        let ran = state.composer.history().last();
        assert_eq!(ran.map(String::as_str), Some(expected), "{text} {keys:?}");
    }
}

#[tokio::test]
async fn new_does_not_drop_a_text_in_silence() {
    for command in ["/new fix the parser", "/fresh fix the parser"] {
        let mut harness = Harness::new(8);
        harness.type_text(command).await;
        harness.press([press(KeyCode::Enter)]).await;
        assert_eq!(harness.requests(), []);
        assert_eq!(harness.session.state.composer.text(), command);
        assert_eq!(harness.session.state.composer.history(), [] as [&str; 0]);
        assert!(matches!(
            harness.session.state.transcript.last(),
            Some(TranscriptEntry::Notice {
                level: NoticeLevel::Warning,
                ..
            })
        ));

        harness.run("/new").await;
        assert_eq!(
            harness.requests(),
            [WorkerRequest::Command("/new".to_owned())]
        );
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
