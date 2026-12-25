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
use oms_contracts::{HostUiRequest, RunId};
use ratatui::{Frame, Terminal, TerminalOptions, Viewport, backend::CrosstermBackend};
use thiserror::Error;
use tokio::{
    sync::{mpsc, mpsc::error::TrySendError, watch},
    time::MissedTickBehavior,
};

use super::{
    answer_guard::{AnswerGuard, SETTLE_TIME},
    clipboard,
    external_editor::{
        EditorSignalShield, ExternalEditorActiveGuard, ExternalEditorTracker,
        run_external_editor_with_shield,
    },
    guard::{TerminalGuard, env_lacks_true_color},
    host_ui_keys::{HostUiKey, HostUiKeyKind, host_ui_key},
    input_pump::pump_terminal_input,
    keys::{KeyDispatchOutcome, dispatch_terminal_key_inner},
    messages::{InteractiveRuntimeUpdate, TerminalInputEvent, WorkerRequest},
    overlay_keys::{PanelEffect, effect_on_overlay, type_into_filter},
};
use crate::{
    actions::{TuiAction, resolve_external_editor},
    app::{NoticeLevel, TuiAppState, UiChromeConfig},
    approval::{ApprovalChannelError, TrustedApprovalDriver, UntrustedFrontendUiHandle},
    composer::{ComposerEditor, PendingSecretPaste, scan_pasted_secrets},
    keybindings::KeyActionId,
    overlay::{HostUiDialogState, Overlay, SettingChange},
    render::{
        RenderedHyperlink, reduce_to_256_colors, render_oh_my_soup_frame_with_metrics,
        write_osc8_hyperlinks,
    },
    settings::SettingKey,
    steering::SteeringQueue,
    terminal_caps::ViewportMode,
    theme::{OmsTheme, ThinkingEffort},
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

/// Callback writing visible OSC 8 hyperlinks directly to the host terminal after a frame draw.
type TerminalHyperlinkWriter =
    fn(&[RenderedHyperlink], &OmsTheme, bool, Option<(u16, u16)>) -> io::Result<()>;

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
    /// Emits OSC 8 hyperlinks directly to the terminal after ratatui paints a frame.
    pub(super) terminal_hyperlinks: Option<TerminalHyperlinkWriter>,
    frame_interval: Duration,
    /// Whether the terminal knows only 256 colors.
    reduced_colors: bool,
    /// Whether the next frame must clear the terminal buffer (`Alt+L` or external editor resume).
    needs_full_redraw: bool,
    /// Whether this session owns `TerminalGuard` / stdin pumping and handles `Ctrl+G` suspend/resume.
    owns_terminal_lifecycle: bool,
    /// Draft captured when `Ctrl+G` requests suspending the terminal to invoke `$EDITOR`.
    pending_external_editor: Option<String>,
    /// Shared flag & grace-window tracker active while an external `$EDITOR` runs (`Ctrl+G`).
    external_editor_tracker: ExternalEditorTracker,
    pub(super) answer_guard: AnswerGuard,
}

/// What a key can change before it turns out that its request cannot be delivered.
struct BeforeKey {
    composer: ComposerEditor,
    steering_queue: SteeringQueue,
    transcript_len: usize,
    scroll_offset: usize,
    overlay: Option<Overlay>,
    model_label: String,
    thinking_effort: ThinkingEffort,
}

/// Pending non-security `HostUiRequest` state captured before key dispatch so a full
/// `UntrustedFrontendUiHandle` channel can restore the dialog cleanly without dropping responses.
struct PendingHostUiSnapshot {
    request: HostUiRequest,
    dialog: HostUiDialogState,
    status_label: String,
}

