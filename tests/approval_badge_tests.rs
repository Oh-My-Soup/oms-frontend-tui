//! The approval mode in the status bar: nobody overlooks YOLO.

use oms_contracts::{
    ApprovalRequest, ApprovalSeverity, ArtifactDigest, AuthorizationBinding, BranchId,
    CapabilityEpoch, ContentDigest, LeaseEpoch, LogicalCallId, PolicyEpoch, SessionId,
    SpeculationClass,
};
use oms_frontend_tui::{
    ApprovalIndicator, ComposerShapeId, SettingsSnapshot, TuiAppState, buffer_to_string,
    render_oh_my_soup_to_test_buffer,
};
use ratatui::style::Color;

fn screen(state: &TuiAppState, width: u16, height: u16) -> String {
    buffer_to_string(&render_oh_my_soup_to_test_buffer(state, width, height))
}

fn state() -> TuiAppState {
    let mut state = TuiAppState::oh_my_soup();
    state.chrome.show_welcome = false;
    state
}

#[test]
fn an_approval_mode_that_is_not_the_default_is_visible_in_every_shape_and_width() {
    for (approval, label) in [
        (ApprovalIndicator::AskAll, "ASK-ALL"),
        (ApprovalIndicator::Yolo, "YOLO"),
        (ApprovalIndicator::AutoApprove, "AUTO-APPROVE"),
    ] {
        for shape in ComposerShapeId::ALL {
            let mut state = state();
            state.chrome.composer_shape = shape;
            state.chrome.model_label = "a-model-with-a-very-long-name".repeat(3);
            assert!(!screen(&state, 80, 12).contains(label), "{shape:?}");
            // The runtime reports the mode with the other settings.
            state.apply_settings(SettingsSnapshot {
                approval,
                ..SettingsSnapshot::default()
            });
            for width in [32, 40, 80, 160] {
                let snap = screen(&state, width, 12);
                assert!(snap.contains(label), "{shape:?} at {width}:\n{snap}");
            }
        }
    }
}

#[test]
fn the_badge_of_unattended_modes_is_red_also_during_a_turn_and_an_approval() {
    let mut state = state();
    state.chrome.approval = ApprovalIndicator::Yolo;
    state.chrome.turn_started_at_ms = Some(0);
    state.show_approval_modal(ApprovalRequest {
        approval_id: "approval-1".to_owned(),
        severity: ApprovalSeverity::High,
        summary: "path: secrets".to_owned(),
        requested_capabilities: Vec::new(),
        binding: AuthorizationBinding {
            module_digest: ArtifactDigest::sha256_of(b"module"),
            tool_id: "write_file".to_owned(),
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
    });
    let buffer = render_oh_my_soup_to_test_buffer(&state, 80, 24);
    let error: Color = state.chrome.resolved_theme().error.to_ratatui();
    let badge: String = buffer
        .content()
        .iter()
        .filter(|cell| cell.bg == error)
        .map(ratatui::buffer::Cell::symbol)
        .collect();
    assert_eq!(badge, " YOLO ");
}
