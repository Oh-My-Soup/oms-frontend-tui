//! Interactive PTY console overlay for `oms-tool-shell` `pty: true` sessions:
//! keyboard passthrough, resize notifications, bounded scrollback, and minimize/restore (`P0-25`).

use std::collections::VecDeque;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::tsp::{sanitize_single_line, sanitize_terminal_text};

/// Maximum buffered scrollback lines per PTY console overlay (`CS-37`).
pub const MAX_PTY_SCROLLBACK_LINES: usize = 2_000;

/// Maximum UTF-8 bytes per single PTY scrollback line (`CS-37`).
const MAX_PTY_LINE_BYTES: usize = 4_096;

/// Interactive PTY console overlay state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PtyConsoleOverlay {
    pty_id: String,
    title: String,
    cols: u16,
    rows: u16,
    lines: VecDeque<String>,
    scroll_offset: usize,
    exited: Option<i32>,
    minimized: bool,
}

impl PtyConsoleOverlay {
    /// Open a new interactive PTY console overlay for `pty_id`.
    pub fn new(pty_id: impl Into<String>, title: impl AsRef<str>, cols: u16, rows: u16) -> Self {
        let mut lines = VecDeque::with_capacity(64);
        lines.push_back(String::new());
        Self {
            pty_id: sanitize_single_line(&pty_id.into()),
            title: sanitize_single_line(title.as_ref()),
            cols: cols.max(10),
            rows: rows.max(4),
            lines,
            scroll_offset: 0,
            exited: None,
            minimized: false,
        }
    }

    pub fn pty_id(&self) -> &str {
        &self.pty_id
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub const fn size(&self) -> (u16, u16) {
        (self.cols, self.rows)
    }

    pub const fn exited(&self) -> Option<i32> {
        self.exited
    }

    pub const fn is_minimized(&self) -> bool {
        self.minimized
    }

    pub fn set_minimized(&mut self, minimized: bool) {
        self.minimized = minimized;
    }

    pub fn toggle_minimized(&mut self) -> bool {
        self.minimized = !self.minimized;
        self.minimized
    }

    pub const fn scroll_offset(&self) -> usize {
        self.scroll_offset
    }

    pub fn scroll_up(&mut self, rows: usize) {
        let max_scroll = self.lines.len().saturating_sub(1);
        self.scroll_offset = self.scroll_offset.saturating_add(rows).min(max_scroll);
    }

    pub fn scroll_down(&mut self, rows: usize) {
        self.scroll_offset = self.scroll_offset.saturating_sub(rows);
    }

    /// Update viewport dimensions; returns `Some((cols, rows))` when dimensions changed.
    pub fn resize(&mut self, cols: u16, rows: u16) -> Option<(u16, u16)> {
        let next_cols = cols.max(10);
        let next_rows = rows.max(4);
        if (next_cols, next_rows) == (self.cols, self.rows) {
            return None;
        }
        self.cols = next_cols;
        self.rows = next_rows;
        Some((self.cols, self.rows))
    }

    /// Append sanitized PTY output chunk into the bounded scrollback ring buffer.
    pub fn push_output(&mut self, chunk: &str) {
        let normalized = chunk.replace("\r\n", "\n");
        let clean = sanitize_terminal_text(&normalized);
        for segment in clean.split('\r') {
            if segment.is_empty() {
                continue;
            }
            let mut parts = segment.split('\n');
            if let Some(first) = parts.next() {
                if let Some(last) = self.lines.back_mut() {
                    append_bounded(last, first);
                } else {
                    let mut line = String::new();
                    append_bounded(&mut line, first);
                    self.lines.push_back(line);
                }
            }
            for next_line in parts {
                if self.lines.len() >= MAX_PTY_SCROLLBACK_LINES {
                    self.lines.pop_front();
                }
                let mut line = String::new();
                append_bounded(&mut line, next_line);
                self.lines.push_back(line);
            }
        }
    }

    /// Record child process exit code.
    pub fn mark_exited(&mut self, exit_code: i32) {
        self.exited = Some(exit_code);
    }

    /// Borrow all buffered scrollback lines.
    pub fn lines(&self) -> &VecDeque<String> {
        &self.lines
    }
}

fn append_bounded(dest: &mut String, piece: &str) {
    let remaining = MAX_PTY_LINE_BYTES.saturating_sub(dest.len());
    if remaining == 0 {
        return;
    }
    if piece.len() <= remaining {
        dest.push_str(piece);
    } else {
        let mut cut = remaining;
        while cut > 0 && !piece.is_char_boundary(cut) {
            cut -= 1;
        }
        if let Some(slice) = piece.get(..cut) {
            dest.push_str(slice);
        }
    }
}

/// Encode a physical terminal [`KeyEvent`] into raw VT/ANSI bytes for PTY stdin passthrough.
pub fn encode_key_to_pty_bytes(key: KeyEvent) -> Option<Vec<u8>> {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    match key.code {
        KeyCode::Enter => Some(vec![b'\r']),
        KeyCode::Tab => Some(vec![b'\t']),
        KeyCode::BackTab => Some(b"\x1b[Z".to_vec()),
        KeyCode::Backspace => Some(vec![0x7f]),
        KeyCode::Esc => Some(vec![0x1b]),
        KeyCode::Up => Some(b"\x1b[A".to_vec()),
        KeyCode::Down => Some(b"\x1b[B".to_vec()),
        KeyCode::Right => Some(b"\x1b[C".to_vec()),
        KeyCode::Left => Some(b"\x1b[D".to_vec()),
        KeyCode::Home => Some(b"\x1b[H".to_vec()),
        KeyCode::End => Some(b"\x1b[F".to_vec()),
        KeyCode::Delete => Some(b"\x1b[3~".to_vec()),
        KeyCode::Char(ch) if ctrl && !alt => {
            let lower = ch.to_ascii_lowercase();
            if lower.is_ascii_lowercase() {
                let code = (lower as u8).saturating_sub(b'a').saturating_add(1);
                Some(vec![code])
            } else {
                None
            }
        }
        KeyCode::Char(ch) if alt && !ctrl => {
            let mut out = vec![0x1b];
            let mut buf = [0u8; 4];
            out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
            Some(out)
        }
        KeyCode::Char(ch) => {
            let mut buf = [0u8; 4];
            Some(ch.encode_utf8(&mut buf).as_bytes().to_vec())
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pty_console_sanitizes_output_bounds_scrollback_and_encodes_keys() {
        let mut pty = PtyConsoleOverlay::new("pty-1", "bash -i", 80, 24);
        pty.push_output("hello \x1b[31mworld\x1b[0m\r\nline 2");
        assert_eq!(pty.lines().len(), 2);
        assert_eq!(pty.lines()[0], "hello world");
        assert_eq!(pty.lines()[1], "line 2");

        assert_eq!(
            encode_key_to_pty_bytes(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL)),
            Some(vec![4])
        );
        assert_eq!(
            encode_key_to_pty_bytes(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            Some(vec![b'\r'])
        );
        assert_eq!(
            encode_key_to_pty_bytes(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE)),
            Some(b"\x1b[A".to_vec())
        );
    }
}
