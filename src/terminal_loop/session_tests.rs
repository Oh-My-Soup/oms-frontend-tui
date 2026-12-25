//! Unit tests for [`InteractiveTuiSession`] answer-guard timing and prompt safety.

use std::{
    io,
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use oms_contracts::{
    ApprovalDecision, ApprovalRequest, ApprovalSeverity, ArtifactDigest, AuthorizationBinding,
    BranchId, CapabilityEpoch, ContentDigest, EngineEvent, HostUiRequest, HostUiResponse,
    LeaseEpoch, LogicalCallId, PolicyEpoch, ResourceHandleId, RunId, SessionId, SpeculationClass,
    TurnId,
};
use oms_sdk::TrustedApprovalChannel;
use ratatui::{Terminal, backend::TestBackend, layout::Rect};
use tokio::sync::{mpsc, watch};

use super::{
    answer_guard::{AnswerGuard, SETTLE_TIME},
    messages::{TerminalInputEvent, WorkerRequest},
    paste_detection::{BurstDetector, InputDetector},
    session::{InteractiveSessionError, InteractiveTuiSession},
};
use crate::{
    TrustedTuiApprovalChannel,
    actions::TuiAction,
    app::{TuiAppState, UiChromeConfig},
    approval::UntrustedFrontendUiHandle,
    overlay::{Overlay, SecretPasteChoice, SessionEntry, TreeFilter, TreeNodeEntry, TreeNodeRole},
    settings::{SettingKey, SettingRow, SettingsSnapshot},
};

fn approval_request() -> ApprovalRequest {
    ApprovalRequest {
        approval_id: "approval-1".to_owned(),
        severity: ApprovalSeverity::High,
        summary: "Run a command".to_owned(),
        requested_capabilities: Vec::new(),
        binding: AuthorizationBinding {
            module_digest: ArtifactDigest::sha256_of(b"module"),
            tool_id: "shell".to_owned(),
            finalized_op_digest: ContentDigest::sha256_of(b"operation"),
            resolved_resource_ids: vec![ResourceHandleId::new("workspace").unwrap()],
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

fn new_session(capacity: usize) -> (InteractiveTuiSession, TrustedTuiApprovalChannel) {
    let (channel, driver, _untrusted) =
        TrustedTuiApprovalChannel::new_isolated(capacity, Duration::from_secs(60));
    let (_update_tx, update_rx) = mpsc::channel(1);
    let (prompt_tx, _prompt_rx) = mpsc::channel(1);
    let session =
        InteractiveTuiSession::new(UiChromeConfig::default(), driver, update_rx, prompt_tx);
    (session, channel)
}

/// What the worker gets if the settings are open while `keys` wait to be read.
async fn requests_with_open_settings(
    settle_time: Duration,
    keys: &[KeyCode],
) -> Vec<WorkerRequest> {
    let (session, _channel) = new_session(4);
    let (request_tx, mut requests) = mpsc::channel(8);
    let mut session = session.with_worker_request_tx(request_tx);
    session.answer_guard = AnswerGuard::new(settle_time);
    session.state.apply_settings(SettingsSnapshot {
        rows: vec![SettingRow::editable(SettingKey::ApprovalMode, "default")],
        ..SettingsSnapshot::default()
    });
    session.state.open_settings();
    run_with_keys(&mut session, keys).await;
    std::iter::from_fn(|| requests.try_recv().ok()).collect()
}

/// Run the session until it has read `keys`.
async fn run_with_keys(session: &mut InteractiveTuiSession, keys: &[KeyCode]) {
    let (key_tx, mut key_rx) = mpsc::channel(8);
    for &code in keys {
        let key = KeyEvent::new(code, KeyModifiers::NONE);
        key_tx.try_send(Ok(key)).unwrap();
    }
    let quit = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    key_tx.try_send(Ok(quit)).unwrap();
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    session
        .run_with_key_channel(&mut terminal, &mut key_rx)
        .await
        .unwrap();
}

#[tokio::test]
async fn the_key_that_opened_the_settings_changes_none_of_them() {
    let long = Duration::from_secs(3_600);
    let held = [KeyCode::Enter, KeyCode::Enter, KeyCode::Right];
    assert_eq!(requests_with_open_settings(long, &held).await, []);
    // Typing ahead does not show that somebody has seen the panel.
    let typed_ahead = [KeyCode::Char('a'), KeyCode::Enter];
    assert_eq!(requests_with_open_settings(long, &typed_ahead).await, []);

    for keys in [
        &[KeyCode::Up, KeyCode::Down, KeyCode::Enter][..],
        &[KeyCode::Down, KeyCode::Up, KeyCode::Right],
    ] {
        let requests = requests_with_open_settings(long, keys).await;
        assert_eq!(requests.len(), 1, "{keys:?}: {requests:?}");
    }
    let after_a_pause = requests_with_open_settings(Duration::ZERO, &[KeyCode::Enter]).await;
    assert_eq!(after_a_pause.len(), 1, "{after_a_pause:?}");
}

/// The `Enter` that approves can be held down while the settings come back.
#[tokio::test]
async fn the_key_that_answers_an_approval_does_not_change_the_settings_behind_it() {
    let (session, _channel) = new_session(4);
    let (request_tx, mut requests) = mpsc::channel(8);
    let mut session = session.with_worker_request_tx(request_tx);
    session.answer_guard = AnswerGuard::new(Duration::ZERO);
    session.state.open_settings();
    session.state.show_approval_modal(approval_request());
    run_with_keys(&mut session, &[KeyCode::Enter, KeyCode::Enter]).await;
    assert!(session.state.approval_modal.is_none(), "answered");
    assert!(session.state.overlay().is_some());
    assert_eq!(requests.try_recv(), Err(mpsc::error::TryRecvError::Empty));
}

/// The decision on a request whose prompt opens while `keys` wait to be read.
async fn decision_after(settle_time: Duration, keys: &[KeyCode]) -> ApprovalDecision {
    let (mut session, channel) = new_session(4);
    session.answer_guard = AnswerGuard::new(settle_time);
    // A panel behind the prompt makes no difference.
    session.state.open_settings();
    let run_session = async move { run_with_keys(&mut session, keys).await };
    // The request is polled first, so its prompt is in the first frame.
    let (decision, ()) = tokio::join!(
        biased;
        channel.request_approval(approval_request()),
        run_session
    );
    decision.unwrap()
}

#[tokio::test]
async fn keys_typed_before_the_prompt_was_seen_do_not_answer_it() {
    for key in [KeyCode::Char('y'), KeyCode::Char('s'), KeyCode::Enter] {
        let decision = decision_after(Duration::from_secs(3_600), &[key, key]).await;
        assert!(
            matches!(decision, ApprovalDecision::Denied { .. }),
            "{key:?}: {decision:?}"
        );
        let decision = decision_after(Duration::ZERO, &[key]).await;
        assert!(
            !matches!(decision, ApprovalDecision::Denied { .. }),
            "{key:?}: {decision:?}"
        );
    }
}

fn press(code: KeyCode) -> TerminalInputEvent {
    TerminalInputEvent::Key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn repeat(code: KeyCode) -> TerminalInputEvent {
    TerminalInputEvent::Key(KeyEvent::new_with_kind(
        code,
        KeyModifiers::NONE,
        KeyEventKind::Repeat,
    ))
}

const SCREEN: Rect = Rect::new(0, 0, 80, 24);

/// The answer to a prompt that is drawn at 0 ms, if there was one. Each event arrives at its
/// time in milliseconds.
async fn answer_after(
    draft: &str,
    events: &[(u64, TerminalInputEvent)],
) -> Option<ApprovalDecision> {
    let (mut session, channel) = new_session(4);
    session.state.composer.set_text(draft);
    let play = async move {
        session.drain_pending_updates(0);
        assert!(session.state.approval_modal.is_some());
        let start = Instant::now();
        session.frame_drawn(SCREEN, start);
        for (millis, event) in events {
            let now = start + Duration::from_millis(*millis);
            assert!(!session.receive(event.clone(), now).await.unwrap());
        }
        session.state.approval_modal.is_none()
    };
    // The request is polled first, so its prompt is there when the session starts.
    let (decision, is_answered) = tokio::join!(
        biased;
        channel.request_approval(approval_request()),
        play
    );
    is_answered.then(|| decision.unwrap())
}

#[tokio::test]
async fn a_key_right_after_other_input_does_not_answer_a_prompt() {
    let paste = || TerminalInputEvent::Paste("a log".to_owned());
    let key_y = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE);
    let letter = |character| press(KeyCode::Char(character));
    for before in [
        vec![(600, paste())],
        vec![(5_000, paste())],
        vec![(5_000, TerminalInputEvent::PastedKey(key_y))],
        vec![(5_000, TerminalInputEvent::BurstKey(key_y))],
        vec![(5_000, letter('h')), (5_100, letter('i'))],
        vec![(5_000, press(KeyCode::Right))],
        vec![(5_000, press(KeyCode::Tab)), (5_600, letter('j'))],
    ] {
        let last = before.last().unwrap().0;
        for answer in [KeyCode::Enter, KeyCode::Char('y'), KeyCode::Char('s')] {
            let mut events = before.clone();
            events.push((last + 250, press(answer)));
            assert_eq!(answer_after("", &events).await, None, "{events:?}");
        }
        for deliberate in [KeyCode::Enter, KeyCode::Char('y')] {
            let mut events = before.clone();
            events.push((last + 700, press(deliberate)));
            let answer = answer_after("", &events).await;
            assert!(
                matches!(answer, Some(ApprovalDecision::ApprovedOnce { .. })),
                "{events:?}: {answer:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_single_key_after_the_pause_answers_a_prompt() {
    for code in [KeyCode::Enter, KeyCode::Char('y')] {
        let answer = answer_after("", &[(700, press(code))]).await;
        assert!(
            matches!(answer, Some(ApprovalDecision::ApprovedOnce { .. })),
            "{code:?}: {answer:?}"
        );
    }
    for code in [KeyCode::Char('n'), KeyCode::Esc] {
        let answer = answer_after("", &[(700, press(code))]).await;
        assert!(
            matches!(answer, Some(ApprovalDecision::Denied { .. })),
            "{code:?}: {answer:?}"
        );
    }
}

#[tokio::test]
async fn arrows_choose_during_the_wait_and_start_it_again() {
    let chosen = |millis| [(600, press(KeyCode::Up)), (millis, press(KeyCode::Enter))];
    assert_eq!(answer_after("", &chosen(1_299)).await, None);
    let answer = answer_after("", &chosen(1_300)).await;
    assert!(
        matches!(answer, Some(ApprovalDecision::Denied { .. })),
        "{answer:?}"
    );

    let paged = [
        (600, press(KeyCode::PageDown)),
        (1_299, press(KeyCode::Enter)),
    ];
    assert_eq!(answer_after("", &paged).await, None);

    // After the wait nobody has to pause between the arrows and `Enter`.
    let ready = [
        (700, press(KeyCode::Down)),
        (750, repeat(KeyCode::Down)),
        (800, press(KeyCode::Enter)),
    ];
    let answer = answer_after("", &ready).await;
    assert!(
        matches!(answer, Some(ApprovalDecision::Denied { .. })),
        "{answer:?}"
    );
}

#[tokio::test]
async fn with_a_draft_a_letter_does_not_approve() {
    for letter in ['y', 's', 'j', 'k'] {
        let typed = (5_000, press(KeyCode::Char(letter)));
        assert_eq!(
            answer_after("abc", std::slice::from_ref(&typed)).await,
            None
        );
        let too_early = [typed.clone(), (5_100, press(KeyCode::Enter))];
        assert_eq!(answer_after("abc", &too_early).await, None, "{letter}");
        let after_a_pause = [typed, (5_700, press(KeyCode::Enter))];
        let answer = answer_after("abc", &after_a_pause).await;
        assert!(
            matches!(answer, Some(ApprovalDecision::ApprovedOnce { .. })),
            "{letter}: {answer:?}"
        );
    }
    for code in [KeyCode::Char('n'), KeyCode::Esc] {
        let answer = answer_after("abc", &[(700, press(code))]).await;
        assert!(
            matches!(answer, Some(ApprovalDecision::Denied { .. })),
            "{code:?}: {answer:?}"
        );
    }
}

#[tokio::test]
async fn modified_enter_restarts_approval_wait_instead_of_approving() {
    for modifiers in [
        KeyModifiers::SHIFT,
        KeyModifiers::ALT,
        KeyModifiers::CONTROL,
    ] {
        let modified_enter = (
            5_000,
            TerminalInputEvent::Key(KeyEvent::new(KeyCode::Enter, modifiers)),
        );
        assert_eq!(
            answer_after("draft", std::slice::from_ref(&modified_enter)).await,
            None,
            "{modifiers:?}"
        );
        let too_early = [modified_enter.clone(), (5_100, press(KeyCode::Enter))];
        assert_eq!(
            answer_after("draft", &too_early).await,
            None,
            "{modifiers:?}"
        );
        let after_pause = [modified_enter, (5_700, press(KeyCode::Enter))];
        let answer = answer_after("draft", &after_pause).await;
        assert!(
            matches!(answer, Some(ApprovalDecision::ApprovedOnce { .. })),
            "{modifiers:?}: {answer:?}"
        );
    }
}

/// The repeat delay of the system can be longer than the wait. For `Enter`, only the Windows
/// console leads to such a marked repeat.
#[tokio::test]
async fn a_held_key_does_not_answer_the_next_prompt() {
    for code in [KeyCode::Enter, KeyCode::Char('y'), KeyCode::Char('n')] {
        let (mut session, _channel) = new_session(4);
        let start = Instant::now();
        let at = |millis| start + Duration::from_millis(millis);
        session.state.show_approval_modal(approval_request());
        session.frame_drawn(SCREEN, at(0));
        session.receive(press(code), at(700)).await.unwrap();
        assert!(session.state.approval_modal.is_none(), "{code:?}");

        session.state.show_approval_modal(approval_request());
        session.frame_drawn(SCREEN, at(701));
        for millis in [1_700, 1_730, 1_760, 9_000] {
            session.receive(repeat(code), at(millis)).await.unwrap();
            assert!(session.state.approval_modal.is_some(), "{code:?}");
        }
        session.receive(press(code), at(9_699)).await.unwrap();
        assert!(session.state.approval_modal.is_some(), "{code:?}");
        session.receive(press(code), at(10_399)).await.unwrap();
        assert!(session.state.approval_modal.is_none(), "{code:?}");
    }
}

#[tokio::test]
async fn a_held_enter_does_not_change_the_settings_that_it_opened() {
    let (session, _channel) = new_session(4);
    let (request_tx, mut requests) = mpsc::channel(8);
    let mut session = session.with_worker_request_tx(request_tx);
    session.state.apply_settings(SettingsSnapshot {
        rows: vec![SettingRow::editable(SettingKey::ApprovalMode, "default")],
        ..SettingsSnapshot::default()
    });
    session.state.open_settings();
    let start = Instant::now();
    let at = |millis| start + Duration::from_millis(millis);
    session.frame_drawn(SCREEN, start);
    session
        .receive(repeat(KeyCode::Enter), at(1_000))
        .await
        .unwrap();
    assert_eq!(requests.try_recv(), Err(mpsc::error::TryRecvError::Empty));
    session
        .receive(repeat(KeyCode::Right), at(2_000))
        .await
        .unwrap();
    assert!(requests.try_recv().is_ok(), "goes on through the values");
}

/// A terminal without marks for pasted text reports its characters as keys.
#[tokio::test]
async fn keys_that_arrive_in_one_burst_do_not_answer_a_prompt() {
    for text in ["yes", "y\r", "ny", "j\r", "ls\r", "\r\r"] {
        let mut detector = BurstDetector::default();
        let mut burst = Vec::new();
        for character in text.chars() {
            let code = match character {
                '\r' => KeyCode::Enter,
                other => KeyCode::Char(other),
            };
            let key = KeyEvent::new(code, KeyModifiers::NONE);
            detector.push(Event::Key(key), &mut burst);
        }
        detector.finish(&mut burst);
        // The session can be slow, so that some of the keys reach it much later.
        let mut events: Vec<_> = (5_000_u64..).step_by(1_000).zip(burst).collect();
        assert_eq!(answer_after("", &events).await, None, "{text:?}");

        events.push((60_000, press(KeyCode::Enter)));
        let answer = answer_after("", &events).await;
        assert!(
            matches!(answer, Some(ApprovalDecision::ApprovedOnce { .. })),
            "{text:?}: {answer:?}"
        );
    }
}

#[tokio::test]
async fn the_quit_keys_work_during_the_wait() {
    for letter in ['c', 'q'] {
        let (mut session, _channel) = new_session(4);
        session.state.composer.set_text("abc");
        session.state.show_approval_modal(approval_request());
        let start = Instant::now();
        session.frame_drawn(SCREEN, start);
        let paste = TerminalInputEvent::Paste("x".to_owned());
        assert!(!session.receive(paste, start).await.unwrap());
        let quit = KeyEvent::new(KeyCode::Char(letter), KeyModifiers::CONTROL);
        let event = TerminalInputEvent::Key(quit);
        assert!(session.receive(event, start).await.unwrap(), "{letter}");
    }
}

#[tokio::test]
async fn a_prompt_on_a_terminal_without_any_cells_was_not_seen() {
    let (mut session, _channel) = new_session(4);
    session.answer_guard = AnswerGuard::new(Duration::ZERO);
    session.state.show_approval_modal(approval_request());
    let (key_tx, mut key_rx) = mpsc::channel(8);
    for key in [
        KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
    ] {
        key_tx.try_send(Ok(key)).unwrap();
    }
    let mut terminal = Terminal::new(TestBackend::new(0, 0)).unwrap();
    session
        .run_with_key_channel(&mut terminal, &mut key_rx)
        .await
        .unwrap();
    assert!(session.state.approval_modal.is_some());

    // The time starts with the first frame that shows something.
    session.answer_guard = AnswerGuard::new(SETTLE_TIME);
    let start = Instant::now();
    let at = |millis| start + Duration::from_millis(millis);
    let enter = press(KeyCode::Enter);
    session.frame_drawn(Rect::new(0, 0, 80, 0), start);
    session.frame_drawn(SCREEN, at(5_000));
    session.receive(enter.clone(), at(5_100)).await.unwrap();
    assert!(session.state.approval_modal.is_some());
    session.receive(enter, at(5_800)).await.unwrap();
    assert!(session.state.approval_modal.is_none());
}

#[tokio::test]
async fn the_esc_that_closed_a_panel_does_not_cancel_the_turn() {
    let start = Instant::now();
    let at = |millis| start + Duration::from_millis(millis);
    let opened_by: [fn(&mut TuiAppState); 2] = [TuiAppState::open_settings, |state| {
        state.show_approval_modal(approval_request());
    }];
    for open in opened_by {
        let (cancel_tx, cancel_rx) = watch::channel(None);
        let (session, _channel) = new_session(4);
        let mut session = session.with_turn_cancel_tx(cancel_tx);
        session.state.apply_event(&EngineEvent::TurnStarted {
            session_id: SessionId::initial(),
            run_id: RunId::new(3),
            turn_id: TurnId::initial(),
        });
        open(&mut session.state);
        session.frame_drawn(SCREEN, at(0));
        let esc = KeyCode::Esc;
        session.receive(press(esc), at(1_000)).await.unwrap();
        assert_eq!(session.open_question(), None, "closed");
        // The key is held down. Not every terminal marks that.
        let unmarked = (1_660..4_000)
            .step_by(30)
            .map(|millis| (millis, press(esc)));
        for (millis, event) in unmarked.chain([(4_000, repeat(esc))]) {
            session.receive(event, at(millis)).await.unwrap();
            assert_eq!(*cancel_rx.borrow(), None, "{millis} ms");
        }
        session.receive(press(esc), at(4_200)).await.unwrap();
        assert_eq!(*cancel_rx.borrow(), Some(RunId::new(3)));
    }
}

/// The user denies a request and wants to stop the turn too.
#[tokio::test]
async fn repeated_presses_of_esc_cancel_the_turn_after_the_wait() {
    let start = Instant::now();
    let at = |millis| start + Duration::from_millis(millis);
    let (cancel_tx, cancel_rx) = watch::channel(None);
    let (session, _channel) = new_session(4);
    let mut session = session.with_turn_cancel_tx(cancel_tx);
    session.state.apply_event(&EngineEvent::TurnStarted {
        session_id: SessionId::initial(),
        run_id: RunId::new(3),
        turn_id: TurnId::initial(),
    });
    session.state.show_approval_modal(approval_request());
    session.frame_drawn(SCREEN, at(0));
    for (millis, cancelled) in [
        (1_000, None),
        (1_300, None),
        (1_600, None),
        (1_900, Some(RunId::new(3))),
    ] {
        let esc = press(KeyCode::Esc);
        session.receive(esc, at(millis)).await.unwrap();
        assert_eq!(*cancel_rx.borrow(), cancelled, "{millis} ms");
    }
}

#[tokio::test]
async fn the_prompt_stays_open_if_the_answer_could_not_be_passed_on() {
    let (mut session, _channel) = new_session(1);
    let yes = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE);
    session.state.show_approval_modal(approval_request());
    session.handle_key_event(yes).await.unwrap();
    assert!(session.state.approval_modal.is_none());

    // Nobody has taken the first answer yet.
    session.state.show_approval_modal(approval_request());
    session.handle_key_event(yes).await.unwrap();
    assert!(session.state.approval_modal.is_some());
    assert_eq!(session.state.transcript.len(), 1, "a notice");
}

#[tokio::test]
async fn frame_loop_emits_osc8_hyperlinks_for_markdown_links_without_link_hints() {
    use std::sync::Mutex;

    static EMITTED_OSC8: Mutex<Vec<String>> = Mutex::new(Vec::new());

    fn capture_links(
        links: &[crate::render::RenderedHyperlink],
        _theme: &crate::theme::OmsTheme,
        _reduced_colors: bool,
        _restore_cursor: Option<(u16, u16)>,
    ) -> io::Result<()> {
        EMITTED_OSC8
            .lock()
            .map_err(|_| io::Error::other("lock poisoned"))?
            .extend(links.iter().map(|link| link.osc8.clone()));
        Ok(())
    }

    if let Ok(mut guard) = EMITTED_OSC8.lock() {
        guard.clear();
    }

    let (mut session, _channel) = new_session(4);
    session.state.chrome.show_welcome = false;
    session.state.chrome.show_link_hints = false;
    session.terminal_hyperlinks = Some(capture_links);
    session.state.apply_event(&EngineEvent::AssistantTextDelta {
        session_id: SessionId::initial(),
        turn_id: TurnId::initial(),
        delta: "Open [OMS Docs](https://oms.dev/guide)".to_owned(),
    });

    let (input_tx, mut input_rx) = mpsc::channel(4);
    input_tx
        .try_send(Ok(TerminalInputEvent::Key(KeyEvent::new(
            KeyCode::Char('q'),
            KeyModifiers::CONTROL,
        ))))
        .unwrap();
    let mut terminal = Terminal::new(TestBackend::new(80, 12)).unwrap();
    session
        .run_with_input_channel(&mut terminal, &mut input_rx)
        .await
        .unwrap();

    let captured = EMITTED_OSC8.lock().unwrap().clone();
    assert!(
        captured.iter().any(|seq| {
            seq == "\x1b]8;id=oms-link-e0-1;https://oms.dev/guide\x1b\\OMS Docs\x1b]8;;\x1b\\"
        }),
        "expected run_frames to emit OSC 8 sequence, got {captured:?}"
    );
}

#[tokio::test]
async fn frame_loop_emits_distinct_osc8_hyperlink_ids_across_assistant_messages() {
    use std::sync::Mutex;

    static MULTI_EMITTED_OSC8: Mutex<Vec<String>> = Mutex::new(Vec::new());

    fn capture_links(
        links: &[crate::render::RenderedHyperlink],
        _theme: &crate::theme::OmsTheme,
        _reduced_colors: bool,
        _restore_cursor: Option<(u16, u16)>,
    ) -> io::Result<()> {
        MULTI_EMITTED_OSC8
            .lock()
            .map_err(|_| io::Error::other("lock poisoned"))?
            .extend(links.iter().map(|link| link.osc8.clone()));
        Ok(())
    }

    if let Ok(mut guard) = MULTI_EMITTED_OSC8.lock() {
        guard.clear();
    }

    let (mut session, _channel) = new_session(4);
    session.state.chrome.show_welcome = false;
    session.state.chrome.show_link_hints = false;
    session.terminal_hyperlinks = Some(capture_links);
    session.state.apply_event(&EngineEvent::AssistantTextDelta {
        session_id: SessionId::initial(),
        turn_id: TurnId::initial(),
        delta: "First [Docs](https://oms.dev/docs)".to_owned(),
    });
    session.state.apply_event(&EngineEvent::AssistantTextDelta {
        session_id: SessionId::initial(),
        turn_id: TurnId::new(2),
        delta: "Second [Guide](https://oms.dev/guide)".to_owned(),
    });

    let (input_tx, mut input_rx) = mpsc::channel(4);
    input_tx
        .try_send(Ok(TerminalInputEvent::Key(KeyEvent::new(
            KeyCode::Char('q'),
            KeyModifiers::CONTROL,
        ))))
        .unwrap();
    let mut terminal = Terminal::new(TestBackend::new(80, 16)).unwrap();
    session
        .run_with_input_channel(&mut terminal, &mut input_rx)
        .await
        .unwrap();

    let captured = MULTI_EMITTED_OSC8.lock().unwrap().clone();
    assert!(
        captured.iter().any(|seq| {
            seq == "\x1b]8;id=oms-link-e0-1;https://oms.dev/docs\x1b\\Docs\x1b]8;;\x1b\\"
        }),
        "expected first assistant message OSC 8 sequence, got {captured:?}"
    );
    assert!(
        captured.iter().any(|seq| {
            seq == "\x1b]8;id=oms-link-e1-1;https://oms.dev/guide\x1b\\Guide\x1b]8;;\x1b\\"
        }),
        "expected second assistant message OSC 8 sequence with distinct id, got {captured:?}"
    );
}

#[tokio::test]
async fn host_ui_dialog_answer_guard_blocks_premature_enter_pasted_keys_and_bursts() {
    let (session, _channel) = new_session(4);
    let (untrusted_handle, mut host_ui_rx) = UntrustedFrontendUiHandle::new_channel(8);
    let mut session = session.with_untrusted_ui_handle(untrusted_handle);

    // Scenario 1: User was typing "fix the parser" when SelectOption arrives 80ms before Enter.
    session.state.composer.set_text("fix the parser");
    session
        .state
        .apply_event(&EngineEvent::HostUiRequested(HostUiRequest::SelectOption {
            request_id: "ask-guard-1".to_owned(),
            prompt: "Choose target".to_owned(),
            options: vec!["first".to_owned(), "second".to_owned()],
        }));

    let start = Instant::now();
    let at = |millis| start + Duration::from_millis(millis);
    session.frame_drawn(SCREEN, at(0));

    // Enter 80ms after frame draw MUST NOT answer the dialog!
    session
        .receive(press(KeyCode::Enter), at(80))
        .await
        .unwrap();
    assert!(session.state.dock.pending_host_ui.is_some());
    assert_eq!(host_ui_rx.try_recv(), Err(mpsc::error::TryRecvError::Empty));
    assert_eq!(session.state.composer.text(), "fix the parser");

    // Unrelated typing restarts settle timer so Enter 100ms later is also ignored.
    session
        .receive(press(KeyCode::Char('x')), at(2_000))
        .await
        .unwrap();
    session
        .receive(press(KeyCode::Enter), at(2_100))
        .await
        .unwrap();
    assert!(session.state.dock.pending_host_ui.is_some());
    assert_eq!(host_ui_rx.try_recv(), Err(mpsc::error::TryRecvError::Empty));

    // PastedKey and BurstKey NEVER answer a visible HostUiRequest dialog even after settle time!
    let raw_enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    session
        .receive(TerminalInputEvent::PastedKey(raw_enter), at(5_000))
        .await
        .unwrap();
    session
        .receive(TerminalInputEvent::BurstKey(raw_enter), at(6_000))
        .await
        .unwrap();
    session
        .receive(repeat(KeyCode::Enter), at(7_000))
        .await
        .unwrap();
    assert!(session.state.dock.pending_host_ui.is_some());
    assert_eq!(host_ui_rx.try_recv(), Err(mpsc::error::TryRecvError::Empty));

    // Also verified via direct handle_input_event for PastedKey / BurstKey.
    session
        .handle_input_event(TerminalInputEvent::PastedKey(raw_enter))
        .await
        .unwrap();
    session
        .handle_input_event(TerminalInputEvent::BurstKey(raw_enter))
        .await
        .unwrap();
    assert!(session.state.dock.pending_host_ui.is_some());

    // After a deliberate pause, Down + Enter answers cleanly with OptionSelected(1).
    session
        .receive(press(KeyCode::Down), at(8_000))
        .await
        .unwrap();
    session
        .receive(press(KeyCode::Enter), at(8_050))
        .await
        .unwrap();
    assert!(session.state.dock.pending_host_ui.is_none());
    assert_eq!(
        host_ui_rx.try_recv().ok(),
        Some(HostUiResponse::OptionSelected {
            request_id: "ask-guard-1".to_owned(),
            index: 1,
        })
    );

    // Scenario 2: PromptInput ignores premature Enter and PastedKey(Enter), then allows normal
    // typing + Enter once settled.
    session
        .state
        .apply_event(&EngineEvent::HostUiRequested(HostUiRequest::PromptInput {
            request_id: "ask-guard-2".to_owned(),
            prompt: "Enter version".to_owned(),
            placeholder: None,
        }));
    session.frame_drawn(SCREEN, at(9_000));
    session
        .receive(press(KeyCode::Enter), at(9_080))
        .await
        .unwrap();
    session
        .receive(TerminalInputEvent::PastedKey(raw_enter), at(10_500))
        .await
        .unwrap();
    assert!(session.state.dock.pending_host_ui.is_some());

    // After pause (11_300 >= 10_500 + 700), typing "v2" and hitting Enter submits immediately.
    session
        .receive(press(KeyCode::Char('v')), at(11_300))
        .await
        .unwrap();
    session
        .receive(press(KeyCode::Char('2')), at(11_330))
        .await
        .unwrap();
    session
        .receive(press(KeyCode::Enter), at(11_360))
        .await
        .unwrap();
    assert!(session.state.dock.pending_host_ui.is_none());
    assert_eq!(
        host_ui_rx.try_recv().ok(),
        Some(HostUiResponse::InputProvided {
            request_id: "ask-guard-2".to_owned(),
            value: "v2".to_owned(),
        })
    );
}

#[tokio::test]
async fn prompt_input_accepts_early_typing_and_burst_keys_while_still_guarding_enter() {
    let (session, _channel) = new_session(4);
    let (untrusted_handle, mut host_ui_rx) = UntrustedFrontendUiHandle::new_channel(8);
    let mut session = session.with_untrusted_ui_handle(untrusted_handle);

    // Scenario 1: Typing "v2.0.1" starting 300ms after PromptInput opens (120ms between keys)
    // must populate the input field immediately while still guarding premature Enter.
    session
        .state
        .apply_event(&EngineEvent::HostUiRequested(HostUiRequest::PromptInput {
            request_id: "prompt-early-1".to_owned(),
            prompt: "Release tag".to_owned(),
            placeholder: Some("v0.1.0".to_owned()),
        }));
    let start = Instant::now();
    let at = |millis| start + Duration::from_millis(millis);
    session.frame_drawn(SCREEN, at(0));

    let mut ts = 300u64;
    for ch in "v2.0.1".chars() {
        session
            .receive(press(KeyCode::Char(ch)), at(ts))
            .await
            .unwrap();
        ts += 120;
    }
    assert_eq!(session.state.host_ui_dialog.input_text(), "v2.0.1");

    // Enter immediately after early typing is still held back until the settle pause elapses.
    session
        .receive(press(KeyCode::Enter), at(ts))
        .await
        .unwrap();
    assert!(session.state.dock.pending_host_ui.is_some());
    assert_eq!(host_ui_rx.try_recv(), Err(mpsc::error::TryRecvError::Empty));

    // After the settle pause, Enter submits the typed value intact.
    session
        .receive(press(KeyCode::Enter), at(ts + 700))
        .await
        .unwrap();
    assert!(session.state.dock.pending_host_ui.is_none());
    assert_eq!(
        host_ui_rx.try_recv().ok(),
        Some(HostUiResponse::InputProvided {
            request_id: "prompt-early-1".to_owned(),
            value: "v2.0.1".to_owned(),
        })
    );

    // Scenario 2: Slow-connection / PTY burst ("json" in one write -> BurstKey for j, s, n)
    // into a dialog open >1s must insert every letter and let a following Enter submit "json".
    session
        .state
        .apply_event(&EngineEvent::HostUiRequested(HostUiRequest::PromptInput {
            request_id: "prompt-burst-2".to_owned(),
            prompt: "Output format".to_owned(),
            placeholder: None,
        }));
    let start2 = Instant::now();
    let at2 = |millis| start2 + Duration::from_millis(millis);
    session.frame_drawn(SCREEN, at2(0));

    let mut detector = BurstDetector::default();
    let mut burst_events = Vec::new();
    for ch in "json".chars() {
        detector.push(
            Event::Key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE)),
            &mut burst_events,
        );
    }
    detector.finish(&mut burst_events);
    assert!(
        burst_events
            .iter()
            .any(|ev| matches!(ev, TerminalInputEvent::BurstKey(_))),
        "expected BurstDetector to emit BurstKey events for `json`: {burst_events:?}"
    );
    for event in burst_events {
        session.receive(event, at2(1_500)).await.unwrap();
    }
    assert_eq!(session.state.host_ui_dialog.input_text(), "json");

    // BurstKey(Enter) from an unmarked paste MUST still be blocked!
    session
        .receive(
            TerminalInputEvent::BurstKey(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            at2(1_510),
        )
        .await
        .unwrap();
    assert!(session.state.dock.pending_host_ui.is_some());
    assert_eq!(host_ui_rx.try_recv(), Err(mpsc::error::TryRecvError::Empty));

    // Deliberate Key(Enter) after settle submits "json".
    session
        .receive(press(KeyCode::Enter), at2(2_300))
        .await
        .unwrap();
    assert_eq!(
        host_ui_rx.try_recv().ok(),
        Some(HostUiResponse::InputProvided {
            request_id: "prompt-burst-2".to_owned(),
            value: "json".to_owned(),
        })
    );
}

#[test]
fn inline_viewport_preserves_primary_scrollback_while_fullscreen_clears_buffer() {
    use ratatui::{Viewport, backend::Backend};

    use super::guard::{create_terminal_for_viewport, terminal_options_for_viewport};
    use crate::terminal_caps::ViewportMode;

    assert_eq!(
        terminal_options_for_viewport(ViewportMode::Fullscreen, 40).viewport,
        Viewport::Fullscreen
    );
    assert_eq!(
        terminal_options_for_viewport(ViewportMode::Inline, 40).viewport,
        Viewport::Inline(20)
    );
    assert_eq!(
        terminal_options_for_viewport(ViewportMode::Inline, 6).viewport,
        Viewport::Inline(6)
    );

    // Pre-populate primary scrollback rows above the cursor before entering Inline mode.
    let write_line = |backend: &mut TestBackend, row: u16, text: &str| {
        let cells: Vec<(u16, u16, ratatui::buffer::Cell)> = text
            .chars()
            .enumerate()
            .map(|(col, ch)| {
                let mut cell = ratatui::buffer::Cell::default();
                cell.set_char(ch);
                (u16::try_from(col).unwrap(), row, cell)
            })
            .collect();
        backend
            .draw(
                cells
                    .iter()
                    .map(|(col, row_idx, cell)| (*col, *row_idx, cell)),
            )
            .unwrap();
    };

    let mut inline_backend = TestBackend::new(40, 24);
    write_line(&mut inline_backend, 0, "PRIOR_SHELL_SCROLLBACK_LINE");
    inline_backend
        .set_cursor_position(ratatui::layout::Position::new(0, 4))
        .unwrap();
    let inline_terminal =
        create_terminal_for_viewport(inline_backend, ViewportMode::Inline, 24).unwrap();
    let inline_buf = crate::render::buffer_to_string(inline_terminal.backend().buffer());
    assert!(
        inline_buf.contains("PRIOR_SHELL_SCROLLBACK_LINE"),
        "inline viewport must preserve primary scrollback above cursor:\n{inline_buf}"
    );

    // Fullscreen mode clears the alternate screen buffer on startup.
    let mut full_backend = TestBackend::new(40, 24);
    write_line(&mut full_backend, 0, "OLD_ALT_SCREEN_CONTENT");
    let full_terminal =
        create_terminal_for_viewport(full_backend, ViewportMode::Fullscreen, 24).unwrap();
    let full_buf = crate::render::buffer_to_string(full_terminal.backend().buffer());
    assert!(
        !full_buf.contains("OLD_ALT_SCREEN_CONTENT"),
        "fullscreen viewport must start with a clean screen:\n{full_buf}"
    );
}

#[tokio::test]
async fn btw_and_setup_wizard_actions_are_blocked_from_pasted_and_unsettled_keys() {
    use super::overlay_keys::{PanelEffect, effect_on_overlay};
    use crate::overlay::SetupWizardScene;

    let (mut session, _channel) = new_session(8);
    let (worker_tx, mut worker_rx) = mpsc::channel(8);
    let (clip_tx, mut clip_rx) = mpsc::channel(8);
    session = session
        .with_worker_request_tx(worker_tx)
        .with_clipboard_tx(clip_tx);

    // 1. `/btw` overlay: action keys (`c`, `i`, `Alt+I`, `b`) classify as `Act` and are blocked
    //    both as `PastedKey` and before the panel has settled in `answer_guard`.
    session.state.open_btw_panel("What is R16?");
    session
        .state
        .append_btw_delta("Physical approval isolation.");
    session.state.finish_btw_panel();

    let copy_key = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE);
    let inject_plain = KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE);
    let inject_alt = KeyEvent::new(KeyCode::Char('i'), KeyModifiers::ALT);
    let branch_key = KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE);
    for action_key in [copy_key, inject_plain, inject_alt, branch_key] {
        assert_eq!(
            effect_on_overlay(&session.state, action_key),
            PanelEffect::Act,
            "{action_key:?}"
        );
        session
            .handle_input_event(TerminalInputEvent::PastedKey(action_key))
            .await
            .unwrap();
    }
    assert!(clip_rx.try_recv().is_err(), "pasted `c` must not copy");
    assert!(
        worker_rx.try_recv().is_err(),
        "pasted inject/branch must not fire"
    );
    assert!(matches!(session.state.overlay(), Some(Overlay::Btw(_))));

    // Unsettled typed `b` / `Alt+I` right after opening is also suppressed by `answer_guard`.
    let opened_at = Instant::now();
    session.frame_drawn(Rect::new(0, 0, 80, 24), opened_at);
    session
        .receive(TerminalInputEvent::Key(branch_key), opened_at)
        .await
        .unwrap();
    session
        .receive(TerminalInputEvent::Key(inject_alt), opened_at)
        .await
        .unwrap();
    assert!(worker_rx.try_recv().is_err());
    assert!(matches!(session.state.overlay(), Some(Overlay::Btw(_))));

    // Scrolling with `Down` counts as `Look` and settles the guard so `Alt+I` then works.
    assert_eq!(
        effect_on_overlay(
            &session.state,
            KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)
        ),
        PanelEffect::Look
    );
    session
        .receive(
            TerminalInputEvent::Key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)),
            opened_at,
        )
        .await
        .unwrap();
    session
        .receive(TerminalInputEvent::Key(inject_alt), opened_at)
        .await
        .unwrap();
    assert!(matches!(
        worker_rx.try_recv().ok(),
        Some(WorkerRequest::Action(TuiAction::BtwInject { .. }))
    ));

    // 2. `SetupWizard` overlay: `Left`/`Right`/`Space`/`Backspace`/`Enter` classify as `Act`
    //    and are blocked from `PastedKey` and unsettled presses.
    session.state.open_setup_wizard();
    // Advance once directly so we are on Scene 2 (`ProviderAuth`) where `Right`/`Space`/`Backspace` mutate.
    if let Some(Overlay::SetupWizard(wizard)) = session.state.overlay_mut() {
        wizard.next_scene();
        assert_eq!(wizard.scene(), SetupWizardScene::ProviderAuth);
    }
    let right_key = KeyEvent::new(KeyCode::Right, KeyModifiers::NONE);
    let left_key = KeyEvent::new(KeyCode::Left, KeyModifiers::NONE);
    let space_key = KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE);
    let bs_key = KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE);
    for edit_key in [left_key, right_key, space_key, bs_key] {
        assert_eq!(
            effect_on_overlay(&session.state, edit_key),
            PanelEffect::Act,
            "{edit_key:?}"
        );
        session
            .handle_input_event(TerminalInputEvent::PastedKey(edit_key))
            .await
            .unwrap();
    }
    if let Some(Overlay::SetupWizard(wizard)) = session.state.overlay() {
        assert_eq!(wizard.scene(), SetupWizardScene::ProviderAuth);
        assert_eq!(wizard.selected_provider(), "anthropic");
    } else {
        panic!("expected SetupWizard to remain open and unchanged");
    }

    let wizard_opened_at = Instant::now();
    session.frame_drawn(Rect::new(0, 0, 80, 24), wizard_opened_at);
    session
        .receive(TerminalInputEvent::Key(right_key), wizard_opened_at)
        .await
        .unwrap();
    session
        .receive(TerminalInputEvent::Key(bs_key), wizard_opened_at)
        .await
        .unwrap();
    if let Some(Overlay::SetupWizard(wizard)) = session.state.overlay() {
        assert_eq!(wizard.scene(), SetupWizardScene::ProviderAuth);
        assert_eq!(wizard.selected_provider(), "anthropic");
    } else {
        panic!("unsettled SetupWizard keys must not mutate scene or provider");
    }
}

