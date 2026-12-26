//! Terminal modes of the session and their restoration.

use std::io;

use crossterm::{
    cursor::{MoveTo, Show},
    event::{
        DisableBracketedPaste, EnableBracketedPaste, KeyboardEnhancementFlags,
        PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
    },
    execute,
    style::Print,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{Terminal, TerminalOptions, Viewport};

use super::panic_report;
use crate::terminal_caps::ViewportMode;

/// RAII terminal mode guard entering raw mode, optional alternate screen (`Fullscreen` vs `Inline`),
/// bracketed paste, and best-effort Kitty keyboard enhancement on creation, and unconditionally
/// restoring everything on `restore()` or `Drop` (including panics).
pub struct TerminalGuard {
    active: bool,
    viewport_mode: ViewportMode,
    keyboard_enhanced: bool,
}

impl TerminalGuard {
    /// Enter raw mode, switch `stdout` to the alternate screen buffer, enable bracketed paste,
    /// and ask for unambiguous keys and marked repeats when the terminal advertises keyboard
    /// enhancement. `Enter`, `Tab` and `Backspace` stay as they were in that protocol, so their
    /// repeats look like new presses.
    pub fn enter() -> io::Result<Self> {
        Self::enter_with_mode(ViewportMode::Fullscreen)
    }

    /// Enter terminal modes using the selected [`ViewportMode`] (`Fullscreen` uses the alternate
    /// screen buffer; `Inline` preserves the primary terminal scrollback buffer).
    #[expect(
        clippy::let_underscore_must_use,
        reason = "best-effort cleanup; the original setup error is the one returned"
    )]
    pub fn enter_with_mode(viewport_mode: ViewportMode) -> io::Result<Self> {
        enable_raw_mode()?;
        let mut stdout = io::stdout();
        let entered = if viewport_mode == ViewportMode::Fullscreen {
            execute!(stdout, EnterAlternateScreen)
        } else {
            Ok(())
        }
        .and_then(|()| {
            let paste_marks = execute!(stdout, EnableBracketedPaste);
            // An old Windows console has no such mode. Pastes are recognized without it there.
            if cfg!(windows) { Ok(()) } else { paste_marks }
        });
        if let Err(err) = entered {
            let _ = leave_screen(&mut stdout, viewport_mode);
            let _ = disable_raw_mode();
            return Err(err);
        }
        let keyboard_enhanced = if env_supports_kitty_keyboard_enhancement() {
            execute!(
                stdout,
                PushKeyboardEnhancementFlags(
                    KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
                        | KeyboardEnhancementFlags::REPORT_EVENT_TYPES
                )
            )
            .is_ok()
        } else {
            false
        };
        panic_report::hold();
        Ok(Self {
            active: true,
            viewport_mode,
            keyboard_enhanced,
        })
    }

    /// Active [`ViewportMode`] (`Fullscreen` vs `Inline`) managed by this guard.
    pub const fn viewport_mode(&self) -> ViewportMode {
        self.viewport_mode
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
        let screen_res = leave_screen(&mut stdout, self.viewport_mode);
        let raw_res = disable_raw_mode();
        panic_report::print_held();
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
            let _ = leave_screen(&mut stdout, self.viewport_mode);
            let _ = disable_raw_mode();
            panic_report::print_held();
        }
    }
}

/// Move the terminal cursor onto a fresh line below an inline viewport ending at `bottom_row`
/// so subsequent shell output never overwrites the final inline composer border.
pub(super) fn move_cursor_below_inline_viewport<W: io::Write>(
    writer: &mut W,
    bottom_row: u16,
) -> io::Result<()> {
    execute!(writer, MoveTo(0, bottom_row), Print("\r\n"))
}

/// Undo the screen modes of [`TerminalGuard::enter_with_mode`]. The first error does not keep
/// the others from being undone.
fn leave_screen(stdout: &mut io::Stdout, viewport_mode: ViewportMode) -> io::Result<()> {
    let paste_res = execute!(stdout, DisableBracketedPaste);
    let screen_res = if viewport_mode == ViewportMode::Fullscreen {
        execute!(stdout, LeaveAlternateScreen, Show)
    } else {
        execute!(stdout, Show)
    };
    if cfg!(windows) {
        // An old Windows console never had the paste mode.
        return screen_res;
    }
    paste_res.and(screen_res)
}

/// Whether the terminal shows 24-bit colors wrongly, as Terminal on older versions of macOS does.
pub(super) fn env_lacks_true_color() -> bool {
    lacks_true_color(
        std::env::var("TERM_PROGRAM").ok().as_deref(),
        std::env::var("COLORTERM").ok().as_deref(),
    )
}

fn lacks_true_color(term_program: Option<&str>, color_term: Option<&str>) -> bool {
    term_program == Some("Apple_Terminal") && !matches!(color_term, Some("truecolor" | "24bit"))
}

/// Non-blocking check for terminal emulators known to support the Kitty keyboard protocol.
/// Avoids `crossterm::terminal::supports_keyboard_enhancement()`,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_terminal_without_24_bit_colors_gets_fewer() {
        assert!(lacks_true_color(Some("Apple_Terminal"), None));
        assert!(!lacks_true_color(Some("Apple_Terminal"), Some("truecolor")));
        assert!(!lacks_true_color(Some("iTerm.app"), None));
        assert!(!lacks_true_color(None, None));
    }

    #[test]
    fn inline_exit_positions_cursor_below_bottom_viewport_row() {
        let mut out = Vec::new();
        move_cursor_below_inline_viewport(&mut out, 19).expect("emit inline exit cursor move");
        let seq = String::from_utf8(out).expect("valid utf8 escape sequence");
        // ANSI CUP is 1-based (`row 19` -> `20;1H`), followed by `\r\n` onto the row below.
        assert_eq!(seq, "\x1b[20;1H\r\n");
    }
}
