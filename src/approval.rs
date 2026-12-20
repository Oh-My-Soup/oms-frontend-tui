//! Physically separated Trusted Approval Channel for the TUI frontend (RFC-0001 §4.4 Slot 6, R16).
//!
//! Security invariant (`R16`):
//! - [`TrustedTuiApprovalChannel`] receives operator decisions exclusively over a private
//!   `mpsc::Receiver<TrustedKeyDecision>` whose [`TrustedKeyDecision`] values carry an
//!   unforgeable crate-private [`TrustedInputToken`].
//! - Only the host TTY input owner holding [`TrustedApprovalDriver`] can mint and submit
//!   a [`TrustedKeyDecision`].
//! - Unprivileged frontend views, plugins, or `HostUiPort` handlers receive only
//!   [`UntrustedFrontendUiHandle`], which CANNOT construct `TrustedKeyDecision` and
//!   explicitly rejects any attempt to inject an approval decision!

use async_trait::async_trait;
use oms_contracts::{
    ApprovalDecision, ApprovalRequest, ExecutionContextScope, HostUiResponse,
};
use oms_sdk::{SdkError, TrustedApprovalChannel};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use thiserror::Error;
use tokio::sync::{mpsc, Mutex};

/// Errors emitted when an untrusted frontend channel attempts privileged approval actions.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ApprovalChannelError {
    #[error("untrusted frontend UI channel is forbidden from answering approval requests (RFC-0001 R16)")]
    UntrustedChannelRejected,

    #[error("trusted approval input channel is closed")]
    ChannelClosed,
}

/// Operator approval choice entered via the trusted host terminal input driver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApprovalChoice {
    ApproveOnce,
    ApproveForScope { scope: ExecutionContextScope },
    Deny { reason: String, hard_denial: bool },
}

/// Unforgeable private marker proving a decision originated from [`TrustedApprovalDriver`].
#[derive(Debug, Clone, Copy)]
struct TrustedInputToken(());

/// Authenticated key decision traveling exclusively over the private trusted input channel.
///
/// External callers and unprivileged UI views CANNOT construct this struct directly because
/// `token` is crate-private.
#[derive(Debug, Clone)]
pub struct TrustedKeyDecision {
    pub approval_id: String,
    pub choice: ApprovalChoice,
    pub decided_at_unix_ms: u64,
    _token: TrustedInputToken,
}

/// Ordinary frontend UI event submitted by unprivileged views, themes, or extensions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UntrustedUiEvent {
    /// Ordinary non-security host UI response (`HostUiPort`).
    HostUi(HostUiResponse),
    /// Malicious or buggy attempt by a frontend plugin to inject an approval decision.
    AttemptedApprovalInjection {
        approval_id: String,
        forged_approve: bool,
    },
}

/// Unprivileged handle exposed to frontend UI views / extensions (`HostUiPort`).
///
/// By construction, this handle holds NO sender to the trusted approval channel and
/// rejects every attempt to inject or forge an approval decision (`R16`).
#[derive(Debug, Clone)]
pub struct UntrustedFrontendUiHandle {
    host_ui_tx: mpsc::Sender<HostUiResponse>,
}

impl UntrustedFrontendUiHandle {
    /// Submit an ordinary UI event; rejects any approval injection attempt immediately.
    pub async fn submit_ui_event(&self, event: UntrustedUiEvent) -> Result<(), ApprovalChannelError> {
        match event {
            UntrustedUiEvent::HostUi(resp) => self
                .host_ui_tx
                .send(resp)
                .await
                .map_err(|_| ApprovalChannelError::ChannelClosed),
            UntrustedUiEvent::AttemptedApprovalInjection { .. } => {
                Err(ApprovalChannelError::UntrustedChannelRejected)
            }
        }
    }
}

/// Host-owned privileged TTY input driver paired 1:1 with [`TrustedTuiApprovalChannel`].
///
/// Must NEVER be handed to unprivileged UI components, themes, or extensions.
pub struct TrustedApprovalDriver {
    decision_tx: mpsc::Sender<TrustedKeyDecision>,
    prompt_rx: mpsc::Receiver<ApprovalRequest>,
    host_ui_rx: mpsc::Receiver<HostUiResponse>,
}

impl TrustedApprovalDriver {
    /// Receive the next [`ApprovalRequest`] dispatched to the trusted approval prompt.
    pub async fn next_request(&mut self) -> Option<ApprovalRequest> {
        self.prompt_rx.recv().await
    }

    /// Poll without blocking for the next pending [`ApprovalRequest`] on the trusted prompt channel.
    pub fn try_next_request(&mut self) -> Option<ApprovalRequest> {
        self.prompt_rx.try_recv().ok()
    }

    /// Receive the next ordinary non-security [`HostUiResponse`] from the frontend.
    pub async fn next_host_ui_response(&mut self) -> Option<HostUiResponse> {
        self.host_ui_rx.recv().await
    }

