//! Interactive Terminal Session Runner (`InteractiveTuiSession` + RAII `TerminalGuard`)
//! driving 30–60 FPS `oh-my-soup` rendering, `/` slash-command completion, background
//! prompt submission, and `R16`-isolated physical keyboard approval resolution.

use std::{
    io::{self, Stdout},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use crossterm::{
    cursor::Show,
    event::{
        self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEvent, KeyEventKind,
        KeyModifiers, KeyboardEnhancementFlags, PopKeyboardEnhancementFlags,
        PushKeyboardEnhancementFlags,
    },
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use oms_contracts::{EngineEvent, ExecutionContextScope, TurnId};
use ratatui::{Terminal, backend::CrosstermBackend};
use thiserror::Error;
use tokio::{
    sync::{mpsc, mpsc::error::TrySendError},
    time::MissedTickBehavior,
};

use crate::{
    app::{ApprovalModalSelection, NoticeLevel, SlashCommandEffect, TuiAppState, UiChromeConfig},
    approval::{
        ApprovalChannelError, ApprovalChoice, ApprovalDismissReason, ApprovalLifecycleEvent,
        TrustedApprovalDriver,
    },
    render::render_oh_my_soup_frame,
    theme::ThinkingEffort,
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

/// RAII terminal mode guard entering raw mode, alternate screen, bracketed paste, and
/// best-effort Kitty keyboard enhancement on creation, and unconditionally restoring
/// everything on `restore()` or `Drop` (including panics).
pub struct TerminalGuard {
    active: bool,
    keyboard_enhanced: bool,
}

impl TerminalGuard {
    /// Enter raw mode, switch `stdout` to the alternate screen buffer, enable bracketed paste,
    /// and push `DISAMBIGUATE_ESCAPE_CODES` when the terminal advertises keyboard enhancement.
    #[expect(
        clippy::let_underscore_must_use,
        reason = "best-effort cleanup; the original setup error is the one returned"
    )]
    pub fn enter() -> io::Result<Self> {
        enable_raw_mode()?;
        let mut stdout = io::stdout();
        if let Err(err) = execute!(stdout, EnterAlternateScreen, EnableBracketedPaste) {
            let _ = execute!(stdout, DisableBracketedPaste, LeaveAlternateScreen, Show);
            let _ = disable_raw_mode();
            return Err(err);
        }
        let keyboard_enhanced = if env_supports_kitty_keyboard_enhancement() {
            execute!(
                stdout,
                PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
            )
            .is_ok()
        } else {
            false
        };
        Ok(Self {
            active: true,
            keyboard_enhanced,
        })
    }

    /// Explicitly restore terminal state early before `Drop`.
    pub fn restore(&mut self) -> io::Result<()> {
        if !self.active {
            return Ok(());
        }
        self.active = false;
        let mut stdout = io::stdout();
        let kb_res = if self.keyboard_enhanced {
            self.keyboard_enhanced = false;
            execute!(stdout, PopKeyboardEnhancementFlags)
        } else {
            Ok(())
        };
        let screen_res = execute!(stdout, DisableBracketedPaste, LeaveAlternateScreen, Show);
        let raw_res = disable_raw_mode();
        kb_res.and(screen_res).and(raw_res)
    }
}

impl Drop for TerminalGuard {
    #[expect(
        clippy::let_underscore_must_use,
        reason = "Drop cannot report errors; every restore step is attempted best-effort"
    )]
    fn drop(&mut self) {
        if self.active {
            self.active = false;
            let mut stdout = io::stdout();
            if self.keyboard_enhanced {
                self.keyboard_enhanced = false;
                let _ = execute!(stdout, PopKeyboardEnhancementFlags);
            }
            let _ = execute!(stdout, DisableBracketedPaste, LeaveAlternateScreen, Show);
            let _ = disable_raw_mode();
        }
    }
}

/// Host terminal input event pumped into [`InteractiveTuiSession`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalInputEvent {
    Key(KeyEvent),
    Paste(String),
    Resize(u16, u16),
}

/// Unified FIFO request sent from [`InteractiveTuiSession`] to a background runtime worker (`H6`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkerRequest {
    Prompt(String),
    Command(String),
}