fn session_entry(id: u64) -> SessionEntry {
    SessionEntry {
        session_id: SessionId::new(id),
        branch_id: BranchId::initial(),
        title: Some(format!("Session {id}")),
        first_message: None,
        last_message: None,
        turn_count: 1,
        updated_at_ms: 0,
        is_current: false,
        is_elsewhere: false,
    }
}

/// What a terminal without marks for pasted text reports if `codes` arrive together.
fn burst_of(codes: impl IntoIterator<Item = KeyCode>) -> Vec<TerminalInputEvent> {
    let mut detector = BurstDetector::default();
    let mut burst = Vec::new();
    for code in codes {
        let key = KeyEvent::new(code, KeyModifiers::NONE);
        detector.push(Event::Key(key), &mut burst);
    }
    detector.finish(&mut burst);
    burst
}

fn pending_delete(session: &InteractiveTuiSession) -> Option<SessionId> {
    match session.state.overlay() {
        Some(Overlay::Sessions(picker)) => picker.pending_delete(),
        _ => None,
    }
}

#[tokio::test]
async fn only_a_key_after_the_question_was_seen_deletes_a_session() {
    let (session, _channel) = new_session(4);
    let (request_tx, mut requests) = mpsc::channel(8);
    let mut session = session.with_worker_request_tx(request_tx);
    session.state.open_session_picker(false);
    session
        .state
        .fill_session_picker(vec![session_entry(10), session_entry(20)], false);
    let start = Instant::now();
    let at = |millis| start + Duration::from_millis(millis);
    let letter_y = KeyCode::Char('y');
    let session_id = SessionId::new(20);

    // The arrow shows that the list was seen, but not the question that `Delete` asks.
    session.frame_drawn(SCREEN, at(0));
    for (millis, code) in [
        (10, KeyCode::Down),
        (20, KeyCode::Delete),
        (30, KeyCode::Enter),
    ] {
        session.receive(press(code), at(millis)).await.unwrap();
    }
    assert_eq!(pending_delete(&session), Some(session_id), "not drawn yet");

    session.frame_drawn(SCREEN, at(40));
    session.receive(press(letter_y), at(100)).await.unwrap();
    assert_eq!(pending_delete(&session), Some(session_id), "too early");
    for event in burst_of([letter_y, KeyCode::Enter]) {
        session.receive(event, at(5_000)).await.unwrap();
    }
    session.receive(press(letter_y), at(5_100)).await.unwrap();
    assert_eq!(pending_delete(&session), Some(session_id), "pasted");
    assert_eq!(requests.try_recv(), Err(mpsc::error::TryRecvError::Empty));

    session.receive(press(letter_y), at(5_800)).await.unwrap();
    let action = TuiAction::DeleteSession { session_id };
    assert_eq!(requests.try_recv(), Ok(WorkerRequest::Action(action)));
}

