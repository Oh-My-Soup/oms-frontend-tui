//! R16-isolated interactive state for `oms_contracts::HostUiRequest` (`ask` dialogs).
//!
//! **CRITICAL SECURITY INVARIANT (`R16`)**:
//! This module handles ONLY non-security `HostUiRequest` / `HostUiResponse` payloads
//! (`SelectOption`, `PromptInput`, `Notify`). It NEVER shares types, response channels,
//! key handlers, or approval tokens with [`crate::approval::TrustedTuiApprovalChannel`]
//! or [`crate::render::approval_dialog`].

use oms_contracts::{HostUiRequest, HostUiResponse};
use unicode_segmentation::UnicodeSegmentation;

use super::SelectionStep;
use crate::tsp::{is_unicode_bidi_control, sanitize_single_line};

/// Maximum UTF-8 bytes accepted in a `HostUiRequest` text input (`CS-37`).
const MAX_HOST_UI_INPUT_BYTES: usize = 2_048;

/// Interactive state for an active [`HostUiRequest`] dialog (`DockStatus.pending_host_ui`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HostUiDialogState {
    request_id: String,
    selected_option: usize,
    input_text: String,
    scroll_offset: usize,
    hidden: bool,
}

impl HostUiDialogState {
    /// Synchronize dialog state with the currently active `HostUiRequest`.
    /// Resets interaction state whenever `request_id` changes.
    pub fn sync_with_request(&mut self, request: &HostUiRequest) {
        let req_id = request_id_of(request);
        if self.request_id == req_id {
            return;
        }
        *self = Self {
            request_id: req_id.to_owned(),
            ..Self::default()
        };
    }

    /// Clear state once `pending_host_ui` is resolved or dismissed.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Currently highlighted option index for `SelectOption`.
    pub const fn selected_option(&self) -> usize {
        self.selected_option
    }

    /// Current text buffer for `PromptInput`.
    pub fn input_text(&self) -> &str {
        &self.input_text
    }

    /// Current vertical line scroll offset within the dialog's prompt or notification body.
    pub const fn scroll_offset(&self) -> usize {
        self.scroll_offset
    }

    /// Scroll the dialog's prompt or body upward toward line 0, clamping first to `max_scroll`.
    pub fn scroll_up(&mut self, rows: usize, max_scroll: usize) {
        self.scroll_offset = self.scroll_offset.min(max_scroll).saturating_sub(rows);
    }

    /// Scroll the dialog's prompt or body downward, clamping to `max_scroll`.
    pub fn scroll_down(&mut self, rows: usize, max_scroll: usize) {
        self.scroll_offset = self.scroll_offset.saturating_add(rows).min(max_scroll);
    }

    /// Scroll the dialog's prompt or body to the first line.
    pub fn scroll_to_top(&mut self) {
        self.scroll_offset = 0;
    }

    /// Scroll the dialog's prompt or body to the last visible page (`max_scroll`).
    pub fn scroll_to_bottom(&mut self, max_scroll: usize) {
        self.scroll_offset = max_scroll;
    }

    /// Whether the dialog is temporarily hidden via `Alt+H`.
    pub const fn is_hidden(&self) -> bool {
        self.hidden
    }

    /// Toggle temporary hide/show (`Alt+H`).
    pub fn toggle_hidden(&mut self) -> bool {
        self.hidden = !self.hidden;
        self.hidden
    }

    /// Move highlighted option in `SelectOption`.
    pub fn step_option(&mut self, step: SelectionStep, option_count: usize) {
        if option_count == 0 {
            self.selected_option = 0;
            return;
        }
        self.selected_option = step.apply(self.selected_option, option_count);
    }

    /// Append a printable character to `PromptInput`.
    pub fn push_char(&mut self, ch: char) {
        if ch.is_control() || is_unicode_bidi_control(ch) {
            return;
        }
        if self.input_text.len().saturating_add(ch.len_utf8()) <= MAX_HOST_UI_INPUT_BYTES {
            self.input_text.push(ch);
        }
    }

    /// Append sanitized text (e.g. from paste) into `PromptInput`.
    pub fn push_str(&mut self, text: &str) {
        let clean = sanitize_single_line(text);
        for ch in clean.chars() {
            self.push_char(ch);
        }
    }

    /// Delete the last grapheme cluster in the active text buffer.
    pub fn backspace(&mut self) {
        if let Some((start, _)) = self.input_text.grapheme_indices(true).next_back() {
            self.input_text.truncate(start);
        }
    }

    /// Clear the active text buffer (`Ctrl+U`).
    pub fn clear_input(&mut self) {
        self.input_text.clear();
    }

    /// Build the [`HostUiResponse`] corresponding to accepting/confirming `request`.
    ///
    /// `SelectOption` always replies with [`HostUiResponse::OptionSelected`] (or
    /// [`HostUiResponse::Dismissed`] if the request carries no options).
    pub fn build_accept_response(&self, request: &HostUiRequest) -> HostUiResponse {
        match request {
            HostUiRequest::SelectOption {
                request_id,
                options,
                ..
            } => {
                if options.is_empty() {
                    HostUiResponse::Dismissed {
                        request_id: request_id.clone(),
                    }
                } else {
                    let idx = self.selected_option.min(options.len() - 1);
                    HostUiResponse::OptionSelected {
                        request_id: request_id.clone(),
                        index: idx,
                    }
                }
            }
            HostUiRequest::PromptInput { request_id, .. } => HostUiResponse::InputProvided {
                request_id: request_id.clone(),
                value: self.input_text.clone(),
            },
            HostUiRequest::Notify { request_id, .. } => HostUiResponse::Acknowledged {
                request_id: request_id.clone(),
            },
        }
    }

    /// Build a [`HostUiResponse::Dismissed`] for `request`.
    pub fn build_dismiss_response(request: &HostUiRequest) -> HostUiResponse {
        HostUiResponse::Dismissed {
            request_id: request_id_of(request).to_owned(),
        }
    }
}

/// Extract the `request_id` string from any [`HostUiRequest`] variant.
pub fn request_id_of(request: &HostUiRequest) -> &str {
    match request {
        HostUiRequest::SelectOption { request_id, .. }
        | HostUiRequest::PromptInput { request_id, .. }
        | HostUiRequest::Notify { request_id, .. } => request_id,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_option_always_responds_with_option_selected_or_dismissed() {
        let req = HostUiRequest::SelectOption {
            request_id: "req-1".to_owned(),
            prompt: "Choose check".to_owned(),
            options: vec![
                "fmt, lint".to_owned(),
                "clippy".to_owned(),
                "test".to_owned(),
            ],
        };
        let mut dialog = HostUiDialogState::default();
        dialog.sync_with_request(&req);
        dialog.step_option(SelectionStep::Next, 3);
        assert_eq!(
            dialog.build_accept_response(&req),
            HostUiResponse::OptionSelected {
                request_id: "req-1".to_owned(),
                index: 1,
            }
        );
        assert_eq!(
            HostUiDialogState::build_dismiss_response(&req),
            HostUiResponse::Dismissed {
                request_id: "req-1".to_owned(),
            }
        );
    }
}
