//! Local execution of the built-in slash commands.

use super::{NoticeLevel, TranscriptEntry, TuiAppState};
use crate::{
    actions::ReloadMode,
    composer::ComposerShapeId,
    overlay::CopyExtractKind,
    settings::SettingKey,
    slash::{find_slash_command, help_text},
    theme::{BUILTIN_THEME_NAMES, ThinkingEffort},
    tsp::sanitize_terminal_text,
};

/// Effect produced when executing a built-in `/` slash command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlashCommandEffect {
    Handled,
    /// The user gave a setting another value. The host applies and saves it. One of the interface
    /// itself is in effect already, so it is only saved.
    SettingChanged {
        key: SettingKey,
        value: String,
    },
    /// This text belongs into the clipboard.
    Copy(String),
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
        let Some(spec) = parts.next().and_then(find_slash_command) else {
            return SlashCommandEffect::NotASlashCommand;
        };
        let arg = parts.next().map_or("", str::trim);

        match spec.command {
            "/quit" => return SlashCommandEffect::Quit,
            "/clear" => {
                self.clear_transcript();
                self.chrome.show_welcome = true;
            }
            "/expand" => self.toggle_expanded(),
            "/theme" => return self.change_theme(arg),
            "/shape" => return self.change_shape(arg),
            "/copy" => {
                if arg.is_empty() {
                    if let Some(text) = self.last_answer() {
                        return SlashCommandEffect::Copy(text.to_owned());
                    }
                    self.push_notice(NoticeLevel::Info, "COPY", "There is no answer to copy yet.");
                } else if let Some(kind) = CopyExtractKind::parse(arg) {
                    self.open_copy_extractor(kind);
                } else {
                    self.push_notice(
                        NoticeLevel::Warning,
                        "COPY",
                        format!(
                            "Unknown `/copy` mode `{arg}`. Use `code`, `cmd`, `link`, or `all`."
                        ),
                    );
                }
            }
            "/open" => self.open_link_browser(),
            "/setup" => self.open_setup_wizard(),
            "/help" => self.push_notice(NoticeLevel::Info, "HELP", help_text()),
            "/hotkeys" => self.open_hotkeys_overlay(),
            "/settings" => return self.settings_command(arg),
            // From here on: reached only without a live runtime worker, which executes these
            // commands itself.
            "/effort" if arg.is_empty() => self.open_thinking_selector(),
            "/context" => self.open_context_overlay(),
            "/branch" if arg.eq_ignore_ascii_case("graph") && self.has_branch_graph() => {
                self.open_branch_graph();
            }
            "/reload" => match ReloadMode::parse(arg) {
                Ok(mode) => self.push_notice(
                    NoticeLevel::Warning,
                    "RELOAD",
                    format!(
                        "`/reload {}` needs a connected runtime. Nothing was done.",
                        mode.as_str()
                    ),
                ),
                Err(problem) => self.push_notice(NoticeLevel::Warning, "RELOAD", problem),
            },
            "/model" => {
                if arg.is_empty() {
                    self.chrome.thinking_effort = self.chrome.thinking_effort.cycle_next();
                } else if let Some(effort) = ThinkingEffort::parse(arg) {
                    self.chrome.thinking_effort = effort;
                } else {
                    self.chrome.model_label = sanitize_terminal_text(arg);
                }
            }
            "/btw" => self.push_notice(
                NoticeLevel::Warning,
                "BTW",
                "Side questions need a connected runtime. The question was not sent.",
            ),
            "/session" | "/status" => {
                let info = format!(
                    "session={:?} · branch={:?} · lease={:?} · status={}",
                    self.dock.session_id,
                    self.dock.branch_id,
                    self.dock.lease_epoch,
                    self.dock.status_label
                );
                self.push_notice(NoticeLevel::Info, notice_code(spec.command), info);
            }
            command => self.push_notice(
                NoticeLevel::Warning,
                notice_code(command),
                format!("`{command}` needs a connected runtime. Nothing was done."),
            ),
        }
        SlashCommandEffect::Handled
    }

    /// Set the theme, or go to the next one without an argument.
    fn change_theme(&mut self, arg: &str) -> SlashCommandEffect {
        let name = if arg.is_empty() {
            let current = BUILTIN_THEME_NAMES
                .iter()
                .position(|name| name.eq_ignore_ascii_case(&self.chrome.theme_name))
                .unwrap_or(0);
            #[expect(
                clippy::indexing_slicing,
                reason = "the index is reduced modulo the non-empty array length"
            )]
            let next = BUILTIN_THEME_NAMES[(current + 1) % BUILTIN_THEME_NAMES.len()];
            next
        } else {
            arg
        };
        if self.apply_own_setting(SettingKey::Theme, name) {
            return SlashCommandEffect::SettingChanged {
                key: SettingKey::Theme,
                value: self.chrome.theme_name.clone(),
            };
        }
        self.push_notice(
            NoticeLevel::Warning,
            "THEME",
            format!(
                "Unknown theme `{arg}`. {} built-ins available (e.g. dark, light, alabaster, amethyst, dark-catppuccin, dark-tokyo-night, dark-gruvbox, dark-dracula, dark-nord).",
                BUILTIN_THEME_NAMES.len()
            ),
        );
        SlashCommandEffect::Handled
    }

    /// Set the composer shape, or go to the next one without an argument.
    fn change_shape(&mut self, arg: &str) -> SlashCommandEffect {
        let name = if arg.is_empty() {
            let current = ComposerShapeId::ALL
                .iter()
                .position(|&shape| shape == self.chrome.composer_shape)
                .unwrap_or(0);
            #[expect(
                clippy::indexing_slicing,
                reason = "the index is reduced modulo the non-empty array length"
            )]
            let next = ComposerShapeId::ALL[(current + 1) % ComposerShapeId::ALL.len()];
            next.as_str()
        } else {
            arg
        };
        if self.apply_own_setting(SettingKey::ComposerShape, name) {
            return SlashCommandEffect::SettingChanged {
                key: SettingKey::ComposerShape,
                value: self.chrome.composer_shape.as_str().to_owned(),
            };
        }
        self.push_notice(
            NoticeLevel::Warning,
            "SHAPE",
            format!(
                "Unknown composer shape `{arg}`. Built-ins: {}",
                ComposerShapeId::ALL.map(ComposerShapeId::as_str).join(", ")
            ),
        );
        SlashCommandEffect::Handled
    }

    /// The text of the last answer of the model.
    pub fn last_answer(&self) -> Option<&str> {
        self.transcript.iter().rev().find_map(|entry| match entry {
            TranscriptEntry::Assistant { text, .. } if !text.trim().is_empty() => {
                Some(text.as_str())
            }
            TranscriptEntry::Assistant { .. }
            | TranscriptEntry::User { .. }
            | TranscriptEntry::Tool(_)
            | TranscriptEntry::Notice { .. } => None,
        })
    }

    /// Returns `true` when `raw` is a slash command that a live runtime worker can
    /// handle (such as `/model`, `/provider`, `/tools`, `/swarm`, `/forum`, `/doctor`).
    pub fn is_runtime_handled_slash_command(raw: &str) -> bool {
        raw.split_whitespace()
            .next()
            .and_then(find_slash_command)
            .is_some_and(|spec| spec.runtime_handled)
    }
}