/// Normalize and sanitize bracketed-paste text (`H4`):
/// - Normalizes `\r\n` and `\r` to `\n`
/// - Strips ANSI escapes, Unicode Bidi controls, and C0/C1 control characters other than `\n` and `\t`
/// - Expands `\t` to 4 spaces so terminal cell widths match `unicode-width`
pub fn sanitize_pasted_text(raw: &str) -> String {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let sanitized = sanitize_terminal_text(&normalized);
    sanitized.replace('\t', "    ")
}

/// Action produced by translating a physical terminal [`KeyEvent`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyDispatchOutcome {
    /// State updated locally; redraw frame.
    None,
    /// User submitted a prompt string (`PromptSubmit(String)`).
    PromptSubmit(String),
    /// User invoked a slash command delegated to the live runtime worker.
    RuntimeCommand(String),
    /// Operator answered the active approval dialog from the physical keyboard (`R16`).
    TrustedApproval {
        approval_id: String,
        choice: ApprovalChoice,
    },
    /// Operator requested session exit (`Ctrl+C`, `Ctrl+Q`, or `/quit`).
    Quit,
}

/// Translate a physical [`KeyEvent`] into [`TuiAppState`] mutations and [`KeyDispatchOutcome`]s.
pub fn dispatch_terminal_key(state: &mut TuiAppState, key: KeyEvent) -> KeyDispatchOutcome {
    dispatch_terminal_key_inner(state, key, false)
}

