//! Draining live runtime updates and approval lifecycle events into [`InteractiveTuiSession`].

use oms_contracts::EngineEvent;

use super::{clipboard, messages::InteractiveRuntimeUpdate, session::InteractiveTuiSession};
use crate::{
    app::NoticeLevel,
    approval::{ApprovalDismissReason, ApprovalLifecycleEvent},
    settings::SettingKey,
    tsp::sanitize_terminal_text,
};

impl InteractiveTuiSession {
    /// Drain all queued runtime updates and trusted approval lifecycle events without blocking.
    pub fn drain_pending_updates(&mut self, now_ms: u64) {
        self.state.chrome.now_ms = now_ms;

        while let Some(event) = self.approval_driver.try_next_lifecycle_event() {
            match event {
                ApprovalLifecycleEvent::Requested(req) => {
                    self.state.show_approval_modal(req);
                }
                ApprovalLifecycleEvent::Dismissed {
                    approval_id,
                    reason,
                } => {
                    let dismissed = self.state.dismiss_approval_modal(&approval_id);
                    if dismissed && matches!(reason, ApprovalDismissReason::Expired) {
                        self.state.push_notice(
                            NoticeLevel::Warning,
                            "APPROVAL_EXPIRED",
                            format!(
                                "Approval request `{}` expired (fail-closed denied).",
                                sanitize_terminal_text(&approval_id)
                            ),
                        );
                    }
                }
            }
        }

        while let Ok(update) = self.update_rx.try_recv() {
            match update {
                InteractiveRuntimeUpdate::Engine(event) => {
                    if matches!(event, EngineEvent::TurnStarted { .. }) {
                        self.state.chrome.turn_started_at_ms = Some(now_ms);
                    }
                    self.state.apply_event(&event);
                }
                InteractiveRuntimeUpdate::ThinkingDelta {
                    turn_id,
                    delta,
                    tokens_delta,
                } => {
                    self.state
                        .push_assistant_thinking(turn_id, delta, tokens_delta);
                }
                InteractiveRuntimeUpdate::Telemetry {
                    tok_per_sec,
                    context_used_tokens,
                } => {
                    if tok_per_sec.is_some() {
                        self.state.chrome.tok_per_sec = tok_per_sec;
                    }
                    if let Some(used) = context_used_tokens {
                        self.state.chrome.context_used_tokens = used;
                    }
                }
                InteractiveRuntimeUpdate::ChromeUpdate {
                    model_label,
                    thinking_effort,
                    context_window_tokens,
                    status_label,
                } => {
                    if let Some(label) = model_label {
                        self.state.chrome.model_label = sanitize_terminal_text(&label);
                    }
                    if let Some(effort) = thinking_effort {
                        self.state.chrome.thinking_effort = effort;
                    }
                    if let Some(window) = context_window_tokens {
                        self.state.chrome.context_window_tokens = window;
                    }
                    if let Some(status) = status_label {
                        self.state.dock.status_label = sanitize_terminal_text(&status);
                    }
                }
                InteractiveRuntimeUpdate::Notice {
                    level,
                    code,
                    message,
                } => {
                    self.state.push_notice(level, code, message);
                }
                InteractiveRuntimeUpdate::HydrateTranscript { messages, omitted } => {
                    self.state.hydrate_transcript(&messages, omitted);
                }
                InteractiveRuntimeUpdate::Sessions { sessions, has_more } => {
                    self.state.fill_session_picker(sessions, has_more);
                }
                InteractiveRuntimeUpdate::Settings(snapshot) => {
                    self.state.apply_settings(snapshot);
                }
                InteractiveRuntimeUpdate::Appearance {
                    theme_name,
                    composer_shape,
                } => {
                    if let Some(name) = theme_name {
                        self.state.apply_own_setting(SettingKey::Theme, &name);
                    }
                    if let Some(shape) = composer_shape {
                        self.state.chrome.composer_shape = shape;
                    }
                }
                InteractiveRuntimeUpdate::CopyViaTerminal(text) => {
                    self.copy_via_terminal(&text);
                }
                InteractiveRuntimeUpdate::PromptHistory(entries) => {
                    self.state.set_prompt_history(entries);
                }
                InteractiveRuntimeUpdate::Models(models) => {
                    self.state.set_available_models(models);
                }
                InteractiveRuntimeUpdate::TreeNodes(nodes) => {
                    self.state.set_tree_nodes(nodes);
                }
                InteractiveRuntimeUpdate::RewindPoints(points) => {
                    self.state.set_rewind_points(points);
                }
                InteractiveRuntimeUpdate::Autocomplete(catalog) => {
                    self.state.autocomplete = catalog;
                }
                InteractiveRuntimeUpdate::ExternalEditApplied(edited) => {
                    self.state.composer.apply_external_edit(edited);
                }
                InteractiveRuntimeUpdate::PtyOpened {
                    pty_id,
                    title,
                    cols,
                    rows,
                } => {
                    self.state
                        .register_background_pty(pty_id, title, cols, rows);
                }
                InteractiveRuntimeUpdate::PtyOutput { pty_id, chunk } => {
                    self.state.push_pty_output(&pty_id, &chunk);
                }
                InteractiveRuntimeUpdate::PtyExited { pty_id, exit_code } => {
                    self.state.mark_pty_exited(&pty_id, exit_code);
                }
            }
        }
    }

    pub(super) fn copy_via_terminal(&mut self, text: &str) {
        let written = self
            .terminal_clipboard
            .filter(|_| text.len() <= clipboard::MAX_TEXT_BYTES)
            .map(|write| write(text));
        let (level, message) = match written {
            Some(Ok(())) => (
                NoticeLevel::Info,
                "The terminal got the last answer for the clipboard. If it is not there, your terminal does not allow that (OSC 52): install `wl-copy`, `xclip` or `xsel`."
                    .to_owned(),
            ),
            Some(Err(error)) => (
                NoticeLevel::Error,
                format!("The last answer was not copied: {error}"),
            ),
            None => (
                NoticeLevel::Warning,
                "The last answer was not copied: there is no clipboard program, and the terminal cannot take a text of this size. Install `wl-copy`, `xclip` or `xsel`, or use `/export`."
                    .to_owned(),
            ),
        };
        self.state.push_notice(level, "COPY", message);
    }
}