#[tokio::test]
async fn the_answer_to_a_question_that_is_gone_does_not_resume_a_session() {
    let (session, _channel) = new_session(4);
    let (request_tx, mut requests) = mpsc::channel(8);
    let mut session = session.with_worker_request_tx(request_tx);
    session.state.open_session_picker(false);
    session
        .state
        .fill_session_picker(vec![session_entry(10), session_entry(20)], false);
    let start = Instant::now();
    let at = |millis| start + Duration::from_millis(millis);
    session.frame_drawn(SCREEN, at(0));
    session
        .receive(press(KeyCode::Delete), at(1_000))
        .await
        .unwrap();
    session.frame_drawn(SCREEN, at(1_010));

    // Somebody else has deleted the session meanwhile.
    session
        .state
        .fill_session_picker(vec![session_entry(20)], false);
    session
        .receive(press(KeyCode::Enter), at(3_000))
        .await
        .unwrap();
    assert_eq!(requests.try_recv(), Err(mpsc::error::TryRecvError::Empty));
    assert!(session.state.overlay().is_some());
}

#[tokio::test]
async fn keys_that_come_with_a_pasted_secret_do_not_insert_it() {
    let secret = "sk-ant-api03-SECRETTOKENVALUE9876543210abcdef";
    let [down, enter] = [KeyCode::Down, KeyCode::Enter];
    let start = Instant::now();
    let at = |millis| start + Duration::from_millis(millis);

    for too_early in [
        [KeyCode::Tab, enter],
        [KeyCode::PageDown, enter],
        [down, enter],
    ] {
        let (mut session, _channel) = new_session(4);
        session.handle_paste(secret);
        session.frame_drawn(SCREEN, at(0));
        for (millis, code) in [100, 200].into_iter().zip(too_early) {
            session.receive(press(code), at(millis)).await.unwrap();
        }
        assert!(session.state.overlay().is_some(), "{too_early:?}");
        assert_eq!(session.state.composer.text(), "");
    }

    let (mut session, _channel) = new_session(4);
    session.handle_paste(secret);
    session.frame_drawn(SCREEN, at(0));
    for event in burst_of([down, down, enter]) {
        session.receive(event, at(5_000)).await.unwrap();
    }
    let Some(Overlay::SecretPaste(prompt)) = session.state.overlay() else {
        panic!("a burst has answered");
    };
    assert_eq!(prompt.selected_choice(), SecretPasteChoice::InsertRaw);
    session.receive(press(enter), at(5_100)).await.unwrap();
    assert!(session.state.overlay().is_some(), "right after the burst");

    session.receive(press(enter), at(5_800)).await.unwrap();
    assert!(session.state.overlay().is_none());
    assert_eq!(session.state.composer.text(), secret);
}

