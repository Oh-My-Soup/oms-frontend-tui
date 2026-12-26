//! Canonical keyboard chord representation, parsing, formatting, and matching.

use std::fmt;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use thiserror::Error;

use crate::tsp::{is_unicode_bidi_control, sanitize_single_line};

/// Error returned when parsing a key chord string such as `"ctrl+q"` or `"alt+/"`.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum KeyChordParseError {
    #[error("empty key chord")]
    Empty,
    #[error("unknown modifier `{0}` in key chord")]
    UnknownModifier(String),
    #[error("unknown key `{0}` in key chord")]
    UnknownKey(String),
    #[error("missing base key in chord `{0}`")]
    MissingKey(String),
}

/// Canonical normalized keyboard shortcut chord (`modifiers` + `code`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyChord {
    pub code: KeyCode,
    pub modifiers: KeyModifiers,
}

impl KeyChord {
    /// Construct a chord with normalized character casing.
    pub const fn new(code: KeyCode, modifiers: KeyModifiers) -> Self {
        let normalized_code = match code {
            KeyCode::Char(ch) if ch.is_ascii_uppercase() => KeyCode::Char(ch.to_ascii_lowercase()),
            other => other,
        };
        Self {
            code: normalized_code,
            modifiers,
        }
    }

    /// Construct a chord with no modifiers.
    pub const fn plain(code: KeyCode) -> Self {
        Self::new(code, KeyModifiers::NONE)
    }

    /// Construct a `Ctrl+<key>` chord.
    pub const fn ctrl(code: KeyCode) -> Self {
        Self::new(code, KeyModifiers::CONTROL)
    }

    /// Construct an `Alt+<key>` chord.
    pub const fn alt(code: KeyCode) -> Self {
        Self::new(code, KeyModifiers::ALT)
    }

    /// Construct a `Shift+<key>` chord.
    pub const fn shift(code: KeyCode) -> Self {
        Self::new(code, KeyModifiers::SHIFT)
    }