/// Reason [`InteractiveTuiSession::run_frames`] exited the active draw loop.
enum FrameLoopExit {
    Quit,
    OpenExternalEditor(String),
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
            terminal_hyperlinks: None,
            frame_interval: Duration::from_millis(16), // ~60 FPS
            reduced_colors: false,
            needs_full_redraw: false,
            owns_terminal_lifecycle: false,
            pending_external_editor: None,
            external_editor_tracker: ExternalEditorTracker::default(),
            answer_guard: AnswerGuard::new(SETTLE_TIME),
        }
    }

    /// Shared flag set to `true` while the terminal is suspended for an external `$EDITOR`
    /// invocation (`Ctrl+G`) and for a brief post-exit grace window after raw mode resumes.
    ///
    /// Hosts listening for `SIGINT` / `SIGQUIT` can check this flag so signals sent to the
    /// foreground editor do not terminate the parent TUI session.
    pub fn external_editor_active_flag(&self) -> Arc<AtomicBool> {
        self.external_editor_tracker.flag()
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
    /// - Pastes containing detected secrets open the redacted confirmation prompt.
    /// - Large pastes (`> 10` lines or `> 1,000` chars) auto-collapse into editable `[Paste #N]`
    ///   chips unless `Ctrl+Shift+V` armed raw paste.
    pub fn handle_paste(&mut self, text: &str) {
        if self.state.approval_modal.is_some() {
            return;
        }
        self.state.enable_oh_my_soup();
        let clean = sanitize_pasted_text(text);
        if self.state.has_active_overlay() {
            type_into_filter(&mut self.state, &clean);
            return;
        }
        if self.state.open_host_ui_dialog().is_some() {
            if matches!(
                self.state.dock.pending_host_ui,
                Some(HostUiRequest::PromptInput { .. })
            ) {
                self.state.host_ui_dialog.push_str(&clean);
            }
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
                let blocked_host_ui =
                    self.state.open_host_ui_dialog().is_some() && !self.is_host_ui_input_key(key);
                if self.state.approval_modal.is_some() || acts || blocked_host_ui {
                    return Ok(false);
                }
                self.handle_key_event(key).await
            }
            TerminalInputEvent::BurstKey(key) => {
                let blocked_host_ui =
                    self.state.open_host_ui_dialog().is_some() && !self.is_host_ui_input_key(key);
                if self.state.approval_modal.is_some() || blocked_host_ui {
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

    /// Whether `key` edits text inside an open `PromptInput` `HostUiRequest` dialog rather than
    /// submitting or dismissing it.
    fn is_host_ui_input_key(&self, key: KeyEvent) -> bool {
        self.state
            .dock
            .pending_host_ui
            .as_ref()
            .and_then(|request| host_ui_key(request, key))
            .map(HostUiKey::kind)
            == Some(HostUiKeyKind::Input)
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
        let awaiting_session_delete = matches!(
            self.state.overlay(),
            Some(Overlay::Sessions(picker)) if picker.pending_delete().is_some()
        );
        let may_submit = ctrl
            || alt
            || awaiting_session_delete
            || matches!(self.state.overlay(), Some(Overlay::Btw(_)))
            || matches!(
                key.code,
                KeyCode::Enter
                    | KeyCode::BackTab
                    | KeyCode::Esc
                    | KeyCode::Delete
                    | KeyCode::F(2 | 5)
            )
            || self
                .state
                .keybindings
                .matches(KeyActionId::TuiInputSubmit, key)
            || self
                .state
                .keybindings
                .matches(KeyActionId::AppThinkingCycle, key)
            || self
                .state
                .keybindings
                .matches(KeyActionId::AppInterrupt, key)
            || self
                .state
                .keybindings
                .matches(KeyActionId::AppMessageSteer, key)
            || self
                .state
                .keybindings
                .matches(KeyActionId::AppMessageFollowUp, key)
            || self
                .state
                .keybindings
                .matches(KeyActionId::AppMessageDequeue, key);
        let before = may_submit.then(|| BeforeKey {
            composer: self.state.composer.clone(),
            steering_queue: self.state.steering_queue.clone(),
            transcript_len: self.state.transcript.len(),
            scroll_offset: self.state.scroll_offset,
            overlay: self.state.overlay().cloned(),
            model_label: self.state.chrome.model_label.clone(),
            thinking_effort: self.state.chrome.thinking_effort,
        });

        let open_prompt = self.state.approval_modal.clone();
        let open_host_ui =
            self.state
                .dock
                .pending_host_ui
                .clone()
                .map(|request| PendingHostUiSnapshot {
                    request,
                    dialog: self.state.host_ui_dialog.clone(),
                    status_label: self.state.dock.status_label.clone(),
                });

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
                self.dispatch_tui_action(action, before, open_host_ui);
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

    fn dispatch_tui_action(
        &mut self,
        action: TuiAction,
        before: Option<BeforeKey>,
        open_host_ui: Option<PendingHostUiSnapshot>,
    ) {
        // R16: HostUiResponded routes STRICTLY through UntrustedFrontendUiHandle and NEVER
        // forwards or duplicates onto worker_request_tx.
        if let TuiAction::HostUiResponded(response) = action {
            match &self.untrusted_ui_handle {
                Some(handle) => match handle.try_submit_host_ui_response(response) {
                    Ok(true) => {}
                    Ok(false) => {
                        if let Some(prev) = open_host_ui {
                            self.state.dock.pending_host_ui = Some(prev.request);
                            self.state.host_ui_dialog = prev.dialog;
                            self.state.dock.status_label = prev.status_label;
                        }
                        self.state.push_notice(
                            NoticeLevel::Warning,
                            "HOST_UI_QUEUE_FULL",
                            "Host UI response channel is full; dialog retained. Retry your response.",
                        );
                    }
                    Err(
                        ApprovalChannelError::ChannelClosed
                        | ApprovalChannelError::UntrustedChannelRejected,
                    ) => {
                        self.state.push_notice(
                            NoticeLevel::Warning,
                            "HOST_UI_CLOSED",
                            "Host UI response channel is closed; response was not delivered.",
                        );
                    }
                },
                None => {
                    self.state.push_notice(
                        NoticeLevel::Warning,
                        "HOST_UI_UNCONNECTED",
                        "Host UI response channel is not connected; response was not delivered.",
                    );
                }
            }
            return;
        }
        if matches!(action, TuiAction::RedrawScreen) {
            self.state.invalidate_render_cache();
            self.needs_full_redraw = true;
            return;
        }
        if let TuiAction::OpenExternalEditor { ref draft } = action {
            if self.owns_terminal_lifecycle {
                self.pending_external_editor = Some(draft.clone());
                return;
            }
        }
        if matches!(action, TuiAction::PastedSecretDecision { .. }) {
            if let Some(tx) = &self.worker_request_tx {
                #[expect(
                    clippy::let_underscore_must_use,
                    reason = "best-effort audit notice after local secret-paste choice"
                )]
                let _ = tx.try_send(WorkerRequest::Action(action));
            }
            return;
        }
        let Some(tx) = &self.worker_request_tx else {
            self.undo_key(before);
            self.state.push_notice(
                NoticeLevel::Warning,
                "WORKER_UNCONNECTED",
                "No runtime worker is connected; action could not be handled.",
            );
            return;
        };
        match tx.try_send(WorkerRequest::Action(action)) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                self.undo_key(before);
                self.state.push_notice(
                    NoticeLevel::Warning,
                    "QUEUE_FULL",
                    "Worker request queue is full; action was not applied. Wait for the active turn to finish and retry.",
                );
            }
            Err(TrySendError::Closed(_)) => {
                self.undo_key(before);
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
            self.state.steering_queue = before.steering_queue;
            self.state.truncate_transcript(before.transcript_len);
            self.state.scroll_offset = before.scroll_offset;
            self.state.restore_overlay(before.overlay);
            self.state.chrome.model_label = before.model_label;
            self.state.chrome.thinking_effort = before.thinking_effort;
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

    /// Enable or disable direct OSC 8 hyperlink writes according to probed terminal capabilities.
    pub fn configure_terminal_hyperlinks(
        &mut self,
        caps: &crate::terminal_caps::TerminalCapabilities,
    ) {
        self.terminal_hyperlinks = caps
            .osc8_hyperlinks
            .then_some(write_osc8_hyperlinks_to_stdout);
    }

    /// Whether direct OSC 8 hyperlink emission is currently enabled on this session.
    pub const fn terminal_hyperlinks_enabled(&self) -> bool {
        self.terminal_hyperlinks.is_some()
    }

    /// Run the interactive terminal session on the host TTY until `/quit` or `Ctrl+C`,
    /// restoring raw mode and alternate screen automatically via [`TerminalGuard`], and suspending
    /// terminal ownership cleanly during `Ctrl+G` external `$EDITOR` invocations.
    pub async fn run_terminal(&mut self) -> Result<(), InteractiveSessionError> {
        let caps = crate::terminal_caps::TerminalCapabilities::probe_from_env();
        self.reduced_colors = env_lacks_true_color();
        self.terminal_clipboard = Some(clipboard::write_to_terminal);
        self.configure_terminal_hyperlinks(&caps);
        let prev_lifecycle = std::mem::replace(&mut self.owns_terminal_lifecycle, true);

        let mut editor_guard: Option<ExternalEditorActiveGuard> = None;
        let mut signal_shield: Option<EditorSignalShield> = None;

        let result = loop {
            let viewport_mode = self.state.chrome.viewport_mode;
            let mut guard = TerminalGuard::enter_with_mode(viewport_mode)?;
            // Raw mode is restored: drop the editor guard to start the post-exit grace window
            // and release the signal shield.
            drop(editor_guard.take());
            let _ = signal_shield.take();
            let backend = CrosstermBackend::new(io::stdout());
            let terminal_rows = crossterm::terminal::size().map_or(24, |(_, rows)| rows);
            let mut terminal: Terminal<CrosstermBackend<Stdout>> =
                create_terminal_for_viewport(backend, viewport_mode, terminal_rows)?;

            let next_step = loop {
                match self.event_loop(&mut terminal).await {
                    Ok(FrameLoopExit::Quit) => break Ok(None),
                    Ok(FrameLoopExit::OpenExternalEditor(draft)) => {
                        // Arm Unix SIGINT/SIGQUIT shielding BEFORE leaving raw mode. If arming
                        // fails, stay in raw mode, warn the operator, and do not launch the editor.
                        match EditorSignalShield::arm() {
                            Ok(shield) => break Ok(Some((draft, shield))),
                            Err(err) => {
                                self.state.push_notice(
                                    NoticeLevel::Warning,
                                    "EDITOR",
                                    format!(
                                        "External editor aborted: failed to install signal shield: {err}"
                                    ),
                                );
                                self.needs_full_redraw = true;
                            }
                        }
                    }
                    Err(err) => break Err(err),
                }
            };
            #[expect(
                clippy::let_underscore_must_use,
                reason = "best-effort; guard.restore() shows the cursor again and reports its result"
            )]
            let _ = terminal.show_cursor();

            match next_step {
                Ok(None) => {
                    guard.restore()?;
                    break Ok(());
                }
                Ok(Some((draft, mut shield))) => {
                    editor_guard = Some(self.external_editor_tracker.enter());
                    guard.restore()?;
                    let editor_cmd = resolve_external_editor();
                    let edit_res =
                        run_external_editor_with_shield(editor_cmd, draft, &mut shield).await;
                    signal_shield = Some(shield);
                    match edit_res {
                        Ok(edited) => self.state.composer.apply_external_edit(edited),
                        Err(err) => {
                            self.state.push_notice(
                                NoticeLevel::Warning,
                                "EDITOR",
                                format!("External editor failed: {err}"),
                            );
                        }
                    }
                    self.state.invalidate_render_cache();
                    self.needs_full_redraw = true;
                }
                Err(err) => {
                    #[expect(
                        clippy::let_underscore_must_use,
                        reason = "return the primary loop error after attempting terminal restore"
                    )]
                    let _ = guard.restore();
                    break Err(err);
                }
            }
        };

        drop(editor_guard);
        let _ = signal_shield.take();
        self.external_editor_tracker.clear_now();
        self.owns_terminal_lifecycle = prev_lifecycle;
        result
    }

    /// Drive the frame loop like [`Self::run_with_input_channel`], with keys as the only input.
    pub async fn run_with_key_channel<B: ratatui::backend::Backend>(
        &mut self,
        terminal: &mut Terminal<B>,
        key_rx: &mut mpsc::Receiver<io::Result<KeyEvent>>,
    ) -> Result<(), InteractiveSessionError> {
        let _ = self
            .run_frames(terminal, key_rx, TerminalInputEvent::Key)
            .await?;
        Ok(())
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
        let _ = self
            .run_frames(terminal, input_rx, std::convert::identity)
            .await?;
        Ok(())
    }

    /// Drive the frame loop against an explicit `Backend` and input stream while handling `Ctrl+G`
    /// external-editor suspend/edit/resume cycles via `suspend_and_edit`.
    pub async fn run_with_external_editor_handler<B, F>(
        &mut self,
        terminal: &mut Terminal<B>,
        input_rx: &mut mpsc::Receiver<io::Result<TerminalInputEvent>>,
        mut suspend_and_edit: F,
    ) -> Result<(), InteractiveSessionError>
    where
        B: ratatui::backend::Backend,
        F: FnMut(String) -> io::Result<String>,
    {
        let prev_lifecycle = std::mem::replace(&mut self.owns_terminal_lifecycle, true);
        let result = loop {
            match self
                .run_frames(terminal, input_rx, std::convert::identity)
                .await
            {
                Ok(FrameLoopExit::Quit) => break Ok(()),
                Ok(FrameLoopExit::OpenExternalEditor(draft)) => {
                    let _editor_guard = self.external_editor_tracker.enter();
                    match suspend_and_edit(draft) {
                        Ok(edited) => {
                            self.state.composer.apply_external_edit(edited);
                            self.state.invalidate_render_cache();
                            self.needs_full_redraw = true;
                        }
                        Err(err) => {
                            self.state.push_notice(
                                NoticeLevel::Warning,
                                "EDITOR",
                                format!("External editor failed: {err}"),
                            );
                            self.needs_full_redraw = true;
                        }
                    }
                }
                Err(err) => break Err(err),
            }
        };
        self.external_editor_tracker.clear_now();
        self.owns_terminal_lifecycle = prev_lifecycle;
        result
    }

    /// Selects between `tokio::time::interval(self.frame_interval)` and incoming events, draining
    /// all queued events per frame without ever blocking the Tokio worker thread.
    async fn run_frames<B: ratatui::backend::Backend, E>(
        &mut self,
        terminal: &mut Terminal<B>,
        input_rx: &mut mpsc::Receiver<io::Result<E>>,
        to_event: fn(E) -> TerminalInputEvent,
    ) -> Result<FrameLoopExit, InteractiveSessionError> {
        let mut ticker = tokio::time::interval(self.frame_interval);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);

        loop {
            let now = wall_clock_ms();
            self.drain_pending_updates(now);
            if std::mem::take(&mut self.needs_full_redraw) {
                terminal.clear()?;
            }
            let mut metrics = crate::render::FrameLayoutMetrics::default();
            let area = terminal
                .draw(|frame| {
                    metrics = self.render_frame(frame);
                })?
                .area;
            if !metrics.hyperlinks.is_empty() {
                if let Some(emit_links) = self.terminal_hyperlinks {
                    let theme = self.state.chrome.resolved_theme();
                    emit_links(
                        &metrics.hyperlinks,
                        &theme,
                        self.reduced_colors,
                        metrics.cursor_pos,
                    )?;
                }
            }
            self.state.clamp_scroll_to_last_layout();
            self.frame_drawn(area, Instant::now());

            let mut next = tokio::select! {
                _ = ticker.tick() => input_rx.try_recv().ok(),
                received = input_rx.recv() => match received {
                    Some(item) => Some(item),
                    None => return Ok(FrameLoopExit::Quit),
                },
            };
            while let Some(item) = next {
                if self.receive(to_event(item?), Instant::now()).await? {
                    return Ok(FrameLoopExit::Quit);
                }
                if let Some(draft) = self.pending_external_editor.take() {
                    return Ok(FrameLoopExit::OpenExternalEditor(draft));
                }
                next = input_rx.try_recv().ok();
            }
        }
    }

    fn render_frame(&self, frame: &mut Frame<'_>) -> crate::render::FrameLayoutMetrics {
        let metrics = render_oh_my_soup_frame_with_metrics(frame, &self.state);
        if self.reduced_colors {
            reduce_to_256_colors(frame.buffer_mut());
        }
        metrics
    }

    async fn event_loop(
        &mut self,
        terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    ) -> Result<FrameLoopExit, InteractiveSessionError> {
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

        let loop_res = self
            .run_frames(terminal, &mut input_rx, std::convert::identity)
            .await;

        stop_flag.store(true, Ordering::Relaxed);
        drop(input_rx);
        // If the thread broke down, the loop only saw that no more input comes, as after a quit.
        let pumped = pump_handle
            .await
            .map_err(|error| io::Error::other(format!("reading the terminal failed: {error}")));
        let exit = loop_res?;
        pumped?;
        Ok(exit)
    }
}

