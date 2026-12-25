//! Interactive `/btw` side-panel overlay for off-context questions (`BtwPanelOverlay`).

use crate::tsp::{sanitize_single_line, sanitize_terminal_text};

/// Maximum accumulated answer bytes held by a `/btw` side-panel (`CS-37`).
pub const MAX_BTW_ANSWER_BYTES: usize = 64 * 1024;

/// Lifecycle state of an active `/btw` side-question panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BtwStatus {
    Streaming,
    Complete,
    Aborted,
    Error,
}

/// Interactive `/btw` side-panel overlay state (`c` copy, `i`/`Alt+I` inject steer, `b` branch, `Esc` close).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BtwPanelOverlay {
    question: String,
    answer: String,
    status: BtwStatus,
    error: Option<String>,
    copied: bool,
    injected: bool,
    scroll: usize,
}

impl BtwPanelOverlay {
    /// Open a new `/btw` side-panel for `question` in `Streaming` state.
    pub fn new(question: impl AsRef<str>) -> Self {
        Self {
            question: sanitize_single_line(question.as_ref()),
            answer: String::new(),
            status: BtwStatus::Streaming,
            error: None,
            copied: false,
            injected: false,
            scroll: 0,
        }
    }

    pub fn question(&self) -> &str {
        &self.question
    }

    pub fn answer(&self) -> &str {
        &self.answer
    }

    pub const fn status(&self) -> BtwStatus {
        self.status
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub const fn is_copied(&self) -> bool {
        self.copied
    }

    pub const fn is_injected(&self) -> bool {
        self.injected
    }

    pub const fn scroll(&self) -> usize {
        self.scroll
    }

    /// Append a streamed sanitized text delta to the `/btw` answer (bounded to `MAX_BTW_ANSWER_BYTES`).
    pub fn append_delta(&mut self, delta: &str) {
        let clean = sanitize_terminal_text(delta);
        let remaining = MAX_BTW_ANSWER_BYTES.saturating_sub(self.answer.len());
        if remaining == 0 || clean.is_empty() {
            return;
        }
        if clean.len() <= remaining {
            self.answer.push_str(&clean);
        } else {
            let mut cut = remaining;
            while cut > 0 && !clean.is_char_boundary(cut) {
                cut -= 1;
            }
            if let Some(part) = clean.get(..cut) {
                self.answer.push_str(part);
            }
        }
        self.copied = false;
    }

    pub fn mark_complete(&mut self) {
        self.status = BtwStatus::Complete;
    }

    pub fn mark_aborted(&mut self) {
        self.status = BtwStatus::Aborted;
    }

    pub fn mark_error(&mut self, message: impl AsRef<str>) {
        self.error = Some(sanitize_single_line(message.as_ref()));
        self.status = BtwStatus::Error;
    }

    pub fn mark_copied(&mut self) {
        self.copied = true;
    }

    pub fn mark_injected(&mut self) {
        self.injected = true;
    }

    pub fn scroll_up(&mut self, rows: usize) {
        self.scroll = self.scroll.saturating_sub(rows);
    }

    pub fn scroll_down(&mut self, rows: usize) {
        self.scroll = self.scroll.saturating_add(rows);
    }
}
