//! Terminal modes of the session and their restoration.

use std::io;

use crossterm::{
    cursor::Show,
    event::{
        DisableBracketedPaste, EnableBracketedPaste, KeyboardEnhancementFlags,
        PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
    },
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};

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
