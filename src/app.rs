//! Reactive TUI application state (`TuiAppState`) consuming `oms_contracts::EngineEvent`s
//! and rendering structured tool details without raw ANSI from tools (RFC-0001 §4.4 Slot 6).

use crate::tsp::{sanitize_json_value, sanitize_terminal_text, SurfaceRegion, TspFrame, TspVerb};
use oms_contracts::{
    ApprovalRequest, BranchId, ContentBlock, EffectLifecycleState, EngineEvent, HostUiRequest,
    LeaseEpoch, LogicalCallId, ProviderFinishReason, RunId, SessionId, ToolOutcome, ToolOutput,
    TurnId,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// Severity of an inline notice rendered in the transcript.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeLevel {
    Warning,
    Error,
}

/// Structured view of a single tool invocation rendered in the transcript.
///
/// Tools NEVER emit raw ANSI; all text and `details_json` entries are sanitized
/// and formatted cleanly by the frontend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolExecutionView {
    pub logical_call_id: LogicalCallId,
    pub tool_name: String,
    pub state: EffectLifecycleState,
    pub progress_messages: Vec<String>,
    pub bytes_processed: Option<u64>,
    pub total_bytes: Option<u64>,
    pub output_text: Vec<String>,
    pub details_lines: Vec<String>,
    pub artifacts: Vec<String>,
    pub is_error: bool,
    pub terminal_summary: Option<String>,
}

/// A single entry in the TUI transcript (`Main` surface region).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TranscriptEntry {
    User {
        text: String,
    },
    Assistant {
        turn_id: TurnId,
        text: String,
        completed: bool,
        finish_reason: Option<ProviderFinishReason>,
    },
    Tool(ToolExecutionView),
    Notice {
        level: NoticeLevel,
        code: String,
        message: String,
    },
}

/// Dock status bar state (`Dock` surface region).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockStatus {
    pub session_id: Option<SessionId>,
    pub branch_id: Option<BranchId>,
    pub lease_epoch: Option<LeaseEpoch>,
    pub active_run_id: Option<RunId>,
    pub active_turn_id: Option<TurnId>,
    pub status_label: String,
    pub pending_host_ui: Option<HostUiRequest>,
    pub tsp_credits_available: usize,
}

impl Default for DockStatus {
    fn default() -> Self {
        Self {
            session_id: None,
            branch_id: None,
            lease_epoch: None,
            active_run_id: None,
            active_turn_id: None,
            status_label: "Idle".to_owned(),
            pending_host_ui: None,
            tsp_credits_available: crate::tsp::TSP_DEFAULT_CREDITS,
        }
    }
}

/// Highlighted option inside the display-only approval modal (`Layer` surface region).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalModalSelection {
    ApproveOnce,
    ApproveForScope,
    Deny,
}

/// Display-only approval modal state rendered in the `Layer` overlay.
///
/// **Security Note (`R16`)**: Mutating this display state NEVER resolves or authorizes a
/// [`oms_contracts::ApprovalDecision`]; actual approvals travel exclusively through
/// [`crate::approval::TrustedTuiApprovalChannel`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalModalState {
    pub request: ApprovalRequest,
    pub selected: ApprovalModalSelection,
}

/// Reactive TUI state updated deterministically from `oms_contracts::EngineEvent`s.
#[derive(Debug, Clone, Default)]
pub struct TuiAppState {
    pub transcript: Vec<TranscriptEntry>,
    pub dock: DockStatus,
    pub approval_modal: Option<ApprovalModalState>,
    tool_index: BTreeMap<LogicalCallId, usize>,
}

impl TuiAppState {
    /// Construct a fresh idle TUI application state.
    pub fn new() -> Self {
        Self::default()
    }

    /// Record a user message in the transcript (sanitized of raw control escapes).
    pub fn push_user_message(&mut self, text: impl AsRef<str>) {
        self.transcript.push(TranscriptEntry::User {
            text: sanitize_terminal_text(text.as_ref()),
        });
    }

