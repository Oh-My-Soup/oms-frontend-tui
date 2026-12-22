//! Local execution of the built-in slash commands.

use super::{NoticeLevel, TranscriptEntry, TuiAppState};
use crate::{
    composer::ComposerShapeId,
    slash::{BUILTIN_SLASH_COMMANDS, find_slash_command},
    theme::{BUILTIN_THEMES, OmsTheme, ThinkingEffort},
    tsp::sanitize_terminal_text,
};

/// Effect produced when executing a built-in `/` slash command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlashCommandEffect {
    Handled,
    Quit,
    NotASlashCommand,
}

impl TuiAppState {
    /// Execute a built-in `/` slash command (`/theme`, `/shape`, `/clear`, `/expand`, `/model`, `/help`, `/quit`, etc.).
    pub fn execute_slash_command(&mut self, raw: &str) -> SlashCommandEffect {
        let trimmed = raw.trim();
        if !trimmed.starts_with('/') {
            return SlashCommandEffect::NotASlashCommand;
        }
        self.enable_oh_my_soup();

        let mut parts = trimmed.splitn(2, char::is_whitespace);
        let cmd = parts.next().unwrap_or("").to_ascii_lowercase();
        let arg = parts.next().map_or("", str::trim);

        match cmd.as_str() {
            "/quit" | "/exit" => SlashCommandEffect::Quit,
            "/clear" => {
                self.transcript.clear();
                self.thinking_traces.clear();
                self.tool_index.clear();
                self.scroll_offset = 0;
                self.scroll_bounds.record(0);
                if let Ok(mut cache) = self.render_cache.inner.lock() {
                    cache.entries.clear();
                }
                self.chrome.show_welcome = true;
                SlashCommandEffect::Handled
            }
            "/expand" => {
                self.toggle_expanded();
                SlashCommandEffect::Handled
            }
            "/theme" => {
                if arg.is_empty() {
                    let cur = BUILTIN_THEMES
                        .iter()
                        .position(|(name, _)| name.eq_ignore_ascii_case(&self.chrome.theme_name))
                        .unwrap_or(0);
                    #[expect(
                        clippy::indexing_slicing,
                        reason = "the index is reduced modulo the non-empty array length"
                    )]
                    let (next_theme, _) = BUILTIN_THEMES[(cur + 1) % BUILTIN_THEMES.len()];
                    next_theme.clone_into(&mut self.chrome.theme_name);
                    self.chrome.custom_theme = None;
                } else if let Some(theme) = OmsTheme::builtin(arg) {
                    self.chrome.theme_name = theme.name;
                    self.chrome.custom_theme = None;
                } else {
                    self.transcript.push(TranscriptEntry::Notice {
                        level: NoticeLevel::Warning,
                        code: "THEME".to_owned(),
                        message: format!(
                            "Unknown theme `{}`. Built-ins: {}",
                            sanitize_terminal_text(arg),
                            BUILTIN_THEMES.map(|(name, _)| name).join(", ")
                        ),
                    });
                }
                SlashCommandEffect::Handled
            }
            "/shape" => {
                if arg.is_empty() {
                    let idx = ComposerShapeId::ALL
                        .iter()
                        .position(|&shape| shape == self.chrome.composer_shape)
                        .unwrap_or(0);
                    #[expect(
                        clippy::indexing_slicing,
                        reason = "the index is reduced modulo the non-empty array length"
                    )]
                    let next_shape = ComposerShapeId::ALL[(idx + 1) % ComposerShapeId::ALL.len()];
                    self.chrome.composer_shape = next_shape;
                } else if let Some(shape) = ComposerShapeId::parse(arg) {
                    self.chrome.composer_shape = shape;
                } else {
                    self.transcript.push(TranscriptEntry::Notice {
                        level: NoticeLevel::Warning,
                        code: "SHAPE".to_owned(),
                        message: format!(
                            "Unknown composer shape `{}`. Built-ins: {}",
                            sanitize_terminal_text(arg),
                            ComposerShapeId::ALL.map(ComposerShapeId::as_str).join(", ")
                        ),
                    });
                }
                SlashCommandEffect::Handled
            }
            "/model" => {
                if arg.is_empty() {
                    self.chrome.thinking_effort = self.chrome.thinking_effort.cycle_next();
                } else if let Some(effort) = ThinkingEffort::parse(arg) {
                    self.chrome.thinking_effort = effort;
                } else {
                    self.chrome.model_label = sanitize_terminal_text(arg);
                }
                SlashCommandEffect::Handled
            }
            "/help" => {
                let cmds: Vec<&str> = BUILTIN_SLASH_COMMANDS
                    .iter()
                    .map(|builtin| builtin.command)
                    .collect();
                self.transcript.push(TranscriptEntry::Notice {
                    level: NoticeLevel::Warning,
                    code: "HELP".to_owned(),
                    message: format!(
                        "Commands: {} | Keys: Ctrl+O expand · Shift+Tab effort · Ctrl+C quit",
                        cmds.join(", ")
                    ),
                });
                SlashCommandEffect::Handled
            }
            // Reached only without a live runtime worker, which handles `/btw` itself.
            "/btw" => {
                self.push_notice(
                    NoticeLevel::Warning,
                    "BTW",
                    "Side questions need a connected runtime. The question was not sent.",
                );
                SlashCommandEffect::Handled
            }
            // Reached only without a live runtime worker, which executes these commands itself.
            _ if find_slash_command(&cmd).is_some_and(|spec| spec.runtime_handled) => {
                let info = format!(
                    "{cmd} · session={:?} · branch={:?} · lease={:?} · status={}",
                    self.dock.session_id,
                    self.dock.branch_id,
                    self.dock.lease_epoch,
                    self.dock.status_label
                );
                self.transcript.push(TranscriptEntry::Notice {
                    level: NoticeLevel::Warning,
                    code: cmd.trim_start_matches('/').to_ascii_uppercase(),
                    message: info,
                });
                SlashCommandEffect::Handled
            }
            _ => SlashCommandEffect::NotASlashCommand,
        }
    }

    /// Returns `true` when `raw` is a slash command that a live runtime worker can
    /// handle (such as `/model`, `/provider`, `/tools`, `/memory`, `/beads`, `/doctor`).
    pub fn is_runtime_handled_slash_command(raw: &str) -> bool {
        raw.split_whitespace()
            .next()
            .and_then(find_slash_command)
            .is_some_and(|spec| spec.runtime_handled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_listed_command_or_alias_is_sent_as_a_prompt() {
        for spec in BUILTIN_SLASH_COMMANDS {
            for name in std::iter::once(&spec.command).chain(spec.aliases) {
                let effect = TuiAppState::new().execute_slash_command(name);
                assert_ne!(effect, SlashCommandEffect::NotASlashCommand, "{name}");
            }
        }
    }
}