fn dispatch_terminal_key_inner(
    state: &mut TuiAppState,
    key: KeyEvent,
    delegate_runtime_slash: bool,
) -> KeyDispatchOutcome {
    if key.kind == KeyEventKind::Release {
        return KeyDispatchOutcome::None;
    }

    state.enable_oh_my_soup();

    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);

    // 1. Global exit & expand toggles
    if ctrl && matches!(key.code, KeyCode::Char('c' | 'C' | 'q' | 'Q')) {
        return KeyDispatchOutcome::Quit;
    }
    if ctrl && matches!(key.code, KeyCode::Char('o' | 'O')) {
        state.toggle_expanded();
        return KeyDispatchOutcome::None;
    }

    // 2. Active Dock Approval Dialog intercepts physical keyboard input (`R16`)
    if let Some(modal) = state.approval_modal.clone() {
        let approval_id = modal.request.approval_id.clone();
        let scope = ExecutionContextScope::Session {
            session_id: modal.request.binding.session_id,
            branch_id: modal.request.binding.branch_id,
        };
        match key.code {
            KeyCode::Up | KeyCode::Char('k') if !ctrl => {
                state.approval_select_prev();
                return KeyDispatchOutcome::None;
            }
            KeyCode::Down | KeyCode::Char('j') if !ctrl => {
                state.approval_select_next();
                return KeyDispatchOutcome::None;
            }
            KeyCode::PageUp => {
                state.approval_page_up();
                return KeyDispatchOutcome::None;
            }
            KeyCode::PageDown => {
                state.approval_page_down();
                return KeyDispatchOutcome::None;
            }
            KeyCode::Char('y' | 'Y') if !ctrl => {
                state.clear_approval_modal();
                return KeyDispatchOutcome::TrustedApproval {
                    approval_id,
                    choice: ApprovalChoice::ApproveOnce,
                };
            }
            KeyCode::Char('s' | 'S') if !ctrl => {
                state.clear_approval_modal();
                return KeyDispatchOutcome::TrustedApproval {
                    approval_id,
                    choice: ApprovalChoice::ApproveForScope { scope },
                };
            }
            KeyCode::Char('n' | 'N') | KeyCode::Esc => {
                state.clear_approval_modal();
                return KeyDispatchOutcome::TrustedApproval {
                    approval_id,
                    choice: ApprovalChoice::Deny {
                        reason: "operator denied in interactive TUI".to_owned(),
                        hard_denial: false,
                    },
                };
            }
            KeyCode::Enter | KeyCode::Char('m' | 'M')
                if key.code == KeyCode::Enter || (ctrl && !alt) =>
            {
                let choice = match modal.selected {
                    ApprovalModalSelection::ApproveOnce => ApprovalChoice::ApproveOnce,
                    ApprovalModalSelection::ApproveForScope => {
                        ApprovalChoice::ApproveForScope { scope }
                    }
                    ApprovalModalSelection::Deny => ApprovalChoice::Deny {
                        reason: "operator selected Deny in interactive TUI".to_owned(),
                        hard_denial: false,
                    },
                };
                state.clear_approval_modal();
                return KeyDispatchOutcome::TrustedApproval {
                    approval_id,
                    choice,
                };
            }
            _ => return KeyDispatchOutcome::None,
        }
    }

    // 3. Global effort cycling (`H31`) & transcript scrolling
    if key.code == KeyCode::BackTab {
        let next = state.chrome.thinking_effort.cycle_next();
        if delegate_runtime_slash {
            return KeyDispatchOutcome::RuntimeCommand(format!("/model {}", next.as_str()));
        }
        state.chrome.thinking_effort = next;
        return KeyDispatchOutcome::None;
    }
    if key.code == KeyCode::PageUp {
        state.scroll_up(8);
        return KeyDispatchOutcome::None;
    }
    if key.code == KeyCode::PageDown {
        state.scroll_down(8);
        return KeyDispatchOutcome::None;
    }

    // 4. Active `/` Slash-Command Completion Popup navigation
    if state.composer.is_slash_popup_open() {
        match key.code {
            KeyCode::Up => {
                state.composer.popup_up();
                return KeyDispatchOutcome::None;
            }
            KeyCode::Down => {
                state.composer.popup_down();
                return KeyDispatchOutcome::None;
            }
            KeyCode::Tab => {
                state.composer.popup_tab_complete();
                return KeyDispatchOutcome::None;
            }
            KeyCode::Esc => {
                state.composer.dismiss_popup();
                return KeyDispatchOutcome::None;
            }
            KeyCode::Enter if !shift && !alt => {
                if let Some(resolved) = state.composer.popup_enter_accept() {
                    return apply_submitted_text(state, resolved, delegate_runtime_slash);
                }
                return KeyDispatchOutcome::None;
            }
            KeyCode::Char('m' | 'M') if ctrl && !alt => {
                if let Some(resolved) = state.composer.popup_enter_accept() {
                    return apply_submitted_text(state, resolved, delegate_runtime_slash);
                }
                return KeyDispatchOutcome::None;
            }
            _ => {}
        }
    }

    // 5. Multi-line Composer editing & submission (`H1`, `M2`, `M3`)
    match key.code {
        KeyCode::Enter if shift || alt => {
            state.composer.insert_newline();
            KeyDispatchOutcome::None
        }
        KeyCode::Enter => {
            let submitted = state.composer.take_submission();
            if submitted.trim().is_empty() {
                KeyDispatchOutcome::None
            } else {
                apply_submitted_text(state, submitted, delegate_runtime_slash)
            }
        }
        KeyCode::Backspace if ctrl || alt => {
            state.composer.delete_word_backward();
            KeyDispatchOutcome::None
        }
        KeyCode::Backspace | KeyCode::Char('\u{8}' | '\u{7f}') => {
            state.composer.backspace();
            KeyDispatchOutcome::None
        }
        KeyCode::Char('h' | 'H') if ctrl && !alt => {
            state.composer.backspace();
            KeyDispatchOutcome::None
        }
        KeyCode::Char('w' | 'W') if ctrl && !alt => {
            state.composer.delete_word_backward();
            KeyDispatchOutcome::None
        }
        KeyCode::Char('k' | 'K') if ctrl && !alt => {
            state.composer.kill_to_end();
            KeyDispatchOutcome::None
        }
        KeyCode::Char('j' | 'J') if ctrl && !alt => {
            state.composer.insert_newline();
            KeyDispatchOutcome::None
        }
        KeyCode::Char('m' | 'M') if ctrl && !alt => {
            let submitted = state.composer.take_submission();
            if submitted.trim().is_empty() {
                KeyDispatchOutcome::None
            } else {
                apply_submitted_text(state, submitted, delegate_runtime_slash)
            }
        }
        KeyCode::Delete => {
            state.composer.delete_char();
            KeyDispatchOutcome::None
        }
        KeyCode::Char('d' | 'D') if ctrl => {
            state.composer.delete_char();
            KeyDispatchOutcome::None
        }
        KeyCode::Char('a' | 'A') if ctrl => {
            state.composer.move_home();
            KeyDispatchOutcome::None
        }
        KeyCode::Char('e' | 'E') if ctrl => {
            state.composer.move_end();
            KeyDispatchOutcome::None
        }
        KeyCode::Char('u' | 'U') if ctrl => {
            state.composer.clear();
            KeyDispatchOutcome::None
        }
        KeyCode::Left => {
            state.composer.move_left();
            KeyDispatchOutcome::None
        }
        KeyCode::Right => {
            state.composer.move_right();
            KeyDispatchOutcome::None
        }
        KeyCode::Home => {
            state.composer.move_home();
            KeyDispatchOutcome::None
        }
        KeyCode::End => {
            state.composer.move_end();
            KeyDispatchOutcome::None
        }
        KeyCode::Up => {
            state.composer.history_prev();
            KeyDispatchOutcome::None
        }
        KeyCode::Down => {
            state.composer.history_next();
            KeyDispatchOutcome::None
        }
        KeyCode::Char(ch) if !ctrl && !alt => {
            if !ch.is_control() {
                state.composer.insert_char(ch);
            }
            KeyDispatchOutcome::None
        }
        _ => KeyDispatchOutcome::None,
    }
}