    /// Display a pending approval modal in the `Layer` overlay (display-only; `R16`).
    pub fn show_approval_modal(&mut self, request: ApprovalRequest) {
        self.approval_modal = Some(ApprovalModalState {
            request,
            selected: ApprovalModalSelection::Deny,
        });
        self.dock.status_label = "Awaiting Trusted Approval".to_owned();
    }

    /// Dismiss the displayed approval modal after a decision is recorded by the trusted channel.
    pub fn clear_approval_modal(&mut self) {
        self.approval_modal = None;
        if self.dock.active_turn_id.is_some() {
            self.dock.status_label = "Running".to_owned();
        } else {
            self.dock.status_label = "Ready".to_owned();
        }
    }

    /// Apply a single [`EngineEvent`] from the OMS runtime to the reactive TUI state.
    pub fn apply_event(&mut self, event: &EngineEvent) {
        match event {
            EngineEvent::SessionReady {
                session_id,
                branch_id,
                lease_epoch,
            } => {
                self.dock.session_id = Some(*session_id);
                self.dock.branch_id = Some(*branch_id);
                self.dock.lease_epoch = Some(*lease_epoch);
                self.dock.status_label = "Ready".to_owned();
            }
            EngineEvent::TurnStarted {
                session_id,
                run_id,
                turn_id,
            } => {
                self.dock.session_id = Some(*session_id);
                self.dock.active_run_id = Some(*run_id);
                self.dock.active_turn_id = Some(*turn_id);
                self.dock.status_label = format!("Streaming ({turn_id})");
            }
            EngineEvent::AssistantTextDelta {
                session_id,
                turn_id,
                delta,
            } => {
                self.dock.session_id = Some(*session_id);
                self.dock.active_turn_id = Some(*turn_id);
                let clean = sanitize_terminal_text(delta);
                if let Some(TranscriptEntry::Assistant {
                    turn_id: existing_turn,
                    text,
                    completed,
                    ..
                }) = self.transcript.last_mut()
                {
                    if *existing_turn == *turn_id && !*completed {
                        text.push_str(&clean);
                        return;
                    }
                }
                self.transcript.push(TranscriptEntry::Assistant {
                    turn_id: *turn_id,
                    text: clean,
                    completed: false,
                    finish_reason: None,
                });
            }
            EngineEvent::ToolCallStatus {
                session_id,
                turn_id,
                logical_call_id,
                tool_name,
                state,
            } => {
                self.dock.session_id = Some(*session_id);
                self.dock.active_turn_id = Some(*turn_id);
                let clean_name = sanitize_terminal_text(tool_name);
                self.dock.status_label = format!("Tool {clean_name}: {state:?}");
                if let Some(&idx) = self.tool_index.get(logical_call_id) {
                    if let Some(TranscriptEntry::Tool(view)) = self.transcript.get_mut(idx) {
                        view.tool_name = clean_name;
                        view.state = *state;
                        return;
                    }
                }
                let idx = self.transcript.len();
                self.transcript.push(TranscriptEntry::Tool(ToolExecutionView {
                    logical_call_id: *logical_call_id,
                    tool_name: clean_name,
                    state: *state,
                    progress_messages: Vec::new(),
                    bytes_processed: None,
                    total_bytes: None,
                    output_text: Vec::new(),
                    details_lines: Vec::new(),
                    artifacts: Vec::new(),
                    is_error: false,
                    terminal_summary: None,
                }));
                self.tool_index.insert(*logical_call_id, idx);
            }
            EngineEvent::ToolProgress(update) => {
                let clean_msg = sanitize_terminal_text(&update.message);
                if let Some(&idx) = self.tool_index.get(&update.logical_call_id) {
                    if let Some(TranscriptEntry::Tool(view)) = self.transcript.get_mut(idx) {
                        view.progress_messages.push(clean_msg);
                        view.bytes_processed = update.bytes_processed;
                        view.total_bytes = update.total_bytes;
                        return;
                    }
                }
                let idx = self.transcript.len();
                self.transcript.push(TranscriptEntry::Tool(ToolExecutionView {
                    logical_call_id: update.logical_call_id,
                    tool_name: "tool".to_owned(),
                    state: EffectLifecycleState::Dispatched,
                    progress_messages: vec![clean_msg],
                    bytes_processed: update.bytes_processed,
                    total_bytes: update.total_bytes,
                    output_text: Vec::new(),
                    details_lines: Vec::new(),
                    artifacts: Vec::new(),
                    is_error: false,
                    terminal_summary: None,
                }));
                self.tool_index.insert(update.logical_call_id, idx);
            }
            EngineEvent::ToolCallFinished {
                session_id,
                turn_id,
                result,
            } => {
                self.dock.session_id = Some(*session_id);
                self.dock.active_turn_id = Some(*turn_id);
                let clean_name = sanitize_terminal_text(&result.tool_name);
                let idx = match self.tool_index.get(&result.logical_call_id).copied() {
                    Some(i) => i,
                    None => {
                        let i = self.transcript.len();
                        self.transcript.push(TranscriptEntry::Tool(ToolExecutionView {
                            logical_call_id: result.logical_call_id,
                            tool_name: clean_name.clone(),
                            state: EffectLifecycleState::Completed,
                            progress_messages: Vec::new(),
                            bytes_processed: None,
                            total_bytes: None,
                            output_text: Vec::new(),
                            details_lines: Vec::new(),
                            artifacts: Vec::new(),
                            is_error: false,
                            terminal_summary: None,
                        }));
                        self.tool_index.insert(result.logical_call_id, i);
                        i
                    }
                };
                if let Some(TranscriptEntry::Tool(view)) = self.transcript.get_mut(idx) {
                    view.tool_name = clean_name;
                    apply_tool_outcome(view, &result.outcome);
                }
            }
            EngineEvent::TurnCompleted {
                session_id,
                run_id,
                turn_id,
                finish_reason,
            } => {
                self.dock.session_id = Some(*session_id);
                self.dock.active_run_id = Some(*run_id);
                self.dock.active_turn_id = None;
                self.dock.status_label = format!("Completed ({finish_reason:?})");
                for entry in self.transcript.iter_mut().rev() {
                    if let TranscriptEntry::Assistant {
                        turn_id: t,
                        completed,
                        finish_reason: fr,
                        ..
                    } = entry
                    {
                        if *t == *turn_id {
                            *completed = true;
                            *fr = Some(*finish_reason);
                            break;
                        }
                    }
                }
            }
            EngineEvent::HostUiRequested(req) => {
                self.dock.pending_host_ui = Some(req.clone());
                self.dock.status_label = "Host UI Request".to_owned();
            }
            EngineEvent::Warning { code, message } => {
                self.transcript.push(TranscriptEntry::Notice {
                    level: NoticeLevel::Warning,
                    code: sanitize_terminal_text(code),
                    message: sanitize_terminal_text(message),
                });
            }
            EngineEvent::Error { code, message } => {
                let clean_code = sanitize_terminal_text(code);
                let clean_msg = sanitize_terminal_text(message);
                self.dock.status_label = format!("Error: {clean_code}");
                self.transcript.push(TranscriptEntry::Notice {
                    level: NoticeLevel::Error,
                    code: clean_code,
                    message: clean_msg,
                });
            }
        }
    }

