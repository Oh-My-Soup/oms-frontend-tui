//! The texts of `/help` and `/hotkeys`.

use std::fmt::Write as _;

use super::{BUILTIN_SLASH_COMMANDS, SlashCategory};

/// Columns for the names of the categories.
const LABEL_COLS: usize = 19;

/// Maximum displayed columns per line in `/help` (4 columns reserved for notice indent).
const HELP_LINE_MAX_COLS: usize = 76;

/// Every command under its category, and the most important keys. The lines fit on a screen with 80
/// columns.
pub(crate) fn help_text() -> String {
    let mut text = "Type / to see what a command does.".to_owned();
    for category in SlashCategory::ALL {
        let commands: Vec<&str> = BUILTIN_SLASH_COMMANDS
            .iter()
            .filter(|spec| spec.category == category)
            .flat_map(|spec| {
                let shown = if spec.keeps_aliases { usize::MAX } else { 1 };
                spec.names().take(shown)
            })
            .collect();
        push_wrapped_line(&mut text, category.label(), &commands);
    }
    push_line(
        &mut text,
        "Keys",
        "Enter send · Shift+Tab effort · Ctrl+O full · Ctrl+C quit",
    );
    text
}

fn push_wrapped_line(text: &mut String, label: &str, words: &[&str]) {
    let budget = HELP_LINE_MAX_COLS.saturating_sub(LABEL_COLS);
    let mut current = String::new();
    let mut current_label = label;
    for word in words {
        let next_len = if current.is_empty() {
            word.len()
        } else {
            current.len() + 1 + word.len()
        };
        if next_len > budget && !current.is_empty() {
            push_line(text, current_label, &current);
            current.clear();
            current_label = "";
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(word);
    }
    if !current.is_empty() {
        push_line(text, current_label, &current);
    }
}

fn push_line(text: &mut String, label: &str, content: &str) {
    #[expect(
        clippy::let_underscore_must_use,
        reason = "writing to a String cannot fail"
    )]
    let _ = write!(text, "\n{label:<LABEL_COLS$}{content}");
}

/// All key bindings, one line for each place. The lines fit on a screen with 80 columns.
pub(crate) const HOTKEYS_TEXT: &str = "\
Keys, by where they work.
Send       Enter, Ctrl+M · new line: Ctrl+J, Alt+Enter, Shift+Enter
Edit       Ctrl+A/E line · Alt+B/F word · Ctrl+W/Alt+D del word · Ctrl+U/K kill
Ring/Undo  Ctrl+Y yank · Alt+Y yank-pop · Ctrl+- undo · Ctrl+^ redo · Ctrl+] jump
External   Ctrl+G $EDITOR · Ctrl+Shift+V raw paste · Ctrl+R history search
History    Up, Down (vertical inside multi-line draft first) · Ctrl+R search
View       PageUp/Down · Alt+PgUp/Dn fast · Ctrl+O full · Ctrl+Shift+O tools
Thinking   Shift+Tab effort · Ctrl+T thinking toggle · Alt+P/M models · Alt+A hub
Tools/UI   Alt+/ search · Alt+O link hints · Alt+L redraw · Alt+H hide ask · F5 retry
Turn       Esc cancel · Esc Esc rewind · Ctrl+C clear/exit · Ctrl+D EOF · Ctrl+Z
Commands   Up, Down choose · Tab complete/scope · Enter run · Esc close
Sessions   Up, Down choose · Tab folder/all · Ctrl+S pin · Del delete · Enter resume
Settings   Up, Down choose · Left, Right, Enter, Space change · Esc close
Approvals  Y, S allow · N, Esc deny · Up, Down, Enter choose · Page keys";

#[cfg(test)]
mod tests {
    use unicode_width::UnicodeWidthStr;

    use super::*;

    #[test]
    fn help_lists_every_command_once_and_groups_the_swarm_and_the_forum() {
        let text = help_text();
        for spec in BUILTIN_SLASH_COMMANDS {
            let count = text
                .split_whitespace()
                .filter(|word| *word == spec.command)
                .count();
            assert_eq!(count, 1, "{}: {text}", spec.command);
        }
        for line in [
            "Swarm & Mesh       /swarm /mesh /irc",
            "Knowledge & Forum  /forum /board /beads /memory",
        ] {
            assert!(text.lines().any(|shown| shown == line), "{line}: {text}");
        }
        // A notice is indented by four columns.
        for line in text.lines() {
            assert!(line.width() <= 76, "{line}");
        }
    }
}