fn apply_submitted_text(
    state: &mut TuiAppState,
    raw: String,
    delegate_runtime_slash: bool,
) -> KeyDispatchOutcome {
    let trimmed = raw.trim();
    if trimmed.starts_with('/') {
        if delegate_runtime_slash {
            if TuiAppState::is_runtime_handled_slash_command(trimmed) {
                state.scroll_offset = 0;
                return KeyDispatchOutcome::RuntimeCommand(trimmed.to_owned());
            }
            // Also notify runtime on `/theme` and `/shape` after applying locally so user
            // preferences can be persisted cleanly.
            let cmd = trimmed
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            let effect = state.execute_slash_command(&raw);
            return match effect {
                SlashCommandEffect::Quit => KeyDispatchOutcome::Quit,
                SlashCommandEffect::Handled => {
                    if matches!(cmd.as_str(), "/theme" | "/shape") {
                        KeyDispatchOutcome::RuntimeCommand(format!(
                            "__pref:{}:{}",
                            state.chrome.theme_name,
                            state.chrome.composer_shape.as_str()
                        ))
                    } else {
                        KeyDispatchOutcome::None
                    }
                }
                SlashCommandEffect::NotASlashCommand => {
                    state.push_user_message(&raw);
                    state.scroll_offset = 0;
                    KeyDispatchOutcome::PromptSubmit(raw)
                }
            };
        }
        match state.execute_slash_command(&raw) {
            SlashCommandEffect::Quit => return KeyDispatchOutcome::Quit,
            SlashCommandEffect::Handled => return KeyDispatchOutcome::None,
            SlashCommandEffect::NotASlashCommand => {}
        }
    }
    state.push_user_message(&raw);
    state.scroll_offset = 0;
    KeyDispatchOutcome::PromptSubmit(raw)
}

/// Live background runtime event streamed into [`InteractiveTuiSession`].
#[derive(Debug, Clone)]
pub enum InteractiveRuntimeUpdate {
    /// Canonical `oms_contracts::EngineEvent` from `oms-runtime::SessionCoordinator`.
    Engine(EngineEvent),
    /// Streaming assistant thinking delta + incremental token count.
    ThinkingDelta {
        turn_id: TurnId,
        delta: String,
        tokens_delta: u64,
    },
    /// Token throughput & context usage telemetry update.
    Telemetry {
        tok_per_sec: Option<f64>,
        context_used_tokens: Option<u64>,
    },
    /// Live powerline chrome update (e.g., after `/model`, `/provider`, or `/mode`).
    ChromeUpdate {
        model_label: Option<String>,
        thinking_effort: Option<ThinkingEffort>,
        context_window_tokens: Option<u64>,
        status_label: Option<String>,
    },
    /// Inline sanitized notice card rendered in the transcript.
    Notice {
        level: NoticeLevel,
        code: String,
        message: String,
    },
}