    /// Project the current TUI state into Tern Surface Protocol frames covering all
    /// 3 semantic regions (`Main`, `Dock`, and optional `Layer`).
    pub fn project_tsp_frames(&self, surface_id: &str) -> Vec<TspFrame> {
        let mut frames = Vec::with_capacity(3);

        let main_items: Vec<Value> = self
            .transcript
            .iter()
            .map(|entry| match entry {
                TranscriptEntry::User { text } => json!({ "kind": "user", "text": text }),
                TranscriptEntry::Assistant {
                    turn_id,
                    text,
                    completed,
                    finish_reason,
                } => json!({
                    "kind": "assistant",
                    "turn_id": turn_id.as_u64(),
                    "text": text,
                    "completed": completed,
                    "finish_reason": finish_reason,
                }),
                TranscriptEntry::Tool(tool) => json!({
                    "kind": "tool",
                    "logical_call_id": tool.logical_call_id.as_u64(),
                    "tool_name": tool.tool_name,
                    "state": format!("{:?}", tool.state),
                    "progress": tool.progress_messages,
                    "output": tool.output_text,
                    "details": tool.details_lines,
                    "is_error": tool.is_error,
                    "summary": tool.terminal_summary,
                }),
                TranscriptEntry::Notice {
                    level,
                    code,
                    message,
                } => json!({
                    "kind": "notice",
                    "level": format!("{level:?}"),
                    "code": code,
                    "message": message,
                }),
            })
            .collect();

        frames.push(TspFrame::for_region(
            TspVerb::Frame,
            SurfaceRegion::Main,
            json!({
                "surface_id": surface_id,
                "entries": main_items,
            }),
        ));

        frames.push(TspFrame::for_region(
            TspVerb::Frame,
            SurfaceRegion::Dock,
            json!({
                "surface_id": surface_id,
                "session_id": self.dock.session_id.map(SessionId::as_u64),
                "branch_id": self.dock.branch_id.map(BranchId::as_u64),
                "lease_epoch": self.dock.lease_epoch.map(LeaseEpoch::as_u64),
                "status": self.dock.status_label,
                "credits": self.dock.tsp_credits_available,
            }),
        ));

        if let Some(modal) = &self.approval_modal {
            frames.push(TspFrame::for_region(
                TspVerb::Frame,
                SurfaceRegion::Layer,
                json!({
                    "surface_id": surface_id,
                    "modal": "trusted_approval",
                    "approval_id": modal.request.approval_id,
                    "severity": modal.request.severity,
                    "summary": modal.request.summary,
                    "tool_id": modal.request.binding.tool_id,
                    "lease_epoch": modal.request.binding.lease_epoch.as_u64(),
                }),
            ));
        }

        frames
    }
}