#[tokio::test]
async fn a_space_in_a_burst_does_not_dismiss_a_notification() {
    let (session, _channel) = new_session(4);
    let (handle, mut responses) = UntrustedFrontendUiHandle::new_channel(8);
    let mut session = session.with_untrusted_ui_handle(handle);
    let request_id = "notify-1".to_owned();
    session
        .state
        .apply_event(&EngineEvent::HostUiRequested(HostUiRequest::Notify {
            request_id: request_id.clone(),
            title: "Build".to_owned(),
            body: "It has failed.".to_owned(),
        }));
    let start = Instant::now();
    let at = |millis| start + Duration::from_millis(millis);
    session.frame_drawn(SCREEN, start);

    // The session can be slow, so that some of the keys reach it much later.
    let pasted = burst_of(" hello world".chars().map(KeyCode::Char));
    for (millis, event) in (5_000_u64..).step_by(1_000).zip(pasted) {
        session.receive(event, at(millis)).await.unwrap();
    }
    assert_eq!(responses.try_recv(), Err(mpsc::error::TryRecvError::Empty));

    for event in burst_of([KeyCode::Char(' ')]) {
        session.receive(event, at(60_000)).await.unwrap();
    }
    let acknowledged = HostUiResponse::Acknowledged { request_id };
    assert_eq!(responses.try_recv(), Ok(acknowledged));
}