/// Interactive terminal controller binding `TuiAppState`, `TrustedApprovalDriver` (`R16`),
/// background `PromptSubmit(String)` / `WorkerRequest` dispatch, and 30–60 FPS `EngineEvent` streaming.
pub struct InteractiveTuiSession {
    pub state: TuiAppState,
    approval_driver: TrustedApprovalDriver,
    update_rx: mpsc::Receiver<InteractiveRuntimeUpdate>,
    prompt_tx: mpsc::Sender<String>,
    runtime_command_tx: Option<mpsc::Sender<String>>,
    worker_request_tx: Option<mpsc::Sender<WorkerRequest>>,
    frame_interval: Duration,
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
            runtime_command_tx: None,
            worker_request_tx: None,
            frame_interval: Duration::from_millis(16), // ~60 FPS
        }
    }

    /// Attach a channel receiving runtime-handled slash commands (`/model`, `/provider`,
    /// `/tools`, `/memory`, `/beads`, `/board`, `/mode`, `/doctor`, etc.).
    pub fn with_runtime_command_tx(mut self, tx: mpsc::Sender<String>) -> Self {
        self.runtime_command_tx = Some(tx);
        self
    }

    /// Attach a unified FIFO [`WorkerRequest`] channel carrying both user prompts and
    /// runtime-handled slash commands in exact submission order (`H6`).
    pub fn with_worker_request_tx(mut self, tx: mpsc::Sender<WorkerRequest>) -> Self {
        self.worker_request_tx = Some(tx);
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
            }
        }
    }

    /// Handle bracketed paste input (`H4`), inserting normalized/sanitized text atomically into
    /// the composer without ever submitting on newlines or driving an active approval modal.
    pub fn handle_paste(&mut self, text: &str) {
        if self.state.approval_modal.is_some() {
            return;
        }
        self.state.enable_oh_my_soup();
        let clean = sanitize_pasted_text(text);
        if !clean.is_empty() {
            self.state.composer.insert_str(&clean);
        }
    }

    /// Process a single [`TerminalInputEvent`] (`Key`, `Paste`, or `Resize`).
    /// Returns `Ok(true)` when the session should exit.
    pub async fn handle_input_event(
        &mut self,
        event: TerminalInputEvent,
    ) -> Result<bool, InteractiveSessionError> {
        match event {
            TerminalInputEvent::Key(key) => self.handle_key_event(key).await,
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
    /// and `R16` trusted approval decisions without ever blocking the UI loop (`H5`/`H6`).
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
        let has_runtime_cmd = self.worker_request_tx.is_some() || self.runtime_command_tx.is_some();

        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let may_submit = matches!(key.code, KeyCode::Enter | KeyCode::BackTab)
            || (ctrl && !alt && matches!(key.code, KeyCode::Char('m' | 'M')));
        let snapshot = if may_submit {
            Some((
                self.state.composer.clone(),
                self.state.transcript.len(),
                self.state.scroll_offset,
            ))
        } else {
            None
        };

        match dispatch_terminal_key_inner(&mut self.state, key, has_runtime_cmd) {
            KeyDispatchOutcome::None => Ok(false),
            KeyDispatchOutcome::Quit => Ok(true),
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
                        if let Some((prev_composer, prev_len, prev_scroll)) = snapshot {
                            self.state.composer = prev_composer;
                            self.state.transcript.truncate(prev_len);
                            self.state.scroll_offset = prev_scroll;
                        }
                        self.state.push_notice(
                            NoticeLevel::Warning,
                            "QUEUE_FULL",
                            "Worker request queue is full; draft retained. Wait for the active turn to finish and retry.",
                        );
                        Ok(false)
                    }
                    Err(false) => {
                        if let Some((prev_composer, prev_len, prev_scroll)) = snapshot {
                            self.state.composer = prev_composer;
                            self.state.transcript.truncate(prev_len);
                            self.state.scroll_offset = prev_scroll;
                        }
                        Err(InteractiveSessionError::PromptChannelClosed)
                    }
                }
            }
            KeyDispatchOutcome::RuntimeCommand(cmd) => {
                let is_pref_sync = cmd.starts_with("__pref:");
                let send_res = if let Some(tx) = &self.worker_request_tx {
                    tx.try_send(WorkerRequest::Command(cmd))
                        .map_err(|err| match err {
                            TrySendError::Full(_) => true,
                            TrySendError::Closed(_) => false,
                        })
                } else if let Some(tx) = &self.runtime_command_tx {
                    tx.try_send(cmd).map_err(|err| match err {
                        TrySendError::Full(_) => true,
                        TrySendError::Closed(_) => false,
                    })
                } else {
                    Ok(())
                };
                match send_res {
                    Ok(()) => Ok(false),
                    Err(true) => {
                        if !is_pref_sync {
                            if let Some((prev_composer, prev_len, prev_scroll)) = snapshot {
                                self.state.composer = prev_composer;
                                self.state.transcript.truncate(prev_len);
                                self.state.scroll_offset = prev_scroll;
                            }
                            self.state.push_notice(
                                NoticeLevel::Warning,
                                "QUEUE_FULL",
                                "Worker request queue is full; command retained. Wait for the active turn to finish and retry.",
                            );
                        }
                        Ok(false)
                    }
                    Err(false) => {
                        if !is_pref_sync {
                            self.state.push_notice(
                                NoticeLevel::Warning,
                                "WORKER_CLOSED",
                                "Runtime worker channel is closed; command could not be delivered.",
                            );
                        }
                        Ok(false)
                    }
                }
            }
            KeyDispatchOutcome::TrustedApproval {
                approval_id,
                choice,
            } => {
                let sent = self
                    .approval_driver
                    .try_submit_trusted_key(approval_id, choice)?;
                if !sent {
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

    /// Run the interactive terminal session on the host TTY until `/quit` or `Ctrl+C`,
    /// restoring raw mode and alternate screen automatically via [`TerminalGuard`].
    pub async fn run_terminal(&mut self) -> Result<(), InteractiveSessionError> {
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

    /// Drive the non-blocking frame/key select loop against an explicit `Backend` and async key stream.
    ///
    /// Selects between `tokio::time::interval(self.frame_interval)` and incoming keys, draining
    /// all queued keys per frame without ever blocking the Tokio worker thread.
    pub async fn run_with_key_channel<B: ratatui::backend::Backend>(
        &mut self,
        terminal: &mut Terminal<B>,
        key_rx: &mut mpsc::Receiver<io::Result<KeyEvent>>,
    ) -> Result<(), InteractiveSessionError> {
        let mut ticker = tokio::time::interval(self.frame_interval);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);

        loop {
            let now = wall_clock_ms();
            self.drain_pending_updates(now);
            terminal.draw(|frame| render_oh_my_soup_frame(frame, &self.state))?;
            self.state.clamp_scroll_to_last_layout();

            tokio::select! {
                _ = ticker.tick() => {}
                maybe_key = key_rx.recv() => {
                    match maybe_key {
                        Some(Ok(key)) => {
                            if self.handle_key_event(key).await? {
                                return Ok(());
                            }
                        }
                        Some(Err(err)) => return Err(InteractiveSessionError::Io(err)),
                        None => return Ok(()),
                    }
                }
            }

            // Drain all queued key events accumulated for this frame without blocking.
            while let Ok(item) = key_rx.try_recv() {
                match item {
                    Ok(key) => {
                        if self.handle_key_event(key).await? {
                            return Ok(());
                        }
                    }
                    Err(err) => return Err(InteractiveSessionError::Io(err)),
                }
            }
        }
    }

    /// Drive the non-blocking frame/input select loop against an explicit `Backend` and
    /// [`TerminalInputEvent`] stream (`Key`, `Paste`, `Resize`).
    pub async fn run_with_input_channel<B: ratatui::backend::Backend>(
        &mut self,
        terminal: &mut Terminal<B>,
        input_rx: &mut mpsc::Receiver<io::Result<TerminalInputEvent>>,
    ) -> Result<(), InteractiveSessionError> {
        let mut ticker = tokio::time::interval(self.frame_interval);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);

        loop {
            let now = wall_clock_ms();
            self.drain_pending_updates(now);
            terminal.draw(|frame| render_oh_my_soup_frame(frame, &self.state))?;
            self.state.clamp_scroll_to_last_layout();

            tokio::select! {
                _ = ticker.tick() => {}
                maybe_ev = input_rx.recv() => {
                    match maybe_ev {
                        Some(Ok(ev)) => {
                            if self.handle_input_event(ev).await? {
                                return Ok(());
                            }
                        }
                        Some(Err(err)) => return Err(InteractiveSessionError::Io(err)),
                        None => return Ok(()),
                    }
                }
            }

            // Drain all queued input events accumulated for this frame without blocking.
            while let Ok(item) = input_rx.try_recv() {
                match item {
                    Ok(ev) => {
                        if self.handle_input_event(ev).await? {
                            return Ok(());
                        }
                    }
                    Err(err) => return Err(InteractiveSessionError::Io(err)),
                }
            }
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
            while !pump_stop.load(Ordering::Relaxed) {
                match event::poll(poll_timeout) {
                    Ok(true) => match event::read() {
                        Ok(Event::Key(key)) => {
                            if input_tx
                                .blocking_send(Ok(TerminalInputEvent::Key(key)))
                                .is_err()
                            {
                                break;
                            }
                        }
                        Ok(Event::Paste(text)) => {
                            if input_tx
                                .blocking_send(Ok(TerminalInputEvent::Paste(text)))
                                .is_err()
                            {
                                break;
                            }
                        }
                        Ok(Event::Resize(width, height)) => {
                            if input_tx
                                .blocking_send(Ok(TerminalInputEvent::Resize(width, height)))
                                .is_err()
                            {
                                break;
                            }
                        }
                        Ok(_) => {}
                        Err(err) => {
                            #[expect(
                                clippy::let_underscore_must_use,
                                reason = "the receiver is gone only when the session is shutting down"
                            )]
                            let _ = input_tx.blocking_send(Err(err));
                            break;
                        }
                    },
                    Ok(false) => {}
                    Err(err) => {
                        #[expect(
                            clippy::let_underscore_must_use,
                            reason = "the receiver is gone only when the session is shutting down"
                        )]
                        let _ = input_tx.blocking_send(Err(err));
                        break;
                    }
                }
            }
        });

        let loop_res = self.run_with_input_channel(terminal, &mut input_rx).await;

        stop_flag.store(true, Ordering::Relaxed);
        drop(input_rx);
        #[expect(
            clippy::let_underscore_must_use,
            reason = "shutdown join of the input pump; the event loop result is what the caller gets"
        )]
        let _ = pump_handle.await;
        loop_res
    }
}