fn apply_tool_outcome(view: &mut ToolExecutionView, outcome: &ToolOutcome) {
    match outcome {
        ToolOutcome::Completed { output } => {
            view.state = EffectLifecycleState::Completed;
            view.is_error = output.is_error;
            view.output_text = extract_sanitized_content_blocks(output);
            view.details_lines = format_structured_details(&output.details_json);
            view.artifacts = output
                .artifacts
                .iter()
                .map(|a| {
                    format!(
                        "{} ({}, {} bytes)",
                        sanitize_terminal_text(&a.name),
                        sanitize_terminal_text(&a.media_type),
                        a.byte_size
                    )
                })
                .collect();
            view.terminal_summary = Some(if output.is_error {
                "completed (error)".to_owned()
            } else {
                "completed".to_owned()
            });
        }
        ToolOutcome::Failed {
            error_code,
            message,
            retryable,
        } => {
            view.state = EffectLifecycleState::Failed;
            view.is_error = true;
            view.terminal_summary = Some(format!(
                "failed [{}] (retryable={}): {}",
                sanitize_terminal_text(error_code),
                retryable,
                sanitize_terminal_text(message)
            ));
        }
        ToolOutcome::Denied {
            reason,
            hard_denial,
        } => {
            view.state = EffectLifecycleState::Denied;
            view.is_error = true;
            view.terminal_summary = Some(format!(
                "denied (hard={}): {}",
                hard_denial,
                sanitize_terminal_text(reason)
            ));
        }
        ToolOutcome::Cancelled {
            reason,
            non_execution_proven,
        } => {
            view.state = EffectLifecycleState::Cancelled;
            view.is_error = false;
            view.terminal_summary = Some(format!(
                "cancelled (non_execution_proven={}): {}",
                non_execution_proven,
                sanitize_terminal_text(reason)
            ));
        }
        ToolOutcome::OutcomeUnknown {
            reason,
            last_observed_state,
        } => {
            view.state = EffectLifecycleState::OutcomeUnknown;
            view.is_error = true;
            view.terminal_summary = Some(format!(
                "outcome_unknown (last={:?}): {}",
                last_observed_state,
                sanitize_terminal_text(reason)
            ));
        }
    }
}