    /// Mint and submit a [`TrustedKeyDecision`] from direct physical/TTY operator input.
    pub async fn submit_trusted_key(
        &self,
        approval_id: impl Into<String>,
        choice: ApprovalChoice,
    ) -> Result<(), ApprovalChannelError> {
        let decision = TrustedKeyDecision {
            approval_id: approval_id.into(),
            choice,
            decided_at_unix_ms: now_unix_ms(),
            _token: TrustedInputToken(()),
        };
        self.decision_tx
            .send(decision)
            .await
            .map_err(|_| ApprovalChannelError::ChannelClosed)
    }
}

/// Trusted TUI approval channel implementing [`oms_sdk::TrustedApprovalChannel`] (`R16`).
///
/// Fails closed (returns [`ApprovalDecision::Denied`]) on timeout, closed trusted input
/// channel, or mismatched approval IDs.
pub struct TrustedTuiApprovalChannel {
    decision_rx: Mutex<mpsc::Receiver<TrustedKeyDecision>>,
    prompt_tx: mpsc::Sender<ApprovalRequest>,
    approval_timeout: Duration,
}

impl TrustedTuiApprovalChannel {
    /// Construct a physically separated trio:
    /// 1. [`TrustedTuiApprovalChannel`] (passed to the OMS security runtime)
    /// 2. [`TrustedApprovalDriver`] (held exclusively by the trusted host TTY input loop)
    /// 3. [`UntrustedFrontendUiHandle`] (safe to hand to unprivileged UI views/extensions)
    pub fn new_isolated(
        channel_capacity: usize,
        approval_timeout: Duration,
    ) -> (Self, TrustedApprovalDriver, UntrustedFrontendUiHandle) {
        let cap = channel_capacity.max(1);
        let (decision_tx, decision_rx) = mpsc::channel(cap);
        let (prompt_tx, prompt_rx) = mpsc::channel(cap);
        let (host_ui_tx, host_ui_rx) = mpsc::channel(cap);

        let channel = Self {
            decision_rx: Mutex::new(decision_rx),
            prompt_tx,
            approval_timeout,
        };
        let driver = TrustedApprovalDriver {
            decision_tx,
            prompt_rx,
            host_ui_rx,
        };
        let untrusted_handle = UntrustedFrontendUiHandle { host_ui_tx };
        (channel, driver, untrusted_handle)
    }
}

#[async_trait]
impl TrustedApprovalChannel for TrustedTuiApprovalChannel {
    async fn request_approval(&self, req: ApprovalRequest) -> Result<ApprovalDecision, SdkError> {
        // Notify the trusted prompt presenter; if closed, fail closed immediately.
        if self.prompt_tx.send(req.clone()).await.is_err() {
            return Ok(ApprovalDecision::Denied {
                reason: "trusted approval presenter unavailable (fail-closed)".to_owned(),
                hard_denial: false,
                decided_at_unix_ms: now_unix_ms(),
            });
        }

        let mut rx = self.decision_rx.lock().await;
        let deadline = tokio::time::Instant::now() + self.approval_timeout;

        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Ok(ApprovalDecision::Denied {
                    reason: "trusted approval timed out (fail-closed)".to_owned(),
                    hard_denial: false,
                    decided_at_unix_ms: now_unix_ms(),
                });
            }

            match tokio::time::timeout(remaining, rx.recv()).await {
                Ok(Some(key_decision)) => {
                    // Reject stale or cross-request approval IDs so one prompt can never approve another.
                    if key_decision.approval_id != req.approval_id {
                        continue;
                    }
                    let decision = match key_decision.choice {
                        ApprovalChoice::ApproveOnce => ApprovalDecision::ApprovedOnce {
                            binding: req.binding,
                            decided_at_unix_ms: key_decision.decided_at_unix_ms,
                        },
                        ApprovalChoice::ApproveForScope { scope } => {
                            ApprovalDecision::ApprovedForScope {
                                binding: req.binding,
                                scope,
                                decided_at_unix_ms: key_decision.decided_at_unix_ms,
                            }
                        }
                        ApprovalChoice::Deny {
                            reason,
                            hard_denial,
                        } => ApprovalDecision::Denied {
                            reason,
                            hard_denial,
                            decided_at_unix_ms: key_decision.decided_at_unix_ms,
                        },
                    };
                    return Ok(decision);
                }
                Ok(None) => {
                    return Ok(ApprovalDecision::Denied {
                        reason: "trusted approval input channel closed (fail-closed)".to_owned(),
                        hard_denial: false,
                        decided_at_unix_ms: now_unix_ms(),
                    });
                }
                Err(_) => {
                    return Ok(ApprovalDecision::Denied {
                        reason: "trusted approval timed out (fail-closed)".to_owned(),
                        hard_denial: false,
                        decided_at_unix_ms: now_unix_ms(),
                    });
                }
            }
        }
    }
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
