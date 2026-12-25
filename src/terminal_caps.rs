//! Terminal capability probe (`TerminalCapabilities`) and viewport mode selector
//! (`ViewportMode::{Fullscreen, Inline}`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::theme::detect_light_background_from_colorfgbg;

/// Terminal viewport rendering mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ViewportMode {
    /// Alternate screen buffer fullscreen TUI (Wave 1 default).
    #[default]
    Fullscreen,
    /// Inline scrollback mode preserving native terminal scrollback history.
    Inline,
}

impl ViewportMode {
    pub const ALL: [Self; 2] = [Self::Fullscreen, Self::Inline];

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "fullscreen" | "full" | "alt-screen" => Some(Self::Fullscreen),
            "inline" | "scrollback" => Some(Self::Inline),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fullscreen => "fullscreen",
            Self::Inline => "inline",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::Fullscreen => "Alternate-screen fullscreen viewport",
            Self::Inline => "Primary-screen inline scrollback viewport",
        }
    }
}

/// Detected terminal color depth.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ColorDepth {
    Monochrome,
    Ansi16,
    Ansi256,
    TrueColor,
}

/// In-band terminal notification protocol supported by the detected emulator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NotifyProtocol {
    None,
    Bell,
    Osc9,
    Osc99,
}

/// Terminal multiplexer wrapping the active session, if any.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum MultiplexerKind {
    #[default]
    None,
    Tmux,
    Screen,
    Zellij,
}

/// Non-blocking environment-based probe of host terminal emulator capabilities.
///
/// Avoids blocking stdin/stdout DA1/Kitty round-trip queries that can stall startup on PTYs
/// or SSH sessions while accurately capturing capabilities from standard emulator markers.
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent terminal feature capability flags"
)]
pub struct TerminalCapabilities {
    pub terminal_name: String,
    pub color_depth: ColorDepth,
    pub kitty_keyboard: bool,
    pub bracketed_paste: bool,
    pub mouse_sgr: bool,
    pub osc8_hyperlinks: bool,
    pub osc52_clipboard: bool,
    pub synchronized_output: bool,
    pub italics: bool,
    pub notify_protocol: NotifyProtocol,
    pub rich_osc99: bool,
    pub multiplexer: MultiplexerKind,
    pub is_ssh: bool,
    pub is_light_background: Option<bool>,
}

impl Default for TerminalCapabilities {
    fn default() -> Self {
        Self {
            terminal_name: "unknown".to_owned(),
            color_depth: ColorDepth::TrueColor,
            kitty_keyboard: false,
            bracketed_paste: true,
            mouse_sgr: true,
            osc8_hyperlinks: true,
            osc52_clipboard: true,
            synchronized_output: false,
            italics: true,
            notify_protocol: NotifyProtocol::Bell,
            rich_osc99: false,
            multiplexer: MultiplexerKind::None,
            is_ssh: false,
            is_light_background: None,
        }
    }
}

impl TerminalCapabilities {
    /// Probe capabilities from the live process environment without blocking I/O.
    pub fn probe_from_env() -> Self {
        let mut map = BTreeMap::new();
        for key in [
            "TERM",
            "TERM_PROGRAM",
            "COLORTERM",
            "NO_COLOR",
            "COLORFGBG",
            "TMUX",
            "STY",
            "ZELLIJ",
            "ZELLIJ_SESSION_NAME",
            "SSH_CONNECTION",
            "SSH_CLIENT",
            "SSH_TTY",
            "KITTY_WINDOW_ID",
            "GHOSTTY_RESOURCES_DIR",
            "WEZTERM_EXECUTABLE",
            "WT_SESSION",
            "ITERM_SESSION_ID",
            "VTE_VERSION",
            "ALACRITTY_SOCKET",
            "ALACRITTY_LOG",
            "KONSOLE_VERSION",
            "OMS_NOTIFICATIONS",
            "PI_NOTIFICATIONS",
        ] {
            if let Ok(val) = std::env::var(key) {
                map.insert(key.to_owned(), val);
            }
        }
        Self::probe_from_map(&map)
    }

