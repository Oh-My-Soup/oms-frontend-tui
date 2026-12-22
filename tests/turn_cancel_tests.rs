//! `Esc` cancels the running turn, and keeps its meaning everywhere else.

#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, reason = "test code")]

use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use oms_contracts::{
    ApprovalRequest, ApprovalSeverity, ArtifactDigest, AuthorizationBinding, BranchId,
    CapabilityEpoch, ContentDigest, EngineEvent, LeaseEpoch, LogicalCallId, PolicyEpoch,
    ProviderFinishReason, ResourceHandleId, RunId, SessionId, SpeculationClass, TurnId,
};
use oms_frontend_tui::{
    InteractiveRuntimeUpdate, InteractiveTuiSession, NoticeLevel, TranscriptEntry,
    TrustedTuiApprovalChannel, UiChromeConfig, buffer_to_string, render_oh_my_soup_to_test_buffer,
};
use tokio::sync::{mpsc, watch};

const HINT: &str = "esc to cancel";

/// The approval channel must live as long as the session.
fn new_session() -> (InteractiveTuiSession, TrustedTuiApprovalChannel) {
    let (channel, driver, _untrusted) =
        TrustedTuiApprovalChannel::new_isolated(4, Duration::from_secs(1));
    let (_update_tx, update_rx) = mpsc::channel::<InteractiveRuntimeUpdate>(4);
    let (prompt_tx, _prompt_rx) = mpsc::channel(4);
    let chrome = UiChromeConfig {
        show_welcome: false,
        ..UiChromeConfig::default()
    };
    (
        InteractiveTuiSession::new(chrome, driver, update_rx, prompt_tx),
        channel,
    )
}

fn start_turn(session: &mut InteractiveTuiSession, run: u64) {
    session.state.apply_event(&EngineEvent::TurnStarted {
        session_id: SessionId::initial(),
        run_id: RunId::new(run),
        turn_id: TurnId::initial(),
    });
}

async fn press_esc(session: &mut InteractiveTuiSession) {
    let quit = session
        .handle_key_event(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
        .await
        .unwrap();
    assert!(!quit, "Esc must not end the session");
}

fn screen(session: &InteractiveTuiSession) -> String {
    buffer_to_string(&render_oh_my_soup_to_test_buffer(&session.state, 100, 24))
}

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

#[tokio::test]
async fn esc_asks_to_cancel_the_running_turn_only() {
    let (cancel_tx, mut cancel_rx) = watch::channel(None);
    let (session, _channel) = new_session();
    let mut session = session.with_turn_cancel_tx(cancel_tx);

    press_esc(&mut session).await;
    assert!(!cancel_rx.has_changed().unwrap(), "no turn is running");

    start_turn(&mut session, 3);
    assert!(screen(&session).contains(HINT), "{}", screen(&session));
    press_esc(&mut session).await;
    assert_eq!(*cancel_rx.borrow_and_update(), Some(RunId::new(3)));
    assert_eq!(session.state.dock.status_label, "Cancelling");

    session.state.apply_event(&EngineEvent::TurnCompleted {
        session_id: SessionId::initial(),
        run_id: RunId::new(3),
        turn_id: TurnId::initial(),
        finish_reason: ProviderFinishReason::Stop,
    });
    press_esc(&mut session).await;
    assert!(!cancel_rx.has_changed().unwrap(), "the turn has ended");
}

#[tokio::test]
async fn esc_keeps_its_meaning_with_a_draft_and_in_an_approval_prompt() {
    let (cancel_tx, cancel_rx) = watch::channel(None);
    let (session, _channel) = new_session();
    let mut session = session.with_turn_cancel_tx(cancel_tx);
    start_turn(&mut session, 3);

    session.state.composer.set_text("next question");
    assert!(!screen(&session).contains(HINT));
    press_esc(&mut session).await;
    assert_eq!(session.state.composer.text(), "next question");

    session.state.composer.set_text("/mo");
    assert!(session.state.composer.is_slash_popup_open());
    press_esc(&mut session).await;
    assert!(!session.state.composer.is_slash_popup_open());

    session.state.composer.clear();
    session.state.show_approval_modal(approval_request());
    press_esc(&mut session).await;
    assert!(session.state.approval_modal.is_none(), "Esc denies");

    assert!(!cancel_rx.has_changed().unwrap());
}

#[tokio::test]
async fn esc_and_its_hint_need_a_listener() {
    let (mut session, _channel) = new_session();
    start_turn(&mut session, 3);
    assert!(!screen(&session).contains(HINT));
    press_esc(&mut session).await;
    assert_ne!(session.state.dock.status_label, "Cancelling");
}

#[tokio::test]
async fn a_cancelled_turn_is_not_shown_as_an_error() {
    let (mut session, _channel) = new_session();
    start_turn(&mut session, 3);
    session.state.apply_event(&EngineEvent::TurnFailed {
        session_id: SessionId::initial(),
        run_id: RunId::new(3),
        turn_id: TurnId::initial(),
        code: "CANCELLED".to_owned(),
        message: "turn cancelled".to_owned(),
    });
    assert_eq!(session.state.dock.status_label, "Cancelled");
    assert!(matches!(
        session.state.transcript.last(),
        Some(TranscriptEntry::Notice {
            level: NoticeLevel::Warning,
            ..
        })
    ));
}