fn extract_sanitized_content_blocks(output: &ToolOutput) -> Vec<String> {
    let mut lines = Vec::new();
    for block in &output.content_blocks {
        match block {
            ContentBlock::Text { text } => {
                lines.push(sanitize_terminal_text(text));
            }
            ContentBlock::Reasoning { text, .. } => {
                lines.push(format!("[reasoning] {}", sanitize_terminal_text(text)));
            }
            ContentBlock::ArtifactRef {
                blob_ref,
                media_type,
                label,
            } => {
                let lbl = label
                    .as_deref()
                    .map(sanitize_terminal_text)
                    .unwrap_or_else(|| sanitize_terminal_text(blob_ref.as_str()));
                lines.push(format!(
                    "[artifact: {} ({})]",
                    lbl,
                    sanitize_terminal_text(media_type)
                ));
            }
            ContentBlock::Redacted { reason, .. } => {
                lines.push(format!("[redacted: {}]", sanitize_terminal_text(reason)));
            }
            ContentBlock::ImageRef {
                blob_ref,
                media_type,
            } => {
                lines.push(format!(
                    "[image: {} ({})]",
                    sanitize_terminal_text(blob_ref.as_str()),
                    sanitize_terminal_text(media_type)
                ));
            }
            ContentBlock::ToolCall(spec) => {
                lines.push(format!(
                    "[tool_call: {}]",
                    sanitize_terminal_text(&spec.tool_name)
                ));
            }
            ContentBlock::ToolResult(res) => {
                lines.push(format!(
                    "[tool_result: {}]",
                    sanitize_terminal_text(&res.tool_name)
                ));
            }
        }
    }
    lines
}

/// Deterministically format structured `details_json` into clean, sanitized display lines.
///
/// Guarantees tools can never smuggle ANSI escape sequences through `details_json`.
pub fn format_structured_details(details: &Value) -> Vec<String> {
    let clean = sanitize_json_value(details);
    let mut lines = Vec::new();
    format_value_lines(&clean, "", &mut lines);
    lines
}

fn format_value_lines(value: &Value, prefix: &str, out: &mut Vec<String>) {
    match value {
        Value::Null => {}
        Value::Bool(b) => out.push(format!("{prefix}{b}")),
        Value::Number(n) => out.push(format!("{prefix}{n}")),
        Value::String(s) => out.push(format!("{prefix}{s}")),
        Value::Array(items) => {
            for (idx, item) in items.iter().enumerate() {
                match item {
                    Value::Object(_) | Value::Array(_) => {
                        out.push(format!("{prefix}[{idx}]:"));
                        format_value_lines(item, &format!("{prefix}  "), out);
                    }
                    _ => out.push(format!("{prefix}- {}", scalar_display(item))),
                }
            }
        }
        Value::Object(map) => {
            // Collect into BTreeMap for deterministic key ordering in snapshots.
            let ordered: BTreeMap<&String, &Value> = map.iter().collect();
            for (k, v) in ordered {
                match v {
                    Value::Object(_) | Value::Array(_) => {
                        out.push(format!("{prefix}{k}:"));
                        format_value_lines(v, &format!("{prefix}  "), out);
                    }
                    _ => out.push(format!("{prefix}{k}: {}", scalar_display(v))),
                }
            }
        }
    }
}

fn scalar_display(v: &Value) -> String {
    match v {
        Value::Null => "null".to_owned(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}
