//! Applying [`oms_contracts::EngineEvent`] updates to [`TuiAppState`].

use oms_contracts::{EffectLifecycleState, EngineEvent, ProviderFinishReason, TurnId};

use super::{
    NoticeLevel, ToolExecutionView, TranscriptEntry, TuiAppState,
    tool_output::{
        MAX_TOOL_NAME_BYTES, OutcomeLimits, apply_tool_outcome, push_tool_progress, shown_text,
    },
};
use crate::{overlay::request_id_of, tsp::sanitize_terminal_text};

/// Code of the `TurnFailed` event for a turn that the user cancelled.
const CANCELLED_TURN_CODE: &str = "CANCELLED";

impl TuiAppState {
    /// The run has ended with `last_turn`. A run has one turn for each answer of the model, and only
    /// the last one is named in the event.
    fn finish_assistant_entries(
        &mut self,
        last_turn: TurnId,
        mut reason: Option<ProviderFinishReason>,
    ) {
        for entry in self.transcript.iter_mut().rev() {
            if let TranscriptEntry::Assistant {
                turn_id,
                completed,
                finish_reason,
                ..
            } = entry
            {
                *completed = true;
                if *turn_id == last_turn && reason.is_some() {
                    *finish_reason = reason.take();
                }
            }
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
                "Ready".clone_into(&mut self.dock.status_label);
            }
            EngineEvent::TurnStarted {
                session_id,
                run_id,
                turn_id,
            } => {
                self.dock.session_id = Some(*session_id);
                self.dock.active_run_id = Some(*run_id);
                self.dock.active_turn_id = Some(*turn_id);
                self.ctrl_c_cancel_sent = false;
                self.dock.status_label = format!("Streaming ({turn_id})");
                if self.is_oh_my_soup_mode() && self.chrome.turn_started_at_ms.is_none() {
                    self.chrome.turn_started_at_ms = Some(self.chrome.now_ms);
                }
            }
            EngineEvent::AssistantTextDelta {
                session_id,
                turn_id,
                delta,
            } => {
                self.dock.session_id = Some(*session_id);
                self.dock.active_turn_id = Some(*turn_id);
                let clean = sanitize_terminal_text(delta);
                // Notices can come at any time and do not cut an answer in two.
                let last_index = self
                    .transcript
                    .iter()
                    .enumerate()
                    .rev()
                    .find(|(_, entry)| !matches!(entry, TranscriptEntry::Notice { .. }))
                    .map(|(index, _)| index);
                if let Some(index) = last_index {
                    if let Some(TranscriptEntry::Assistant {
                        turn_id: existing_turn,
                        text,
                        completed,
                        ..
                    }) = self.transcript.get_mut(index)
                    {
                        if *existing_turn == *turn_id && !*completed {
                            text.push_str(&clean);
                            return;
                        }
                    }
                }
                self.transcript.push(TranscriptEntry::Assistant {
                    turn_id: *turn_id,
                    text: clean,
                    completed: false,
                    finish_reason: None,
                });
            }
            EngineEvent::AssistantReasoningDelta {
                session_id,
                run_id,
                turn_id,
                delta,
            } => {
                self.dock.session_id = Some(*session_id);
                self.dock.active_run_id = Some(*run_id);
                self.dock.active_turn_id = Some(*turn_id);
                let est_tokens = ((delta.chars().count() as u64).saturating_add(3) / 4)
                    .max(u64::from(!delta.is_empty()));
                self.push_assistant_thinking(*turn_id, delta, est_tokens);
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
                let clean_name = shown_text(tool_name, MAX_TOOL_NAME_BYTES);
                self.dock.status_label = format!("Tool {clean_name}: {state:?}");
                if let Some(&idx) = self.tool_index.get(logical_call_id) {
                    if let Some(TranscriptEntry::Tool(view)) = self.transcript.get_mut(idx) {
                        view.tool_name = clean_name;
                        view.state = *state;
                        return;
                    }
                }
                let idx = self.transcript.len();
                self.transcript
                    .push(TranscriptEntry::Tool(ToolExecutionView {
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
                if let Some(&idx) = self.tool_index.get(&update.logical_call_id) {
                    if let Some(TranscriptEntry::Tool(view)) = self.transcript.get_mut(idx) {
                        push_tool_progress(
                            view,
                            &update.message,
                            update.bytes_processed,
                            update.total_bytes,
                        );
                        return;
                    }
                }
                let mut view = ToolExecutionView {
                    logical_call_id: update.logical_call_id,
                    tool_name: "tool".to_owned(),
                    state: EffectLifecycleState::Dispatched,
                    progress_messages: Vec::new(),
                    bytes_processed: None,
                    total_bytes: None,
                    output_text: Vec::new(),
                    details_lines: Vec::new(),
                    artifacts: Vec::new(),
                    is_error: false,
                    terminal_summary: None,
                };
                push_tool_progress(
                    &mut view,
                    &update.message,
                    update.bytes_processed,
                    update.total_bytes,
                );
                let idx = self.transcript.len();
                self.transcript.push(TranscriptEntry::Tool(view));
                self.tool_index.insert(update.logical_call_id, idx);
            }
            EngineEvent::ToolCallFinished {
                session_id,
                turn_id,
                result,
            } => {
                self.dock.session_id = Some(*session_id);
                self.dock.active_turn_id = Some(*turn_id);
                let clean_name = shown_text(&result.tool_name, MAX_TOOL_NAME_BYTES);
                let idx = if let Some(index) = self.tool_index.get(&result.logical_call_id).copied()
                {
                    index
                } else {
                    let index = self.transcript.len();
                    self.transcript
                        .push(TranscriptEntry::Tool(ToolExecutionView {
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
                    self.tool_index.insert(result.logical_call_id, index);
                    index
                };
                if let Some(TranscriptEntry::Tool(view)) = self.transcript.get_mut(idx) {
                    view.tool_name = clean_name;
                    apply_tool_outcome(view, &result.outcome, OutcomeLimits::LIVE);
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
                self.ctrl_c_cancel_sent = false;
                self.chrome.turn_started_at_ms = None;
                self.dock.status_label = format!("Completed ({finish_reason:?})");
                self.finish_assistant_entries(*turn_id, Some(*finish_reason));
            }
            EngineEvent::TurnFailed {
                session_id,
                run_id: _,
                turn_id,
                code,
                message,
            } => {
                self.dock.session_id = Some(*session_id);
                self.dock.active_run_id = None;
                self.dock.active_turn_id = None;
                self.ctrl_c_cancel_sent = false;
                self.chrome.turn_started_at_ms = None;
                let clean_code = sanitize_terminal_text(code);
                let clean_msg = sanitize_terminal_text(message);
                let level = if code == CANCELLED_TURN_CODE {
                    "Cancelled".clone_into(&mut self.dock.status_label);
                    NoticeLevel::Warning
                } else {
                    self.dock.status_label = format!("Failed: {clean_code}");
                    NoticeLevel::Error
                };
                self.finish_assistant_entries(*turn_id, None);
                self.transcript.push(TranscriptEntry::Notice {
                    level,
                    code: clean_code,
                    message: clean_msg,
                });
            }
            EngineEvent::HostUiRequested(req) => {
                let is_new = self
                    .dock
                    .pending_host_ui
                    .as_ref()
                    .is_none_or(|prev| request_id_of(prev) != request_id_of(req));
                self.host_ui_dialog.sync_with_request(req);
                self.dock.pending_host_ui = Some(req.clone());
                if is_new {
                    self.reset_host_ui_viewport();
                    self.host_ui_dialogs = self.host_ui_dialogs.saturating_add(1);
                }
                "Host UI Request".clone_into(&mut self.dock.status_label);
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
}
