//! The interactive session: runtime updates, input events and the frame loop.

use std::{
    io::{self, Stdout},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use oms_contracts::{EngineEvent, RunId};
use ratatui::{Frame, Terminal, backend::CrosstermBackend};
use thiserror::Error;
use tokio::{
    sync::{mpsc, mpsc::error::TrySendError, watch},
    time::MissedTickBehavior,
};

use super::{
    answer_guard::{AnswerGuard, Question, SETTLE_TIME},
    clipboard,
    guard::{TerminalGuard, env_lacks_true_color},
    input_pump::pump_terminal_input,
    keys::{KeyDispatchOutcome, dispatch_terminal_key_inner, ends_session},
    messages::{InteractiveRuntimeUpdate, TerminalInputEvent, WorkerRequest},
    overlay_keys::{PanelEffect, effect_on_overlay, type_into_filter},
};
use crate::{
    app::{NoticeLevel, TuiAppState, UiChromeConfig},
    approval::{
        ApprovalChannelError, ApprovalDismissReason, ApprovalLifecycleEvent, TrustedApprovalDriver,
    },
    composer::ComposerEditor,
    overlay::{Overlay, SettingChange},
    render::{reduce_to_256_colors, render_oh_my_soup_frame},
    settings::SettingKey,
    tsp::sanitize_terminal_text,
};

/// Errors emitted by [`InteractiveTuiSession`] and [`TerminalGuard`].
#[derive(Debug, Error)]
pub enum InteractiveSessionError {
    #[error("terminal I/O error: {0}")]
    Io(#[from] io::Error),

    #[error("trusted approval channel error: {0}")]
    Approval(#[from] ApprovalChannelError),

    #[error("prompt submission channel closed")]
    PromptChannelClosed,
}

/// Normalize and sanitize bracketed-paste text:
/// - Normalizes `\r\n` and `\r` to `\n`
/// - Strips ANSI escapes, Unicode Bidi controls, and C0/C1 control characters other than `\n` and `\t`
/// - Expands `\t` to 4 spaces so terminal cell widths match `unicode-width`
pub fn sanitize_pasted_text(raw: &str) -> String {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let sanitized = sanitize_terminal_text(&normalized);
    sanitized.replace('\t', "    ")
}

/// Interactive terminal controller binding `TuiAppState`, `TrustedApprovalDriver` (`R16`),
/// background `PromptSubmit(String)` / `WorkerRequest` dispatch, and 30–60 FPS `EngineEvent` streaming.
pub struct InteractiveTuiSession {
    pub state: TuiAppState,
    approval_driver: TrustedApprovalDriver,
    update_rx: mpsc::Receiver<InteractiveRuntimeUpdate>,
    prompt_tx: mpsc::Sender<String>,
    worker_request_tx: Option<mpsc::Sender<WorkerRequest>>,
    turn_cancel_tx: Option<watch::Sender<Option<RunId>>>,
    clipboard_tx: Option<mpsc::Sender<String>>,
    /// Copies through the terminal, if the session has one.
    terminal_clipboard: Option<fn(&str) -> io::Result<()>>,
    frame_interval: Duration,
    /// Whether the terminal knows only 256 colors.
    reduced_colors: bool,
    answer_guard: AnswerGuard,
}

/// What a key can change before it turns out that its request cannot be delivered.
struct BeforeKey {
    composer: ComposerEditor,
    transcript_len: usize,
    scroll_offset: usize,
    overlay: Option<Overlay>,
}

impl InteractiveTuiSession {
    /// Construct an interactive TUI session wired to:
    /// - `chrome`: initial [`UiChromeConfig`]
    /// - `approval_driver`: privileged host TTY [`TrustedApprovalDriver`] (`R16`)
    /// - `update_rx`: live stream of [`InteractiveRuntimeUpdate`]s from background `SessionCoordinator`
    /// - `prompt_tx`: channel receiving `PromptSubmit(String)` whenever the user submits a prompt
    pub fn new(
        mut chrome: UiChromeConfig,
        approval_driver: TrustedApprovalDriver,
        update_rx: mpsc::Receiver<InteractiveRuntimeUpdate>,
        prompt_tx: mpsc::Sender<String>,
    ) -> Self {
        let now = wall_clock_ms();
        chrome.now_ms = now;
        if chrome.intro_started_at_ms.is_none() {
            chrome.intro_started_at_ms = Some(now);
        }
        Self {
            state: TuiAppState::with_chrome(chrome),
            approval_driver,
            update_rx,
            prompt_tx,
            worker_request_tx: None,
            turn_cancel_tx: None,
            clipboard_tx: None,
            terminal_clipboard: None,
            frame_interval: Duration::from_millis(16), // ~60 FPS
            reduced_colors: false,
            answer_guard: AnswerGuard::new(SETTLE_TIME),
        }
    }

    /// Attach a unified FIFO [`WorkerRequest`] channel carrying both user prompts and
    /// runtime-handled slash commands in exact submission order.
    pub fn with_worker_request_tx(mut self, tx: mpsc::Sender<WorkerRequest>) -> Self {
        self.worker_request_tx = Some(tx);
        self
    }

    /// Let `Esc` cancel the running turn. `tx` gets the run to cancel.
    ///
    /// The run can end before the request arrives, so the receiver must compare the ID with the
    /// run that is active then. Without this channel `Esc` does nothing while a turn runs.
    pub fn with_turn_cancel_tx(mut self, tx: watch::Sender<Option<RunId>>) -> Self {
        self.turn_cancel_tx = Some(tx);
        self.state.turn_cancel_connected = true;
        self
    }

    /// Let `/copy` use a program of the system. `tx` gets the text, also while a turn runs.
    ///
    /// The receiver reports the result as a notice. If there is no such program, it returns the
    /// text as an [`InteractiveRuntimeUpdate::CopyViaTerminal`]. Without this channel the terminal
    /// is asked at once.
    pub fn with_clipboard_tx(mut self, tx: mpsc::Sender<String>) -> Self {
        self.clipboard_tx = Some(tx);
        self
    }

    /// Start with the list of stored sessions, before any session is open. Closing the list sends
    /// `/new` to the worker.
    pub fn with_session_picker(mut self) -> Self {
        self.state.open_session_picker(true);
        self
    }

    /// Override the target frame interval (defaults to 16ms / ~60 FPS).
    pub fn with_frame_interval(mut self, interval: Duration) -> Self {
        self.frame_interval = interval.max(Duration::from_millis(8));
        self
    }

    /// Drain all queued runtime updates and trusted approval lifecycle events without blocking.
    pub fn drain_pending_updates(&mut self, now_ms: u64) {
        self.state.chrome.now_ms = now_ms;

        while let Some(ev) = self.approval_driver.try_next_lifecycle_event() {
            match ev {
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
                InteractiveRuntimeUpdate::Engine(ev) => {
                    if matches!(ev, EngineEvent::TurnStarted { .. }) {
                        self.state.chrome.turn_started_at_ms = Some(now_ms);
                    }
                    self.state.apply_event(&ev);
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
                    if let Some(lbl) = model_label {
                        self.state.chrome.model_label = sanitize_terminal_text(&lbl);
                    }
                    if let Some(effort) = thinking_effort {
                        self.state.chrome.thinking_effort = effort;
                    }
                    if let Some(ctx) = context_window_tokens {
                        self.state.chrome.context_window_tokens = ctx;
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
            }
        }
    }

    fn copy_via_terminal(&mut self, text: &str) {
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

    /// Handle bracketed paste input, inserting normalized/sanitized text atomically into
    /// the composer without ever submitting on newlines or driving an active approval modal.
    /// While a panel is open, the text goes into its filter.
    pub fn handle_paste(&mut self, text: &str) {
        if self.state.approval_modal.is_some() {
            return;
        }
        self.state.enable_oh_my_soup();
        let clean = sanitize_pasted_text(text);
        if self.state.overlay().is_some() {
            type_into_filter(&mut self.state, &clean);
        } else if !clean.is_empty() {
            self.state.composer.insert_str(&clean);
        }
    }

    /// Process a single [`TerminalInputEvent`].
    /// Returns `Ok(true)` when the session should exit.
    pub async fn handle_input_event(
        &mut self,
        event: TerminalInputEvent,
    ) -> Result<bool, InteractiveSessionError> {
        match event {
            TerminalInputEvent::Key(key) => self.handle_key_event(key).await,
            TerminalInputEvent::PastedKey(key) => {
                let acts = effect_on_overlay(&self.state, key) == PanelEffect::Act;
                if self.state.approval_modal.is_some() || acts {
                    return Ok(false);
                }
                self.handle_key_event(key).await
            }
            TerminalInputEvent::Paste(text) => {
                self.handle_paste(&text);
                Ok(false)
            }
            TerminalInputEvent::Resize(_, _) => {
                self.state.clamp_scroll_to_last_layout();
                Ok(false)
            }
        }
    }

    /// Process a single physical [`KeyEvent`], forwarding prompt submissions, runtime commands,
    /// and `R16` trusted approval decisions without ever blocking the UI loop.
    /// Returns `Ok(true)` when the session should exit.
    #[expect(
        clippy::unused_async,
        clippy::unused_async_trait_impl,
        reason = "public async signature that callers await"
    )]
    pub async fn handle_key_event(
        &mut self,
        key: KeyEvent,
    ) -> Result<bool, InteractiveSessionError> {
        let has_runtime_cmd = self.worker_request_tx.is_some();

        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let may_submit = matches!(key.code, KeyCode::Enter | KeyCode::BackTab | KeyCode::Esc)
            || (ctrl && !alt && matches!(key.code, KeyCode::Char('m' | 'M')));
        let before = may_submit.then(|| BeforeKey {
            composer: self.state.composer.clone(),
            transcript_len: self.state.transcript.len(),
            scroll_offset: self.state.scroll_offset,
            overlay: self.state.overlay().cloned(),
        });

        let open_prompt = self.state.approval_modal.clone();

        match dispatch_terminal_key_inner(&mut self.state, key, has_runtime_cmd) {
            KeyDispatchOutcome::None => Ok(false),
            KeyDispatchOutcome::Quit => Ok(true),
            KeyDispatchOutcome::CancelTurn(run_id) => {
                if let Some(tx) = &self.turn_cancel_tx {
                    tx.send_replace(Some(run_id));
                }
                Ok(false)
            }
            KeyDispatchOutcome::PromptSubmit(prompt) => {
                let send_res = if let Some(tx) = &self.worker_request_tx {
                    tx.try_send(WorkerRequest::Prompt(prompt))
                        .map_err(|err| match err {
                            TrySendError::Full(_) => true,
                            TrySendError::Closed(_) => false,
                        })
                } else {
                    self.prompt_tx.try_send(prompt).map_err(|err| match err {
                        TrySendError::Full(_) => true,
                        TrySendError::Closed(_) => false,
                    })
                };
                match send_res {
                    Ok(()) => Ok(false),
                    Err(true) => {
                        self.undo_key(before);
                        self.state.push_notice(
                            NoticeLevel::Warning,
                            "QUEUE_FULL",
                            "Worker request queue is full; draft retained. Wait for the active turn to finish and retry.",
                        );
                        Ok(false)
                    }
                    Err(false) => {
                        self.undo_key(before);
                        Err(InteractiveSessionError::PromptChannelClosed)
                    }
                }
            }
            KeyDispatchOutcome::RuntimeCommand(cmd) => {
                let send_res = if let Some(tx) = &self.worker_request_tx {
                    tx.try_send(WorkerRequest::Command(cmd))
                        .map_err(|err| match err {
                            TrySendError::Full(_) => true,
                            TrySendError::Closed(_) => false,
                        })
                } else {
                    Ok(())
                };
                match send_res {
                    Ok(()) => Ok(false),
                    Err(true) => {
                        self.undo_key(before);
                        self.state.push_notice(
                            NoticeLevel::Warning,
                            "QUEUE_FULL",
                            "Worker request queue is full; command retained. Wait for the active turn to finish and retry.",
                        );
                        Ok(false)
                    }
                    Err(false) => {
                        self.state.close_overlay();
                        self.state.push_notice(
                            NoticeLevel::Warning,
                            "WORKER_CLOSED",
                            "Runtime worker channel is closed; command could not be delivered.",
                        );
                        Ok(false)
                    }
                }
            }
            KeyDispatchOutcome::ChangeSetting { key, change } => {
                self.send_setting_change(key, change);
                Ok(false)
            }
            KeyDispatchOutcome::Copy(text) => {
                let undelivered = match &self.clipboard_tx {
                    Some(tx) => tx.try_send(text).err().map(|error| match error {
                        TrySendError::Full(text) | TrySendError::Closed(text) => text,
                    }),
                    None => Some(text),
                };
                if let Some(text) = undelivered {
                    self.copy_via_terminal(&text);
                }
                Ok(false)
            }
            KeyDispatchOutcome::TrustedApproval {
                approval_id,
                choice,
            } => {
                let sent = self
                    .approval_driver
                    .try_submit_trusted_key(approval_id, choice)?;
                if !sent {
                    self.state.approval_modal = open_prompt;
                    self.state.push_notice(
                        NoticeLevel::Warning,
                        "APPROVAL_QUEUE_FULL",
                        "Trusted approval channel busy; retry decision.",
                    );
                }
                Ok(false)
            }
        }
    }

    /// Bring back what a key has changed, because its request was not delivered.
    fn undo_key(&mut self, before: Option<BeforeKey>) {
        if let Some(before) = before {
            self.state.composer = before.composer;
            self.state.transcript.truncate(before.transcript_len);
            self.state.scroll_offset = before.scroll_offset;
            self.state.restore_overlay(before.overlay);
        }
    }

    fn send_setting_change(&mut self, key: SettingKey, change: SettingChange) {
        let Some(tx) = &self.worker_request_tx else {
            return;
        };
        let number = change.number;
        if tx
            .try_send(WorkerRequest::ChangeSetting { key, change })
            .is_ok()
        {
            return;
        }
        if let Some(Overlay::Settings(panel)) = self.state.overlay_mut() {
            panel.forget_change(number);
        }
        let is_applied = key.own_value(&self.state.chrome).is_some();
        let result = if is_applied {
            "was changed only for now, not saved"
        } else {
            "was not changed"
        };
        self.state.push_notice(
            NoticeLevel::Warning,
            "SETTINGS",
            format!(
                "{} {result}: the runtime takes no more requests. Wait for the active turn to finish and retry.",
                key.label()
            ),
        );
    }

    /// Run the interactive terminal session on the host TTY until `/quit` or `Ctrl+C`,
    /// restoring raw mode and alternate screen automatically via [`TerminalGuard`].
    pub async fn run_terminal(&mut self) -> Result<(), InteractiveSessionError> {
        self.reduced_colors = env_lacks_true_color();
        self.terminal_clipboard = Some(clipboard::write_to_terminal);
        let mut guard = TerminalGuard::enter()?;
        let backend = CrosstermBackend::new(io::stdout());
        let mut terminal: Terminal<CrosstermBackend<Stdout>> = Terminal::new(backend)?;
        terminal.clear()?;

        let loop_res = self.event_loop(&mut terminal).await;
        #[expect(
            clippy::let_underscore_must_use,
            reason = "best-effort; guard.restore() shows the cursor again and reports its result"
        )]
        let _ = terminal.show_cursor();
        let restore_res = guard.restore();

        loop_res?;
        restore_res?;
        Ok(())
    }

    /// Drive the frame loop like [`Self::run_with_input_channel`], with keys as the only input.
    pub async fn run_with_key_channel<B: ratatui::backend::Backend>(
        &mut self,
        terminal: &mut Terminal<B>,
        key_rx: &mut mpsc::Receiver<io::Result<KeyEvent>>,
    ) -> Result<(), InteractiveSessionError> {
        self.run_frames(terminal, key_rx, TerminalInputEvent::Key)
            .await
    }

    /// Drive the non-blocking frame/input select loop against an explicit `Backend` and
    /// [`TerminalInputEvent`] stream (`Key`, `Paste`, `Resize`).
    ///
    /// An approval prompt takes no answer until it was visible for a moment without any key, so that
    /// nobody approves a request by typing on. A panel does not take the key that opened it either.
    pub async fn run_with_input_channel<B: ratatui::backend::Backend>(
        &mut self,
        terminal: &mut Terminal<B>,
        input_rx: &mut mpsc::Receiver<io::Result<TerminalInputEvent>>,
    ) -> Result<(), InteractiveSessionError> {
        self.run_frames(terminal, input_rx, std::convert::identity)
            .await
    }

    /// Selects between `tokio::time::interval(self.frame_interval)` and incoming events, draining
    /// all queued events per frame without ever blocking the Tokio worker thread.
    async fn run_frames<B: ratatui::backend::Backend, E>(
        &mut self,
        terminal: &mut Terminal<B>,
        input_rx: &mut mpsc::Receiver<io::Result<E>>,
        to_event: fn(E) -> TerminalInputEvent,
    ) -> Result<(), InteractiveSessionError> {
        let mut ticker = tokio::time::interval(self.frame_interval);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);

        loop {
            let now = wall_clock_ms();
            self.drain_pending_updates(now);
            terminal.draw(|frame| self.render_frame(frame))?;
            self.state.clamp_scroll_to_last_layout();
            self.answer_guard
                .frame_drawn(self.open_question(), Instant::now());

            let mut next = tokio::select! {
                _ = ticker.tick() => input_rx.try_recv().ok(),
                received = input_rx.recv() => match received {
                    Some(item) => Some(item),
                    None => return Ok(()),
                },
            };
            while let Some(item) = next {
                let event = to_event(item?);
                if !self.is_early_answer(&event) && self.handle_input_event(event).await? {
                    return Ok(());
                }
                next = input_rx.try_recv().ok();
            }
        }
    }

    /// What a key would answer now. An approval prompt comes before a panel.
    fn open_question(&self) -> Option<Question> {
        self.state
            .open_approval_prompt()
            .map(Question::Approval)
            .or_else(|| self.state.open_overlay_number().map(Question::Panel))
    }

    /// Whether `event` is a key for something that the user may not have seen yet.
    fn is_early_answer(&mut self, event: &TerminalInputEvent) -> bool {
        let (Some(question), TerminalInputEvent::Key(key)) = (self.open_question(), event) else {
            return false;
        };
        if key.kind == KeyEventKind::Release || ends_session(*key) {
            return false;
        }
        let now = Instant::now();
        if let Question::Panel(_) = question {
            match effect_on_overlay(&self.state, *key) {
                PanelEffect::Act => {}
                PanelEffect::Look => {
                    self.answer_guard.settle(question, now);
                    return false;
                }
                PanelEffect::Harmless => return false,
            }
        }
        !self.answer_guard.accepts_key(question, now)
    }

    fn render_frame(&self, frame: &mut Frame<'_>) {
        render_oh_my_soup_frame(frame, &self.state);
        if self.reduced_colors {
            reduce_to_256_colors(frame.buffer_mut());
        }
    }

    async fn event_loop(
        &mut self,
        terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    ) -> Result<(), InteractiveSessionError> {
        struct PumpStopGuard(Arc<AtomicBool>);
        impl Drop for PumpStopGuard {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Relaxed);
            }
        }

        let stop_flag = Arc::new(AtomicBool::new(false));
        let _stop_guard = PumpStopGuard(Arc::clone(&stop_flag));
        let (input_tx, mut input_rx) = mpsc::channel::<io::Result<TerminalInputEvent>>(256);

        let pump_stop = Arc::clone(&stop_flag);
        let poll_timeout = self.frame_interval.min(Duration::from_millis(25));
        let pump_handle = tokio::task::spawn_blocking(move || {
            pump_terminal_input(&pump_stop, poll_timeout, &input_tx);
        });

        let loop_res = self.run_with_input_channel(terminal, &mut input_rx).await;

        stop_flag.store(true, Ordering::Relaxed);
        drop(input_rx);
        // If the thread broke down, the loop only saw that no more input comes, as after a quit.
        let pumped = pump_handle
            .await
            .map_err(|error| io::Error::other(format!("reading the terminal failed: {error}")));
        loop_res?;
        pumped?;
        Ok(())
    }
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "milliseconds since the Unix epoch fit in u64 for hundreds of millions of years"
)]
fn wall_clock_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(3_000, |elapsed| elapsed.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use oms_contracts::{
        ApprovalDecision, ApprovalRequest, ApprovalSeverity, ArtifactDigest, AuthorizationBinding,
        BranchId, CapabilityEpoch, ContentDigest, LeaseEpoch, LogicalCallId, PolicyEpoch,
        ResourceHandleId, SessionId, SpeculationClass,
    };
    use oms_sdk::TrustedApprovalChannel;
    use ratatui::backend::TestBackend;

    use super::*;
    use crate::{
        TrustedTuiApprovalChannel,
        settings::{SettingRow, SettingsSnapshot},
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
}