#[tokio::test]
async fn a_session_that_does_not_get_the_terminal_gives_up_the_editor() {
    let (session, _channel) = new_session(4);
    let (request_tx, mut requests) = mpsc::channel(8);
    let mut session = session.with_worker_request_tx(request_tx);
    // The editor has just ended.
    let is_editing = session.external_editor_active_flag();
    is_editing.store(true, Ordering::SeqCst);

    let result = session
        .run_terminal_from(|_| Err(io::Error::other("no terminal")))
        .await;
    assert!(matches!(result, Err(InteractiveSessionError::Io(_))));
    assert!(!is_editing.load(Ordering::SeqCst));

    // Without a terminal of its own, the session leaves the editor to the host.
    let ctrl_g = KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL);
    session.handle_key_event(ctrl_g).await.unwrap();
    assert!(matches!(
        requests.try_recv(),
        Ok(WorkerRequest::Action(TuiAction::OpenExternalEditor { .. }))
    ));
}

#[tokio::test]
async fn ctrl_c_keeps_a_draft_that_is_behind_a_panel_or_a_dialog() {
    let (session, _channel) = new_session(4);
    let (handle, mut responses) = UntrustedFrontendUiHandle::new_channel(8);
    let mut session = session.with_untrusted_ui_handle(handle);
    let ctrl_c = TerminalInputEvent::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    let start = Instant::now();
    let at = |millis| start + Duration::from_millis(millis);

    session.state.composer.set_text("abc");
    session.state.open_settings();
    session.frame_drawn(SCREEN, at(0));
    assert!(!session.receive(ctrl_c.clone(), at(100)).await.unwrap());
    assert!(session.state.overlay().is_none());
    assert_eq!(session.state.composer.text(), "abc");

    let request_id = "notify-1".to_owned();
    session
        .state
        .apply_event(&EngineEvent::HostUiRequested(HostUiRequest::Notify {
            request_id: request_id.clone(),
            title: "Build".to_owned(),
            body: "It has failed.".to_owned(),
        }));
    session.frame_drawn(SCREEN, at(1_000));
    // It was for the draft, because nobody has read the dialog yet.
    assert!(!session.receive(ctrl_c.clone(), at(1_100)).await.unwrap());
    assert_eq!(responses.try_recv(), Err(mpsc::error::TryRecvError::Empty));
    assert!(!session.receive(ctrl_c.clone(), at(1_800)).await.unwrap());
    let dismissed = HostUiResponse::Dismissed { request_id };
    assert_eq!(responses.try_recv(), Ok(dismissed));
    assert_eq!(session.state.composer.text(), "abc");

    assert!(!session.receive(ctrl_c.clone(), at(1_900)).await.unwrap());
    assert_eq!(session.state.composer.text(), "");
    assert!(session.receive(ctrl_c, at(2_000)).await.unwrap());
}

