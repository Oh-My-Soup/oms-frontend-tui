//! The interactive session: input events, action dispatch, and the frame loop.

use std::{
    io::{self, Stdout},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use oms_contracts::RunId;
use ratatui::{Frame, Terminal, backend::CrosstermBackend};
use thiserror::Error;
use tokio::{
    sync::{mpsc, mpsc::error::TrySendError, watch},
    time::MissedTickBehavior,
};

use super::{
    answer_guard::{AnswerGuard, SETTLE_TIME},
    clipboard,
    guard::{TerminalGuard, env_lacks_true_color},
    input_pump::pump_terminal_input,
    keys::{KeyDispatchOutcome, dispatch_terminal_key_inner},
    messages::{InteractiveRuntimeUpdate, TerminalInputEvent, WorkerRequest},
    mouse::{MouseDispatchOutcome, TranscriptMouseController},
    overlay_keys::{PanelEffect, effect_on_overlay, type_into_filter},
};
use crate::{
    actions::TuiAction,
    app::{NoticeLevel, TuiAppState, UiChromeConfig},
    approval::{ApprovalChannelError, TrustedApprovalDriver, UntrustedFrontendUiHandle},
    composer::{ComposerEditor, PendingSecretPaste, scan_pasted_secrets},
    overlay::{Overlay, SettingChange},
    render::{reduce_to_256_colors, render_oh_my_soup_frame_with_metrics},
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
    pub(super) approval_driver: TrustedApprovalDriver,
    pub(super) untrusted_ui_handle: Option<UntrustedFrontendUiHandle>,
    pub(super) update_rx: mpsc::Receiver<InteractiveRuntimeUpdate>,
    prompt_tx: mpsc::Sender<String>,
    worker_request_tx: Option<mpsc::Sender<WorkerRequest>>,
    turn_cancel_tx: Option<watch::Sender<Option<RunId>>>,
    clipboard_tx: Option<mpsc::Sender<String>>,
    /// Copies through the terminal, if the session has one.
    pub(super) terminal_clipboard: Option<fn(&str) -> io::Result<()>>,
    frame_interval: Duration,
    /// Whether the terminal knows only 256 colors.
    reduced_colors: bool,
    pub(super) answer_guard: AnswerGuard,
    /// Mouse controller for wheel velocity, drag/click selection, copy-on-select, and scrollbar.
    pub mouse: TranscriptMouseController,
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
            untrusted_ui_handle: None,
            update_rx,
            prompt_tx,
            worker_request_tx: None,
            turn_cancel_tx: None,
            clipboard_tx: None,
            terminal_clipboard: None,
            frame_interval: Duration::from_millis(16), // ~60 FPS
            reduced_colors: false,
            answer_guard: AnswerGuard::new(SETTLE_TIME),
            mouse: TranscriptMouseController::new(),
        }
    }

    /// Enable or disable optional terminal mouse capture (wheel scroll, selection, scrollbar).
    pub fn with_mouse_capture(mut self, enabled: bool) -> Self {
        self.state.chrome.mouse_capture = enabled;
        self
    }

    /// Attach an [`UntrustedFrontendUiHandle`] for routing `HostUiResponse` replies cleanly
    /// isolated from [`TrustedApprovalDriver`] (`R16`).
    pub fn with_untrusted_ui_handle(mut self, handle: UntrustedFrontendUiHandle) -> Self {
        self.untrusted_ui_handle = Some(handle);
        self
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

    /// Handle bracketed paste input, inserting normalized/sanitized text atomically into
    /// the composer without ever submitting on newlines or driving an active approval modal.
    ///
    /// - Pastes while an approval modal is active are dropped (`R16`).
    /// - Pastes while a filterable panel is open go into its filter.
    /// - Pastes containing detected secrets open the redacted confirmation prompt (`P0-24`).
    /// - Large pastes (`> 10` lines or `> 1,000` chars) auto-collapse into editable `[Paste #N]`
    ///   chips unless `Ctrl+Shift+V` armed raw paste (`P0-24`).
    pub fn handle_paste(&mut self, text: &str) {
        if self.state.approval_modal.is_some() {
            return;
        }
        self.state.enable_oh_my_soup();
        let clean = sanitize_pasted_text(text);
        if self.state.has_active_overlay() {
            if let Some(Overlay::PtyConsole(pty)) = self.state.overlay() {
                let pty_id = pty.pty_id().to_owned();
                self.dispatch_tui_action(
                    TuiAction::PtyInput {
                        pty_id,
                        data: clean.into_bytes(),
                    },
                    None,
                );
            } else {
                type_into_filter(&mut self.state, &clean);
            }
            return;
        }
        if self.state.dock.pending_host_ui.is_some() && !self.state.host_ui_dialog.is_hidden() {
            self.state.host_ui_dialog.push_str(&clean);
            return;
        }
        if clean.is_empty() {
            return;
        }
        let secret_hits = scan_pasted_secrets(&clean);
        if !secret_hits.is_empty() {
            let raw_mode = self.state.composer.take_raw_paste_armed();
            self.state.open_secret_paste_prompt(PendingSecretPaste::new(
                clean,
                raw_mode,
                secret_hits,
            ));
            return;
        }
        let _ = self.state.composer.insert_pasted_text(&clean, false);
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
            TerminalInputEvent::BurstKey(key) => {
                if self.state.approval_modal.is_some() {
                    return Ok(false);
                }
                self.handle_key_event(key).await
            }
            TerminalInputEvent::Paste(text) => {
                self.handle_paste(&text);
                Ok(false)
            }
            TerminalInputEvent::Mouse(mouse) => {
                let now = self.state.chrome.now_ms;
                if let MouseDispatchOutcome::CopySelection(selected) =
                    self.mouse.handle_mouse_event(&mut self.state, mouse, now)
                {
                    self.copy_text(selected);
                }
                Ok(false)
            }
            TerminalInputEvent::Resize(cols, rows) => {
                self.state.clamp_scroll_to_last_layout();
                if let Some(Overlay::PtyConsole(pty)) = self.state.overlay_mut() {
                    let pty_id = pty.pty_id().to_owned();
                    if let Some((next_cols, next_rows)) = pty.resize(cols, rows) {
                        self.dispatch_tui_action(
                            TuiAction::PtyResize {
                                pty_id,
                                cols: next_cols,
                                rows: next_rows,
                            },
                            None,
                        );
                    }
                }
                Ok(false)
            }
        }
    }

    /// Process a single physical [`KeyEvent`], forwarding prompt submissions, runtime commands,
    /// typed actions, and `R16` trusted approval decisions without ever blocking the UI loop.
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
            KeyDispatchOutcome::Action(action) => {
                self.dispatch_tui_action(action, before);
                Ok(false)
            }
            KeyDispatchOutcome::ChangeSetting { key, change } => {
                self.send_setting_change(key, change);
                Ok(false)
            }
            KeyDispatchOutcome::Copy(text) => {
                self.copy_text(text);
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

    fn copy_text(&mut self, text: String) {
        let undelivered = match &self.clipboard_tx {
            Some(tx) => tx.try_send(text).err().map(|error| match error {
                TrySendError::Full(text) | TrySendError::Closed(text) => text,
            }),
            None => Some(text),
        };
        if let Some(text) = undelivered {
            self.copy_via_terminal(&text);
        }
    }

    fn dispatch_tui_action(&mut self, action: TuiAction, before: Option<BeforeKey>) {
        if let TuiAction::HostUiResponded(ref response) = action {
            if let Some(handle) = &self.untrusted_ui_handle {
                if handle
                    .try_submit_host_ui_response(response.clone())
                    .is_err()
                {
                    self.state.push_notice(
                        NoticeLevel::Warning,
                        "HOST_UI_CLOSED",
                        "Host UI response channel is closed; response was not delivered.",
                    );
                }
            }
        }
        let Some(tx) = &self.worker_request_tx else {
            return;
        };
        let is_submission = matches!(
            action,
            TuiAction::SubmitInlineShell { .. }
                | TuiAction::SubmitInlineEval { .. }
                | TuiAction::SubmitYieldQueue { .. }
                | TuiAction::SubmitContinue
        );
        match tx.try_send(WorkerRequest::Action(action)) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                if is_submission {
                    self.undo_key(before);
                }
                self.state.push_notice(
                    NoticeLevel::Warning,
                    "QUEUE_FULL",
                    "Worker request queue is full; action retained. Wait for the active turn to finish and retry.",
                );
            }
            Err(TrySendError::Closed(_)) => {
                self.state.push_notice(
                    NoticeLevel::Warning,
                    "WORKER_CLOSED",
                    "Runtime worker channel is closed; action could not be delivered.",
                );
            }
        }
    }

    /// Bring back what a key has changed, because its request was not delivered.
    fn undo_key(&mut self, before: Option<BeforeKey>) {
        if let Some(before) = before {
            self.state.composer = before.composer;
            self.state.truncate_transcript(before.transcript_len);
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
        self.state.forget_setting_change(number);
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
        let mut guard = TerminalGuard::enter_with_mouse(self.state.chrome.mouse_capture)?;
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
    /// An approval prompt takes no answer until it was visible for a moment without any input, so
    /// that nobody approves a request by typing on or by pasting. A panel does not take the key that
    /// opened it either.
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
            let mut metrics = crate::render::FrameLayoutMetrics::default();
            let area = terminal
                .draw(|frame| {
                    metrics = self.render_frame(frame);
                })?
                .area;
            self.mouse
                .record_viewport(metrics.transcript_rect, metrics.visible_transcript_rows);
            self.state.clamp_scroll_to_last_layout();
            self.frame_drawn(area, Instant::now());

            let mut next = tokio::select! {
                _ = ticker.tick() => input_rx.try_recv().ok(),
                received = input_rx.recv() => match received {
                    Some(item) => Some(item),
                    None => return Ok(()),
                },
            };
            while let Some(item) = next {
                if self.receive(to_event(item?), Instant::now()).await? {
                    return Ok(());
                }
                next = input_rx.try_recv().ok();
            }
        }
    }

    fn render_frame(&self, frame: &mut Frame<'_>) -> crate::render::FrameLayoutMetrics {
        let metrics =
            render_oh_my_soup_frame_with_metrics(frame, &self.state, self.mouse.selection());
        if self.reduced_colors {
            reduce_to_256_colors(frame.buffer_mut());
        }
        metrics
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