fn write_osc8_hyperlinks_to_stdout(
    links: &[RenderedHyperlink],
    theme: &OmsTheme,
    reduced_colors: bool,
    restore_cursor: Option<(u16, u16)>,
) -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    write_osc8_hyperlinks(&mut stdout, links, theme, reduced_colors, restore_cursor)
}

/// Compute [`TerminalOptions`] for `viewport_mode`, preserving primary terminal scrollback in
/// [`ViewportMode::Inline`] by selecting a bounded inline viewport height.
pub(super) fn terminal_options_for_viewport(
    viewport_mode: ViewportMode,
    terminal_rows: u16,
) -> TerminalOptions {
    match viewport_mode {
        ViewportMode::Fullscreen => TerminalOptions {
            viewport: Viewport::Fullscreen,
        },
        ViewportMode::Inline => {
            let max_rows = terminal_rows.max(1);
            let inline_height = (max_rows / 2).clamp(8, 24).min(max_rows);
            TerminalOptions {
                viewport: Viewport::Inline(inline_height),
            }
        }
    }
}

/// Construct a [`Terminal`] configured for `viewport_mode`. Only [`ViewportMode::Fullscreen`]
/// clears the full screen buffer on startup; [`ViewportMode::Inline`] preserves existing primary
/// terminal scrollback history above the inline viewport.
pub(super) fn create_terminal_for_viewport<B: ratatui::backend::Backend>(
    backend: B,
    viewport_mode: ViewportMode,
    terminal_rows: u16,
) -> io::Result<Terminal<B>> {
    let options = terminal_options_for_viewport(viewport_mode, terminal_rows);
    let mut terminal = Terminal::with_options(backend, options)?;
    if viewport_mode == ViewportMode::Fullscreen {
        terminal.clear()?;
    }
    Ok(terminal)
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