/// Non-blocking check for terminal emulators known to support Kitty keyboard enhancement
/// (`DISAMBIGUATE_ESCAPE_CODES`). Avoids `crossterm::terminal::supports_keyboard_enhancement()`,
/// which issues a synchronous `CSI ? u` probe that stalls startup for ~2s and consumes early
/// keystrokes on PTYs, SSH sessions, and terminals that do not answer DA1/Kitty queries.
fn env_supports_kitty_keyboard_enhancement() -> bool {
    if std::env::var_os("TMUX").is_some() || std::env::var_os("STY").is_some() {
        return false;
    }
    if std::env::var_os("KITTY_WINDOW_ID").is_some()
        || std::env::var_os("GHOSTTY_RESOURCES_DIR").is_some()
        || std::env::var_os("WEZTERM_EXECUTABLE").is_some()
    {
        return true;
    }
    if let Ok(term_prog) = std::env::var("TERM_PROGRAM") {
        if matches!(
            term_prog.as_str(),
            "ghostty" | "WezTerm" | "iTerm.app" | "rio"
        ) {
            return true;
        }
    }
    if let Ok(term) = std::env::var("TERM") {
        let low = term.to_ascii_lowercase();
        if low.contains("kitty")
            || low.contains("ghostty")
            || low.contains("wezterm")
            || low == "foot"
            || low.starts_with("foot-")
        {
            return true;
        }
    }
    false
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