#[tokio::test]
async fn a_paste_goes_into_the_label_that_is_being_edited() {
    let (mut session, _channel) = new_session(4);
    session.state.set_tree_nodes(vec![TreeNodeEntry {
        entry_id: 1,
        parent_entry_id: None,
        branch_id: BranchId::initial(),
        depth: 0,
        role: TreeNodeRole::User,
        summary: "fix the parser".to_owned(),
        label: None,
        is_current: true,
        timestamp_ms: 0,
    }]);
    session.state.open_tree_overlay(TreeFilter::All);
    let ctrl_l = KeyEvent::new(KeyCode::Char('l'), KeyModifiers::CONTROL);
    session.handle_key_event(ctrl_l).await.unwrap();
    session.handle_paste("good\nstate");
    let Some(Overlay::Tree(tree)) = session.state.overlay() else {
        panic!("the tree is open");
    };
    assert_eq!(tree.editing_label(), Some("good state"));
    assert_eq!(tree.filter().text(), "");
}

#[tokio::test]
async fn a_session_is_pinned_only_by_a_key_after_the_list_was_seen() {
    let (session, _channel) = new_session(4);
    let (request_tx, mut requests) = mpsc::channel(8);
    let mut session = session.with_worker_request_tx(request_tx);
    session.state.open_session_picker(false);
    session
        .state
        .fill_session_picker(vec![session_entry(10)], false);
    let start = Instant::now();
    let at = |millis| start + Duration::from_millis(millis);
    let pin = KeyCode::F(2);
    session.frame_drawn(SCREEN, at(0));
    session.receive(press(pin), at(100)).await.unwrap();
    session.receive(repeat(pin), at(1_000)).await.unwrap();
    assert_eq!(requests.try_recv(), Err(mpsc::error::TryRecvError::Empty));
    session.receive(press(pin), at(1_100)).await.unwrap();
    assert!(requests.try_recv().is_ok());
}

