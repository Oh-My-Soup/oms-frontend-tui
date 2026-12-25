//! Terminal modes of the session and their restoration.

use std::io;

use crossterm::{
    cursor::Show,
    event::{
        DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
    },
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};

use super::panic_report;
use crate::terminal_caps::ViewportMode;

/// RAII terminal mode guard entering raw mode, optional alternate screen (`Fullscreen` vs `Inline`),
/// bracketed paste, optional mouse capture (`P0-26`), and best-effort Kitty keyboard enhancement on
/// creation, and unconditionally restoring everything on `restore()` or `Drop` (including panics).
pub struct TerminalGuard {
    active: bool,
    viewport_mode: ViewportMode,
    keyboard_enhanced: bool,
    mouse_captured: bool,
}

impl TerminalGuard {
    /// Enter raw mode, switch `stdout` to the alternate screen buffer, enable bracketed paste,
    /// and ask for unambiguous keys and marked repeats when the terminal advertises keyboard
    /// enhancement. `Enter`, `Tab` and `Backspace` stay as they were in that protocol, so their
    /// repeats look like new presses.
    pub fn enter() -> io::Result<Self> {
        Self::enter_with_mode(ViewportMode::Fullscreen, false)
    }

    /// Enter terminal modes like [`Self::enter`], optionally enabling terminal mouse capture
    /// (`EnableMouseCapture` / `DisableMouseCapture` on restore and drop).
    pub fn enter_with_mouse(capture_mouse: bool) -> io::Result<Self> {
        Self::enter_with_mode(ViewportMode::Fullscreen, capture_mouse)
    }

    /// Enter terminal modes using the selected [`ViewportMode`] (`Fullscreen` uses the alternate
    /// screen buffer; `Inline` preserves the primary terminal scrollback buffer).
    #[expect(
        clippy::let_underscore_must_use,
        reason = "best-effort cleanup; the original setup error is the one returned"
    )]
    pub fn enter_with_mode(viewport_mode: ViewportMode, capture_mouse: bool) -> io::Result<Self> {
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
            let _ = leave_screen(&mut stdout, viewport_mode, false);
            let _ = disable_raw_mode();
            return Err(err);
        }
        let mouse_captured = if capture_mouse {
            execute!(stdout, EnableMouseCapture).is_ok()
        } else {
            false
        };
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
            mouse_captured,
        })
    }

    /// Active [`ViewportMode`] (`Fullscreen` vs `Inline`) managed by this guard.
    pub const fn viewport_mode(&self) -> ViewportMode {
        self.viewport_mode
    }

    /// Whether mouse capture is currently enabled on this guard.
    pub const fn is_mouse_captured(&self) -> bool {
        self.mouse_captured
    }

    /// Dynamically toggle terminal mouse capture while the guard is active.
    pub fn set_mouse_capture(&mut self, enabled: bool) -> io::Result<()> {
        if !self.active || self.mouse_captured == enabled {
            return Ok(());
        }
        let mut stdout = io::stdout();
        if enabled {
            execute!(stdout, EnableMouseCapture)?;
            self.mouse_captured = true;
        } else {
            execute!(stdout, DisableMouseCapture)?;
            self.mouse_captured = false;
        }
        Ok(())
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
        let mouse_was_captured = std::mem::replace(&mut self.mouse_captured, false);
        let screen_res = leave_screen(&mut stdout, self.viewport_mode, mouse_was_captured);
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
            let mouse_was_captured = std::mem::replace(&mut self.mouse_captured, false);
            let _ = leave_screen(&mut stdout, self.viewport_mode, mouse_was_captured);
            let _ = disable_raw_mode();
            panic_report::print_held();
        }
    }
}

/// Undo the screen modes of [`TerminalGuard::enter_with_mode`]. The first error does not keep
/// the others from being undone.
fn leave_screen(
    stdout: &mut io::Stdout,
    viewport_mode: ViewportMode,
    mouse_captured: bool,
) -> io::Result<()> {
    let mouse_res = if mouse_captured {
        execute!(stdout, DisableMouseCapture)
    } else {
        Ok(())
    };
    let paste_res = execute!(stdout, DisableBracketedPaste);
    let screen_res = if viewport_mode == ViewportMode::Fullscreen {
        execute!(stdout, LeaveAlternateScreen, Show)
    } else {
        execute!(stdout, Show)
    };
    if cfg!(windows) {
        // An old Windows console never had the paste mode.
        return mouse_res.and(screen_res);
    }
    mouse_res.and(paste_res).and(screen_res)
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
}
