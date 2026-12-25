//! Physically separated Trusted Approval Channel for the TUI frontend (RFC-0001 §4.4 Slot 6, R16).
//!
//! Security invariant (`R16`):
//! - [`TrustedTuiApprovalChannel`] receives operator decisions exclusively over a private
//!   `mpsc::Receiver<TrustedKeyDecision>` whose [`TrustedKeyDecision`] values carry an
//!   unforgeable token that is private to this module.
//! - Only the host TTY input owner holding [`TrustedApprovalDriver`] can mint and submit
//!   a [`TrustedKeyDecision`].
//! - Unprivileged frontend views, plugins, or `HostUiPort` handlers receive only
//!   [`UntrustedFrontendUiHandle`], which CANNOT construct `TrustedKeyDecision` and
//!   explicitly rejects any attempt to inject an approval decision!

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use oms_contracts::{ApprovalDecision, ApprovalRequest, ExecutionContextScope, HostUiResponse};
use oms_sdk::{SdkError, TrustedApprovalChannel};
use thiserror::Error;
use tokio::sync::{Mutex, mpsc};

/// Errors emitted when an untrusted frontend channel attempts privileged approval actions.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ApprovalChannelError {
    #[error(
        "untrusted frontend UI channel is forbidden from answering approval requests (RFC-0001 R16)"
    )]
    UntrustedChannelRejected,

    #[error("trusted approval input channel is closed")]
    ChannelClosed,
}

/// Reason an active approval prompt was dismissed on the host terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalDismissReason {
    /// Operator submitted a matching trusted decision (`ApproveOnce`, `ApproveForScope`, or `Deny`).
    Resolved,
    /// Approval timed out and failed closed (`ApprovalDecision::Denied`).
    Expired,
    /// Approval request was cancelled (dropped or trusted input channel closed).
    Cancelled,
}

/// Lifecycle notification pushed by [`TrustedTuiApprovalChannel`] to [`TrustedApprovalDriver`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApprovalLifecycleEvent {
    /// A new approval request requires operator confirmation on the host terminal.
    Requested(ApprovalRequest),
    /// Previously displayed approval request is no longer active and MUST be dismissed.
    Dismissed {
        approval_id: String,
        reason: ApprovalDismissReason,
    },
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
/// the token is private to this module.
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
    /// Construct a standalone `(UntrustedFrontendUiHandle, mpsc::Receiver<HostUiResponse>)` pair
    /// for routing non-security `HostUiRequest` replies strictly isolated from
    /// [`TrustedApprovalDriver`] (`R16`).
    pub fn new_channel(capacity: usize) -> (Self, mpsc::Receiver<HostUiResponse>) {
        let (host_ui_tx, host_ui_rx) = mpsc::channel(capacity.max(1));
        (Self { host_ui_tx }, host_ui_rx)
    }

    /// Submit an ordinary UI event; rejects any approval injection attempt immediately.
    pub async fn submit_ui_event(
        &self,
        event: UntrustedUiEvent,
    ) -> Result<(), ApprovalChannelError> {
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

    /// Non-blocking submission of an ordinary non-security [`HostUiResponse`] (`R16`).
    ///
    /// Returns `Ok(true)` if enqueued, `Ok(false)` if the bounded host UI buffer is full,
    /// or `Err(ApprovalChannelError::ChannelClosed)` if closed.
    pub fn try_submit_host_ui_response(
        &self,
        response: HostUiResponse,
    ) -> Result<bool, ApprovalChannelError> {
        match self.host_ui_tx.try_send(response) {
            Ok(()) => Ok(true),
            Err(mpsc::error::TrySendError::Full(_)) => Ok(false),
            Err(mpsc::error::TrySendError::Closed(_)) => Err(ApprovalChannelError::ChannelClosed),
        }
    }
}

