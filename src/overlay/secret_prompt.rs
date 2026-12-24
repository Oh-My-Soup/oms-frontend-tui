//! Pasted-secret confirmation overlay (`P0-24`, `CS-54`, `CS-56`).
//!
//! Displays ONLY redacted secret kinds and byte length — NEVER raw secret bytes — and stays
//! strictly isolated from [`crate::approval::TrustedTuiApprovalChannel`] (`R16`).

use super::SelectionStep;
use crate::composer::PendingSecretPaste;

/// Action choices offered when a pasted secret is detected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretPasteChoice {
    /// Insert the paste with all detected secret spans replaced by `[REDACTED:<kind>]` (default).
    InsertRedacted,
    /// Discard the paste without modifying the composer draft.
    Discard,
    /// Insert the original unredacted paste (explicit operator opt-in).
    InsertRaw,
}

impl SecretPasteChoice {
    /// All choices in display order (safe redacted option first).
    pub const ALL: [Self; 3] = [Self::InsertRedacted, Self::Discard, Self::InsertRaw];

    pub const fn label(self) -> &'static str {
        match self {
            Self::InsertRedacted => "Insert with secrets redacted (recommended)",
            Self::Discard => "Discard paste",
            Self::InsertRaw => "Insert unredacted paste anyway",
        }
    }
}

/// Interactive confirmation prompt shown when pasted text matches secret patterns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretPasteOverlay {
    pending: PendingSecretPaste,
    selected: usize,
}

impl SecretPasteOverlay {
    /// Open the secret-paste guard prompt around `pending`.
    pub fn new(pending: PendingSecretPaste) -> Self {
        Self {
            pending,
            selected: 0,
        }
    }

    pub fn pending(&self) -> &PendingSecretPaste {
        &self.pending
    }

    pub const fn selected_index(&self) -> usize {
        self.selected
    }

    pub fn selected_choice(&self) -> SecretPasteChoice {
        SecretPasteChoice::ALL
            .get(self.selected)
            .copied()
            .unwrap_or(SecretPasteChoice::Discard)
    }

    pub(crate) fn move_selection(&mut self, step: SelectionStep) {
        self.selected = step.apply(self.selected, SecretPasteChoice::ALL.len());
    }

    /// Consume the overlay and return its [`PendingSecretPaste`].
    pub fn into_pending(self) -> PendingSecretPaste {
        self.pending
    }
}