    /// Deterministic pure capability probe over an explicit environment map (for tests & hosts).
    pub fn probe_from_map(env: &BTreeMap<String, String>) -> Self {
        let get = |key: &str| -> Option<&str> {
            env.get(key)
                .map(String::as_str)
                .filter(|val| !val.is_empty())
        };

        let term = get("TERM").unwrap_or("");
        let term_low = term.to_ascii_lowercase();
        let term_program = get("TERM_PROGRAM").unwrap_or("");
        let colorterm = get("COLORTERM").unwrap_or("").to_ascii_lowercase();
        let no_color = get("NO_COLOR").is_some();

        let multiplexer = if get("TMUX").is_some() {
            MultiplexerKind::Tmux
        } else if get("STY").is_some() {
            MultiplexerKind::Screen
        } else if get("ZELLIJ").is_some() || get("ZELLIJ_SESSION_NAME").is_some() {
            MultiplexerKind::Zellij
        } else {
            MultiplexerKind::None
        };

        let is_ssh = get("SSH_CONNECTION").is_some()
            || get("SSH_CLIENT").is_some()
            || get("SSH_TTY").is_some();

        let is_kitty = get("KITTY_WINDOW_ID").is_some() || term_low.contains("kitty");
        let is_ghostty = get("GHOSTTY_RESOURCES_DIR").is_some()
            || term_program.eq_ignore_ascii_case("ghostty")
            || term_low.contains("ghostty");
        let is_wezterm = get("WEZTERM_EXECUTABLE").is_some()
            || term_program.eq_ignore_ascii_case("wezterm")
            || term_low.contains("wezterm");
        let is_iterm =
            get("ITERM_SESSION_ID").is_some() || term_program.eq_ignore_ascii_case("iTerm.app");
        let is_windows_terminal = get("WT_SESSION").is_some();
        let is_apple_terminal = term_program == "Apple_Terminal";
        let is_foot = term_low == "foot" || term_low.starts_with("foot-");
        let is_alacritty = get("ALACRITTY_SOCKET").is_some()
            || get("ALACRITTY_LOG").is_some()
            || term_low.contains("alacritty");
        let is_dumb = term_low == "dumb";

        let terminal_name = if is_kitty {
            "kitty"
        } else if is_ghostty {
            "ghostty"
        } else if is_wezterm {
            "wezterm"
        } else if is_iterm {
            "iterm2"
        } else if is_windows_terminal {
            "windows-terminal"
        } else if is_apple_terminal {
            "apple-terminal"
        } else if is_foot {
            "foot"
        } else if is_alacritty {
            "alacritty"
        } else if !term_program.is_empty() {
            term_program
        } else if !term.is_empty() {
            term
        } else {
            "unknown"
        }
        .to_owned();

        let color_depth = if no_color || is_dumb {
            ColorDepth::Monochrome
        } else if matches!(colorterm.as_str(), "truecolor" | "24bit")
            || is_kitty
            || is_ghostty
            || is_wezterm
            || is_iterm
            || is_windows_terminal
            || is_foot
            || is_alacritty
        {
            ColorDepth::TrueColor
        } else if is_apple_terminal || term_low.contains("256color") {
            ColorDepth::Ansi256
        } else if term_low.contains("color") || term_low.starts_with("xterm") {
            ColorDepth::Ansi16
        } else {
            ColorDepth::Ansi256
        };

        let kitty_keyboard = multiplexer == MultiplexerKind::None
            && (is_kitty || is_ghostty || is_wezterm || is_iterm || is_foot);

        let synchronized_output = is_kitty || is_ghostty || is_wezterm || is_iterm || is_foot;
        let osc8_hyperlinks = !is_dumb && !is_apple_terminal;
        let osc52_clipboard = !is_dumb && !is_apple_terminal;
        let italics = !is_dumb && !term_low.starts_with("screen");

        let (notify_protocol, rich_osc99) = if is_dumb {
            (NotifyProtocol::None, false)
        } else if is_kitty || is_ghostty || is_foot {
            (NotifyProtocol::Osc99, true)
        } else if is_iterm || is_wezterm || is_windows_terminal {
            (NotifyProtocol::Osc9, false)
        } else {
            (NotifyProtocol::Bell, false)
        };

        let is_light_background = detect_light_background_from_colorfgbg(get("COLORFGBG"));

        Self {
            terminal_name,
            color_depth,
            kitty_keyboard,
            bracketed_paste: !is_dumb,
            mouse_sgr: !is_dumb,
            osc8_hyperlinks,
            osc52_clipboard,
            synchronized_output,
            italics,
            notify_protocol,
            rich_osc99,
            multiplexer,
            is_ssh,
            is_light_background,
        }
    }
}