/// The code of the notices of a command: its name without the slash.
fn notice_code(command: &str) -> String {
    command.trim_start_matches('/').to_ascii_uppercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::slash::{BUILTIN_SLASH_COMMANDS, SlashCommandSpec};

    #[test]
    fn no_listed_command_or_alias_is_sent_as_a_prompt() {
        for name in BUILTIN_SLASH_COMMANDS
            .iter()
            .flat_map(SlashCommandSpec::names)
        {
            let effect = TuiAppState::new().execute_slash_command(name);
            assert_ne!(effect, SlashCommandEffect::NotASlashCommand, "{name}");
        }
    }

    #[test]
    fn without_a_runtime_a_command_does_not_pretend_to_work() {
        for spec in BUILTIN_SLASH_COMMANDS {
            let mut state = TuiAppState::new();
            state.execute_slash_command(&format!("{} x", spec.command));
            let claims_success = state.transcript.iter().any(|entry| {
                matches!(
                    entry,
                    TranscriptEntry::Notice {
                        level: NoticeLevel::Success,
                        ..
                    }
                )
            });
            assert!(!claims_success, "{}", spec.command);
        }
    }

    #[test]
    fn the_last_answer_with_text_is_copied() {
        let mut state = TuiAppState::new();
        assert_eq!(
            state.execute_slash_command("/copy"),
            SlashCommandEffect::Handled
        );
        let turn_id = oms_contracts::TurnId::new(1);
        for text in ["first", "second\nline", ""] {
            state.transcript.push(TranscriptEntry::Assistant {
                turn_id,
                text: text.to_owned(),
                completed: true,
                finish_reason: None,
            });
        }
        state.push_user_message("thanks");
        assert_eq!(
            state.execute_slash_command("/copy"),
            SlashCommandEffect::Copy("second\nline".to_owned())
        );
    }
}