    /// Parse a chord string such as `"ctrl+q"`, `"ctrl+shift+o"`, `"alt+/"`, `"shift+tab"`,
    /// `"ctrl+enter"`, `"alt+up"`, `"f5"`, `"escape"`, `"pageUp"`.
    pub fn parse(raw: &str) -> Result<Self, KeyChordParseError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(KeyChordParseError::Empty);
        }

        let tokens = split_chord_tokens(trimmed);
        if tokens.is_empty() {
            return Err(KeyChordParseError::Empty);
        }

        let mut modifiers = KeyModifiers::NONE;
        let Some((last_token, mod_tokens)) = tokens.split_last() else {
            return Err(KeyChordParseError::Empty);
        };

        for raw_mod in mod_tokens {
            let lower = raw_mod.trim().to_ascii_lowercase();
            match lower.as_str() {
                "ctrl" | "control" => modifiers |= KeyModifiers::CONTROL,
                "alt" | "opt" | "option" | "meta" => modifiers |= KeyModifiers::ALT,
                "shift" => modifiers |= KeyModifiers::SHIFT,
                "super" | "cmd" | "command" | "win" => modifiers |= KeyModifiers::SUPER,
                "" => {
                    return Err(KeyChordParseError::MissingKey(sanitize_single_line(
                        trimmed,
                    )));
                }
                other => {
                    return Err(KeyChordParseError::UnknownModifier(sanitize_single_line(
                        other,
                    )));
                }
            }
        }

        let key_token = last_token.trim();
        if key_token.is_empty() {
            return Err(KeyChordParseError::MissingKey(sanitize_single_line(
                trimmed,
            )));
        }

        // Normalize `shift+tab` to crossterm's `BackTab` representation for uniform matching.
        let lower_key = key_token.to_ascii_lowercase();
        if lower_key == "tab" && modifiers.contains(KeyModifiers::SHIFT) {
            return Ok(Self {
                code: KeyCode::BackTab,
                modifiers: modifiers.difference(KeyModifiers::SHIFT),
            });
        }

        let code = parse_key_code(key_token)?;
        Ok(Self::new(code, modifiers))
    }

    /// Whether a physical [`KeyEvent`] matches this chord.
    pub fn matches(self, event: KeyEvent) -> bool {
        let event_code = match event.code {
            KeyCode::Char(ch) if ch.is_ascii_uppercase() => KeyCode::Char(ch.to_ascii_lowercase()),
            other => other,
        };
        let event_mods = normalize_event_modifiers(event.code, event.modifiers);
        let self_mods = normalize_event_modifiers(self.code, self.modifiers);
        self.code == event_code && self_mods == event_mods
    }

    /// Human-readable display label (e.g. `"Ctrl+Shift+O"`, `"Alt+/"`, `"Shift+Tab"`).
    pub fn display_label(self) -> String {
        if self.code == KeyCode::BackTab {
            let mut parts = Vec::new();
            if self.modifiers.contains(KeyModifiers::CONTROL) {
                parts.push("Ctrl");
            }
            if self.modifiers.contains(KeyModifiers::ALT) {
                parts.push("Alt");
            }
            if self.modifiers.contains(KeyModifiers::SUPER) {
                parts.push("Super");
            }
            parts.push("Shift");
            parts.push("Tab");
            return parts.join("+");
        }

        let mut parts: Vec<String> = Vec::new();
        if self.modifiers.contains(KeyModifiers::CONTROL) {
            parts.push("Ctrl".to_owned());
        }
        if self.modifiers.contains(KeyModifiers::ALT) {
            parts.push("Alt".to_owned());
        }
        if self.modifiers.contains(KeyModifiers::SHIFT) {
            parts.push("Shift".to_owned());
        }
        if self.modifiers.contains(KeyModifiers::SUPER) {
            parts.push("Super".to_owned());
        }
        parts.push(format_key_code(self.code));
        parts.join("+")
    }

    /// Canonical lowercase YAML representation (e.g. `"ctrl+q"`, `"alt+up"`, `"shift+tab"`).
    pub fn canonical_id(self) -> String {
        if self.code == KeyCode::BackTab {
            let mut parts = Vec::new();
            if self.modifiers.contains(KeyModifiers::CONTROL) {
                parts.push("ctrl");
            }
            if self.modifiers.contains(KeyModifiers::ALT) {
                parts.push("alt");
            }
            if self.modifiers.contains(KeyModifiers::SUPER) {
                parts.push("super");
            }
            parts.push("shift");
            parts.push("tab");
            return parts.join("+");
        }
        let mut parts: Vec<String> = Vec::new();
        if self.modifiers.contains(KeyModifiers::CONTROL) {
            parts.push("ctrl".to_owned());
        }
        if self.modifiers.contains(KeyModifiers::ALT) {
            parts.push("alt".to_owned());
        }
        if self.modifiers.contains(KeyModifiers::SHIFT) {
            parts.push("shift".to_owned());
        }
        if self.modifiers.contains(KeyModifiers::SUPER) {
            parts.push("super".to_owned());
        }
        parts.push(canonical_key_code(self.code));
        parts.join("+")
    }
}

impl fmt::Display for KeyChord {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.display_label())
    }
}

fn split_chord_tokens(raw: &str) -> Vec<&str> {
    // Handle trailing `+` key such as `"ctrl++"` or `"+"`.
    if raw == "+" {
        return vec!["+"];
    }
    if let Some(prefix) = raw.strip_suffix("++") {
        let mut parts: Vec<&str> = prefix.split('+').collect();
        parts.push("+");
        return parts;
    }
    raw.split('+').collect()
}

fn normalize_event_modifiers(code: KeyCode, modifiers: KeyModifiers) -> KeyModifiers {
    let relevant = modifiers
        & (KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SHIFT | KeyModifiers::SUPER);
    if code == KeyCode::BackTab {
        return relevant.difference(KeyModifiers::SHIFT);
    }
    // Crossterm may report `KeyCode::Char('O')` with `SHIFT` or `KeyCode::Char('/')` without `SHIFT`.
    if matches!(code, KeyCode::Char(ch) if ch.is_ascii_uppercase()) {
        return relevant | KeyModifiers::SHIFT;
    }
    relevant
}

