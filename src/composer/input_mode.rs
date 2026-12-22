//! Input mode of the draft and the border color that shows it.

use crate::theme::{OmsTheme, RgbColor, ThinkingEffort};

/// Detected draft mode prefix (`!`, `$`, `/btw`, or normal prompt).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposerInputMode {
    Normal,
    Bash,
    Python,
    Btw,
}

impl ComposerInputMode {
    /// Detect the active input mode from the composer's draft text (`border-color.ts`).
    pub fn detect(draft: &str) -> Self {
        if draft.starts_with('!') {
            Self::Bash
        } else if draft.starts_with('$') {
            Self::Python
        } else if draft == "/btw" || draft.starts_with("/btw ") {
            Self::Btw
        } else {
            Self::Normal
        }
    }
}

/// Dynamic composer border color matching `packages/coding-agent/src/modes/interactive/border-color.ts`.
pub fn composer_border_color(
    theme: &OmsTheme,
    draft: &str,
    thinking_effort: ThinkingEffort,
) -> RgbColor {
    match ComposerInputMode::detect(draft) {
        ComposerInputMode::Bash => theme.bash_mode,
        ComposerInputMode::Python => theme.python_mode,
        ComposerInputMode::Btw => theme.btw_mode,
        ComposerInputMode::Normal => theme.thinking_color(thinking_effort),
    }
}