/// Host-owned privileged TTY input driver paired 1:1 with [`TrustedTuiApprovalChannel`].
///
/// Must NEVER be handed to unprivileged UI components, themes, or extensions.
pub struct TrustedApprovalDriver {
    decision_tx: mpsc::Sender<TrustedKeyDecision>,
    lifecycle_rx: mpsc::UnboundedReceiver<ApprovalLifecycleEvent>,
    host_ui_rx: mpsc::Receiver<HostUiResponse>,
}

impl TrustedApprovalDriver {
    /// Receive the next [`ApprovalRequest`] dispatched to the trusted approval prompt,
    /// skipping any intervening dismissal lifecycle notifications.
    pub async fn next_request(&mut self) -> Option<ApprovalRequest> {
        loop {
            match self.lifecycle_rx.recv().await {
                Some(ApprovalLifecycleEvent::Requested(req)) => return Some(req),
                Some(ApprovalLifecycleEvent::Dismissed { .. }) => {}
                None => return None,
            }
        }
    }

    /// Receive the next [`ApprovalLifecycleEvent`] (`Requested` or `Dismissed`).
    pub async fn next_lifecycle_event(&mut self) -> Option<ApprovalLifecycleEvent> {
        self.lifecycle_rx.recv().await
    }

    /// Poll without blocking for the next [`ApprovalLifecycleEvent`] (`Requested` or `Dismissed`).
    pub fn try_next_lifecycle_event(&mut self) -> Option<ApprovalLifecycleEvent> {
        self.lifecycle_rx.try_recv().ok()
    }

    /// Receive the next ordinary non-security [`HostUiResponse`] from the frontend.
    pub async fn next_host_ui_response(&mut self) -> Option<HostUiResponse> {
        self.host_ui_rx.recv().await
    }

    /// Poll without blocking for the next ordinary non-security [`HostUiResponse`].
    pub fn try_next_host_ui_response(&mut self) -> Option<HostUiResponse> {
        self.host_ui_rx.try_recv().ok()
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

    /// Non-blocking variant of [`Self::submit_trusted_key`].
    ///
    /// Returns `Ok(true)` if enqueued, `Ok(false)` if the decision buffer is currently full,
    /// or `Err(ApprovalChannelError::ChannelClosed)` if the trusted channel is closed.
    pub fn try_submit_trusted_key(
        &self,
        approval_id: impl Into<String>,
        choice: ApprovalChoice,
    ) -> Result<bool, ApprovalChannelError> {
        let decision = TrustedKeyDecision {
            approval_id: approval_id.into(),
            choice,
            decided_at_unix_ms: now_unix_ms(),
            _token: TrustedInputToken(()),
        };
        match self.decision_tx.try_send(decision) {
            Ok(()) => Ok(true),
            Err(mpsc::error::TrySendError::Full(_)) => Ok(false),
            Err(mpsc::error::TrySendError::Closed(_)) => Err(ApprovalChannelError::ChannelClosed),
        }
    }
}

/// Trusted TUI approval channel implementing [`oms_sdk::TrustedApprovalChannel`] (`R16`).
///
/// Fails closed (returns [`ApprovalDecision::Denied`]) on timeout, closed trusted input
/// channel, or mismatched approval IDs, and emits explicit [`ApprovalLifecycleEvent::Dismissed`]
/// notifications whenever a request resolves, expires, or is cancelled.
pub struct TrustedTuiApprovalChannel {
    decision_rx: Mutex<mpsc::Receiver<TrustedKeyDecision>>,
    lifecycle_tx: mpsc::UnboundedSender<ApprovalLifecycleEvent>,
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
        // A drop guard sends the dismissal, so sending must not wait. Requests take turns, and each
        // one sends only its start and its end, so the terminal loop, which empties this channel for
        // every frame, never finds more than a few events.
        let (lifecycle_tx, lifecycle_rx) = mpsc::unbounded_channel();
        let (host_ui_tx, host_ui_rx) = mpsc::channel(cap);

