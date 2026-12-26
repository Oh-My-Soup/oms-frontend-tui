//! Host TTY lifecycle for [`InteractiveTuiSession`]: entering/restoring [`TerminalGuard`],
//! suspending for `Ctrl+G` external `$EDITOR` invocations, inline-viewport exit/clear handling,
//! and stdin input pumping.

use std::{
    io::{self, Stdout},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use ratatui::{Terminal, backend::CrosstermBackend};
use tokio::sync::mpsc;

use super::{
    clipboard,
    external_editor::{
        EditorSignalShield, ExternalEditorActiveGuard, run_external_editor_with_shield,
    },
    guard::{
        TerminalGuard, create_terminal_for_viewport, env_lacks_true_color,
        move_cursor_below_inline_viewport,
    },
    input_pump::pump_terminal_input,
    messages::TerminalInputEvent,
    session::{FrameLoopExit, InteractiveSessionError, InteractiveTuiSession},
};
use crate::{
    actions::resolve_external_editor,
    app::NoticeLevel,
    render::{RenderedHyperlink, write_osc8_hyperlinks},
    terminal_caps::ViewportMode,
    theme::OmsTheme,
};

impl InteractiveTuiSession {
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
        self.run_terminal_from(TerminalGuard::enter_with_mode).await
    }

    /// [`Self::run_terminal`] on the terminal that `enter` takes over, at the start and after each
    /// external editor.
    pub(super) async fn run_terminal_from(
        &mut self,
        enter: fn(ViewportMode) -> io::Result<TerminalGuard>,
    ) -> Result<(), InteractiveSessionError> {
        let caps = crate::terminal_caps::TerminalCapabilities::probe_from_env();
        self.reduced_colors = env_lacks_true_color();
        self.terminal_clipboard = Some(clipboard::write_to_terminal);
        self.configure_terminal_hyperlinks(&caps);
        let prev_lifecycle = std::mem::replace(&mut self.owns_terminal_lifecycle, true);
        let result = self.alternate_with_editor(enter).await;
        self.external_editor_tracker.clear_now();
        self.owns_terminal_lifecycle = prev_lifecycle;
        result
    }

    /// Hold the terminal until the session ends, except while an external editor runs. It can return
    /// early with an error, so the caller resets what it has set for this time.
    async fn alternate_with_editor(
        &mut self,
        enter: fn(ViewportMode) -> io::Result<TerminalGuard>,
    ) -> Result<(), InteractiveSessionError> {
        let mut editor_guard: Option<ExternalEditorActiveGuard> = None;
        let mut signal_shield: Option<EditorSignalShield> = None;

        loop {
            let viewport_mode = self.state.chrome.viewport_mode;
            let mut guard = enter(viewport_mode)?;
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
                    if viewport_mode == ViewportMode::Inline {
                        let bottom_row = terminal.get_frame().area().bottom().saturating_sub(1);
                        let mut stdout = io::stdout();
                        #[expect(
                            clippy::let_underscore_must_use,
                            reason = "best-effort cursor placement before restoring terminal modes"
                        )]
                        let _ = move_cursor_below_inline_viewport(&mut stdout, bottom_row);
                    }
                    guard.restore()?;
                    break Ok(());
                }
                Ok(Some((draft, mut shield))) => {
                    if viewport_mode == ViewportMode::Inline {
                        #[expect(
                            clippy::let_underscore_must_use,
                            reason = "best-effort inline viewport clear before launching external editor"
                        )]
                        let _ = terminal.clear();
                    }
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
                    if viewport_mode == ViewportMode::Inline {
                        let bottom_row = terminal.get_frame().area().bottom().saturating_sub(1);
                        let mut stdout = io::stdout();
                        #[expect(
                            clippy::let_underscore_must_use,
                            reason = "best-effort cursor placement before returning primary error"
                        )]
                        let _ = move_cursor_below_inline_viewport(&mut stdout, bottom_row);
                    }
                    #[expect(
                        clippy::let_underscore_must_use,
                        reason = "return the primary loop error after attempting terminal restore"
                    )]
                    let _ = guard.restore();
                    break Err(err);
                }
            }
        }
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
