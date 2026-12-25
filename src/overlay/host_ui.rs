//! R16-isolated interactive state for `oms_contracts::HostUiRequest` (`ask` dialogs).
//!
//! **CRITICAL SECURITY INVARIANT (`R16`)**:
//! This module handles ONLY non-security `HostUiRequest` / `HostUiResponse` payloads
//! (`SelectOption`, `PromptInput`, `Notify`). It NEVER shares types, response channels,
//! key handlers, or approval tokens with [`crate::approval::TrustedTuiApprovalChannel`]
//! or [`crate::render::approval_dialog`].

use std::collections::{BTreeMap, BTreeSet};

use oms_contracts::{HostUiRequest, HostUiResponse};
use unicode_segmentation::UnicodeSegmentation;

use super::SelectionStep;
use crate::tsp::{is_unicode_bidi_control, sanitize_single_line};

/// Maximum UTF-8 bytes accepted in a `HostUiRequest` text input or option note (`CS-37`).
const MAX_HOST_UI_INPUT_BYTES: usize = 2_048;

/// Interactive state for an active [`HostUiRequest`] dialog (`DockStatus.pending_host_ui`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HostUiDialogState {
    request_id: String,
    selected_option: usize,
    multi_select_mode: bool,
    multi_selected: BTreeSet<usize>,
    option_notes: BTreeMap<usize, String>,
    editing_note: bool,
    input_text: String,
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

    /// Whether multi-select mode is active on `SelectOption`.
    pub const fn is_multi_select(&self) -> bool {
        self.multi_select_mode
    }

    /// Indices toggled on in multi-select mode.
    pub fn multi_selected(&self) -> &BTreeSet<usize> {
        &self.multi_selected
    }

    /// Custom per-option notes attached by the user.
    pub fn option_notes(&self) -> &BTreeMap<usize, String> {
        &self.option_notes
    }

    /// Whether the user is currently typing a custom note on the highlighted option.
    pub const fn is_editing_note(&self) -> bool {
        self.editing_note
    }

    /// Current text buffer for `PromptInput` or custom option note editing.
    pub fn input_text(&self) -> &str {
        &self.input_text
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

    /// Toggle multi-select checkmark on the currently highlighted option (`Space`).
    pub fn toggle_current_option(&mut self, option_count: usize) {
        if option_count == 0 {
            return;
        }
        let idx = self.selected_option.min(option_count.saturating_sub(1));
        self.multi_select_mode = true;
        if !self.multi_selected.remove(&idx) {
            self.multi_selected.insert(idx);
        }
    }

    /// Enter custom note editing for the currently highlighted option.
    pub fn begin_option_note(&mut self, option_count: usize) {
        if option_count == 0 {
            return;
        }
        let idx = self.selected_option.min(option_count.saturating_sub(1));
        self.editing_note = true;
        self.input_text = self.option_notes.get(&idx).cloned().unwrap_or_default();
    }

    /// Save the active custom option note and exit note editing mode.
    pub fn commit_option_note(&mut self, option_count: usize) {
        if !self.editing_note {
            return;
        }
        self.editing_note = false;
        let idx = self.selected_option.min(option_count.saturating_sub(1));
        let clean = sanitize_single_line(&self.input_text);
        if clean.is_empty() {
            self.option_notes.remove(&idx);
        } else {
            self.option_notes.insert(idx, clean);
        }
        self.input_text.clear();
    }

    /// Cancel active custom option note editing without saving.
    pub fn cancel_option_note(&mut self) {
        self.editing_note = false;
        self.input_text.clear();
    }

    /// Append a printable character to `PromptInput` or the active custom option note.
    pub fn push_char(&mut self, ch: char) {
        if ch.is_control() || is_unicode_bidi_control(ch) {
            return;
        }
        if self.input_text.len().saturating_add(ch.len_utf8()) <= MAX_HOST_UI_INPUT_BYTES {
            self.input_text.push(ch);
        }
    }

    /// Append sanitized text (e.g. from paste) into `PromptInput` or active option note.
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
    pub fn build_accept_response(&self, request: &HostUiRequest) -> HostUiResponse {
        match request {
            HostUiRequest::SelectOption {
                request_id,
                options,
                ..
            } => {
                let idx = self.selected_option.min(options.len().saturating_sub(1));
                let has_multi = self.multi_select_mode && !self.multi_selected.is_empty();
                let has_notes = !self.option_notes.is_empty();
                if has_multi || has_notes {
                    let chosen_indices: Vec<usize> = if has_multi {
                        self.multi_selected
                            .iter()
                            .copied()
                            .filter(|&opt| opt < options.len())
                            .collect()
                    } else {
                        vec![idx]
                    };
                    let parts: Vec<String> = chosen_indices
                        .into_iter()
                        .map(|opt| {
                            let label = options.get(opt).map_or("", String::as_str);
                            match self.option_notes.get(&opt) {
                                Some(note) => format!("{label} (note: {note})"),
                                None => label.to_owned(),
                            }
                        })
                        .collect();
                    HostUiResponse::InputProvided {
                        request_id: request_id.clone(),
                        value: parts.join(", "),
                    }
                } else {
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
    fn select_option_supports_single_multi_select_and_custom_notes() {
        let req = HostUiRequest::SelectOption {
            request_id: "req-1".to_owned(),
            prompt: "Choose checks".to_owned(),
            options: vec!["fmt".to_owned(), "clippy".to_owned(), "test".to_owned()],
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

        // Toggle multi-select + attach custom note
        dialog.toggle_current_option(3);
        dialog.begin_option_note(3);
        dialog.push_str("strict");
        dialog.commit_option_note(3);
        dialog.step_option(SelectionStep::Next, 3);
        dialog.toggle_current_option(3);
        assert_eq!(
            dialog.build_accept_response(&req),
            HostUiResponse::InputProvided {
                request_id: "req-1".to_owned(),
                value: "clippy (note: strict), test".to_owned(),
            }
        );
    }
}