fn parse_key_code(token: &str) -> Result<KeyCode, KeyChordParseError> {
    let lower = token.to_ascii_lowercase();
    match lower.as_str() {
        "enter" | "return" | "cr" => Ok(KeyCode::Enter),
        "esc" | "escape" => Ok(KeyCode::Esc),
        "tab" => Ok(KeyCode::Tab),
        "backtab" => Ok(KeyCode::BackTab),
        "backspace" | "bs" => Ok(KeyCode::Backspace),
        "delete" | "del" => Ok(KeyCode::Delete),
        "insert" | "ins" => Ok(KeyCode::Insert),
        "up" => Ok(KeyCode::Up),
        "down" => Ok(KeyCode::Down),
        "left" => Ok(KeyCode::Left),
        "right" => Ok(KeyCode::Right),
        "home" => Ok(KeyCode::Home),
        "end" => Ok(KeyCode::End),
        "pageup" | "pgup" | "page_up" | "page-up" => Ok(KeyCode::PageUp),
        "pagedown" | "pgdn" | "pagedn" | "page_down" | "page-down" => Ok(KeyCode::PageDown),
        "space" => Ok(KeyCode::Char(' ')),
        "plus" => Ok(KeyCode::Char('+')),
        "minus" => Ok(KeyCode::Char('-')),
        _ => {
            if let Some(rest) = lower.strip_prefix('f') {
                if let Ok(num) = rest.parse::<u8>() {
                    if (1..=24).contains(&num) {
                        return Ok(KeyCode::F(num));
                    }
                }
            }
            let mut chars = token.chars();
            if let (Some(ch), None) = (chars.next(), chars.next()) {
                if !ch.is_control() && !is_unicode_bidi_control(ch) {
                    return Ok(KeyCode::Char(ch.to_ascii_lowercase()));
                }
            }
            Err(KeyChordParseError::UnknownKey(sanitize_single_line(token)))
        }
    }
}

fn format_key_code(code: KeyCode) -> String {
    match code {
        KeyCode::Enter => "Enter".to_owned(),
        KeyCode::Esc => "Esc".to_owned(),
        KeyCode::Tab => "Tab".to_owned(),
        KeyCode::BackTab => "BackTab".to_owned(),
        KeyCode::Backspace => "Backspace".to_owned(),
        KeyCode::Delete => "Delete".to_owned(),
        KeyCode::Insert => "Insert".to_owned(),
        KeyCode::Up => "Up".to_owned(),
        KeyCode::Down => "Down".to_owned(),
        KeyCode::Left => "Left".to_owned(),
        KeyCode::Right => "Right".to_owned(),
        KeyCode::Home => "Home".to_owned(),
        KeyCode::End => "End".to_owned(),
        KeyCode::PageUp => "PageUp".to_owned(),
        KeyCode::PageDown => "PageDown".to_owned(),
        KeyCode::F(num) => format!("F{num}"),
        KeyCode::Char(' ') => "Space".to_owned(),
        KeyCode::Char(ch) if ch.is_control() || is_unicode_bidi_control(ch) => "?".to_owned(),
        KeyCode::Char(ch) if ch.is_ascii_alphabetic() => ch.to_ascii_uppercase().to_string(),
        KeyCode::Char(ch) => ch.to_string(),
        _ => "?".to_owned(),
    }
}

fn canonical_key_code(code: KeyCode) -> String {
    match code {
        KeyCode::Enter => "enter".to_owned(),
        KeyCode::Esc => "escape".to_owned(),
        KeyCode::Tab => "tab".to_owned(),
        KeyCode::BackTab => "backtab".to_owned(),
        KeyCode::Backspace => "backspace".to_owned(),
        KeyCode::Delete => "delete".to_owned(),
        KeyCode::Insert => "insert".to_owned(),
        KeyCode::Up => "up".to_owned(),
        KeyCode::Down => "down".to_owned(),
        KeyCode::Left => "left".to_owned(),
        KeyCode::Right => "right".to_owned(),
        KeyCode::Home => "home".to_owned(),
        KeyCode::End => "end".to_owned(),
        KeyCode::PageUp => "pageUp".to_owned(),
        KeyCode::PageDown => "pageDown".to_owned(),
        KeyCode::F(num) => format!("f{num}"),
        KeyCode::Char(' ') => "space".to_owned(),
        KeyCode::Char(ch) if ch.is_control() || is_unicode_bidi_control(ch) => "unknown".to_owned(),
        KeyCode::Char(ch) => ch.to_ascii_lowercase().to_string(),
        _ => "unknown".to_owned(),
    }
}
