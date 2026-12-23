//! The texts of `/help` and `/hotkeys`.

use std::fmt::Write as _;

use super::{BUILTIN_SLASH_COMMANDS, SlashCategory};

/// Columns for the names of the categories.
const LABEL_COLS: usize = 11;

/// Every command under its category, and the most important keys.
pub(crate) fn help_text() -> String {
    let mut text = "Type / to see what a command does.".to_owned();
    for category in SlashCategory::ALL {
        let commands: Vec<&str> = BUILTIN_SLASH_COMMANDS
            .iter()
            .filter(|spec| spec.category == category)
            .map(|spec| spec.command)
            .collect();
        #[expect(
            clippy::let_underscore_must_use,
            reason = "writing to a String cannot fail"
        )]
        let _ = write!(
            text,
            "\n{:<LABEL_COLS$}{}",
            category.label(),
            commands.join(" ")
        );
    }
    text.push_str("\nKeys       Enter send · Shift+Tab effort · Ctrl+O expand · Ctrl+C quit");
    text
}

/// All key bindings, one line for each place. The lines fit on a screen with 80 columns.
pub(crate) const HOTKEYS_TEXT: &str = "\
Keys, by where they work.
Send       Enter, Ctrl+M · new line: Ctrl+J, Alt+Enter, Shift+Enter
Edit       Ctrl+A start · Ctrl+E end · Ctrl+W word · Ctrl+K to end · Ctrl+U all
History    Up, Down
View       PageUp, PageDown scroll · Ctrl+O full output
Effort     Shift+Tab next level
Turn       Esc cancel (with an empty draft) · Ctrl+C, Ctrl+Q quit
Commands   Up, Down choose · Tab complete · Enter run · Esc close
Sessions   Up, Down, Ctrl+P, Ctrl+N choose · Enter resume · Esc close
Settings   Up, Down choose · Left, Right, Enter, Space change · Esc close
Approvals  Y, S allow · N, Esc deny · Up, Down, Enter choose · Page keys";