#[tokio::test]
async fn a_dialog_behind_a_panel_takes_no_letters_from_it() {
    let (mut session, _channel) = new_session(4);
    session
        .state
        .apply_event(&EngineEvent::HostUiRequested(HostUiRequest::SelectOption {
            request_id: "ask-1".to_owned(),
            prompt: "Which one?".to_owned(),
            options: vec!["first".to_owned()],
        }));
    session.state.open_settings();
    for event in burst_of("json".chars().map(KeyCode::Char)) {
        session.handle_input_event(event).await.unwrap();
    }
    let Some(Overlay::Settings(panel)) = session.state.overlay() else {
        panic!("the settings are open");
    };
    assert_eq!(panel.filter().text(), "json");
}

#[tokio::test]
async fn the_esc_that_closed_a_panel_does_not_open_the_rewind_list() {
    let (session, _channel) = new_session(4);
    let (request_tx, _requests) = mpsc::channel(64);
    let mut session = session.with_worker_request_tx(request_tx);
    session.state.open_settings();
    let start = Instant::now();
    let at = |millis| start + Duration::from_millis(millis);
    let esc = KeyCode::Esc;
    session.frame_drawn(SCREEN, at(0));
    session.receive(press(esc), at(1_000)).await.unwrap();
    let unmarked = (1_660..4_000)
        .step_by(30)
        .map(|millis| (millis, press(esc)));
    for (millis, event) in unmarked.chain([(4_000, repeat(esc)), (4_030, repeat(esc))]) {
        session.receive(event, at(millis)).await.unwrap();
        assert!(session.state.overlay().is_none(), "{millis} ms");
    }

    for millis in [5_000, 5_200] {
        session.receive(press(esc), at(millis)).await.unwrap();
    }
    assert!(matches!(session.state.overlay(), Some(Overlay::Rewind(_))));
}