        let channel = Self {
            decision_rx: Mutex::new(decision_rx),
            lifecycle_tx,
            approval_timeout,
        };
        let driver = TrustedApprovalDriver {
            decision_tx,
            lifecycle_rx,
            host_ui_rx,
        };
        let untrusted_handle = UntrustedFrontendUiHandle { host_ui_tx };
        (channel, driver, untrusted_handle)
    }
}

/// RAII drop guard guaranteeing every displayed approval request emits a matching
/// [`ApprovalLifecycleEvent::Dismissed`] notification even when the future is cancelled/dropped.
struct ApprovalLifecycleGuard<'a> {
    tx: &'a mpsc::UnboundedSender<ApprovalLifecycleEvent>,
    approval_id: String,
    disarmed: bool,
}

impl<'a> ApprovalLifecycleGuard<'a> {
    fn new(tx: &'a mpsc::UnboundedSender<ApprovalLifecycleEvent>, approval_id: String) -> Self {
        Self {
            tx,
            approval_id,
            disarmed: false,
        }
    }

    fn dismiss(mut self, reason: ApprovalDismissReason) {
        self.disarmed = true;
        #[expect(
            clippy::let_underscore_must_use,
            reason = "send fails only once the presenter is gone, leaving no prompt to dismiss"
        )]
        let _ = self.tx.send(ApprovalLifecycleEvent::Dismissed {
            approval_id: std::mem::take(&mut self.approval_id),
            reason,
        });
    }
}

impl Drop for ApprovalLifecycleGuard<'_> {
    fn drop(&mut self) {
        if !self.disarmed {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "send fails only once the presenter is gone, leaving no prompt to dismiss"
            )]
            let _ = self.tx.send(ApprovalLifecycleEvent::Dismissed {
                approval_id: std::mem::take(&mut self.approval_id),
                reason: ApprovalDismissReason::Cancelled,
            });
        }
    }
}

#[async_trait]
impl TrustedApprovalChannel for TrustedTuiApprovalChannel {
    async fn request_approval(&self, req: ApprovalRequest) -> Result<ApprovalDecision, SdkError> {
        // Fail closed immediately if the trusted presenter has already been dropped.
        if self.lifecycle_tx.is_closed() {
            return Ok(ApprovalDecision::Denied {
                reason: "trusted approval presenter unavailable (fail-closed)".to_owned(),
                hard_denial: false,
                decided_at_unix_ms: now_unix_ms(),
            });
        }

        // Serialize active approval prompts so concurrent requests do not clobber each other
        // and each request gets its full timeout once displayed to the operator.
        let mut rx = self.decision_rx.lock().await;

        // Notify the trusted prompt presenter; if closed, fail closed immediately.
        if self
            .lifecycle_tx
            .send(ApprovalLifecycleEvent::Requested(req.clone()))
            .is_err()
        {
            return Ok(ApprovalDecision::Denied {
                reason: "trusted approval presenter unavailable (fail-closed)".to_owned(),
                hard_denial: false,
                decided_at_unix_ms: now_unix_ms(),
            });
        }

        let guard = ApprovalLifecycleGuard::new(&self.lifecycle_tx, req.approval_id.clone());
        let deadline = tokio::time::Instant::now() + self.approval_timeout;

        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                guard.dismiss(ApprovalDismissReason::Expired);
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
                    guard.dismiss(ApprovalDismissReason::Resolved);
                    return Ok(decision);
                }
                Ok(None) => {
                    guard.dismiss(ApprovalDismissReason::Cancelled);
                    return Ok(ApprovalDecision::Denied {
                        reason: "trusted approval input channel closed (fail-closed)".to_owned(),
                        hard_denial: false,
                        decided_at_unix_ms: now_unix_ms(),
                    });
                }
                Err(_) => {
                    guard.dismiss(ApprovalDismissReason::Expired);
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

#[expect(
    clippy::cast_possible_truncation,
    reason = "milliseconds since the Unix epoch fit in u64 for about 584 million years"
)]
fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}
