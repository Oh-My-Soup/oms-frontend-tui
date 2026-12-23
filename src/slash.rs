//! The built-in `/` slash commands and the entries of their completion popup.

mod catalog;
mod help;

pub use self::catalog::BUILTIN_SLASH_COMMANDS;
pub(crate) use self::help::{HOTKEYS_TEXT, help_text};
use crate::settings::{SettingChoice, SettingKey};

/// Built-in slash command metadata displayed in the `/` completion popup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlashCommandSpec {
    pub command: &'static str,
    /// Other names that run the same command. The popup finds the command by them.
    pub aliases: &'static [&'static str],
    pub category: SlashCategory,
    pub unicode_glyph: &'static str,
    pub ascii_glyph: &'static str,
    pub description: &'static str,
    pub argument: SlashArgument,
    /// Whether a live runtime worker executes the command.
    pub runtime_handled: bool,
}

/// What follows the name of a slash command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlashArgument {
    None,
    /// `Enter` in the popup runs the command without an argument. `Tab` makes room for one.
    Optional,
    /// `Enter` in the popup only completes the name.
    Required,
}

/// The parts of `/help`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlashCategory {
    Session,
    Agent,
    Context,
    Workspace,
    System,
    Display,
}

impl SlashCategory {
    /// All categories in the order of `/help`.
    pub const ALL: [Self; 6] = [
        Self::Session,
        Self::Agent,
        Self::Context,
        Self::Workspace,
        Self::System,
        Self::Display,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Session => "Session",
            Self::Agent => "Agent",
            Self::Context => "Context",
            Self::Workspace => "Workspace",
            Self::System => "System",
            Self::Display => "Display",
        }
    }
}

/// Find a built-in command by its name or an alias, in any letter case.
pub(crate) fn find_slash_command(name: &str) -> Option<&'static SlashCommandSpec> {
    BUILTIN_SLASH_COMMANDS.iter().find(|spec| {
        spec.command.eq_ignore_ascii_case(name)
            || spec
                .aliases
                .iter()
                .any(|alias| alias.eq_ignore_ascii_case(name))
    })
}

/// A single filtered item inside the `/` slash-command completion popup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PopupEntry {
    pub label: String,
    pub completion: String,
    pub unicode_glyph: &'static str,
    pub ascii_glyph: &'static str,
    pub description: String,
    /// Whether `Enter` only completes the entry, because something has to follow.
    pub opens_sub_options: bool,
}

/// Popup entries for the draft `text`, which starts with `/` and has one line.
pub(crate) fn slash_popup_entries(text: &str) -> Vec<PopupEntry> {
    let lower = text.to_ascii_lowercase();
    if let Some((name, argument)) = lower.split_once(' ') {
        return find_slash_command(name)
            .map_or_default(|spec| argument_entries(spec, argument.trim_start()));
    }

    BUILTIN_SLASH_COMMANDS
        .iter()
        .filter(|spec| {
            spec.command.starts_with(&lower)
                || spec.aliases.iter().any(|alias| alias.starts_with(&lower))
        })
        .map(|spec| PopupEntry {
            label: spec.command.to_owned(),
            completion: match spec.argument {
                SlashArgument::None => spec.command.to_owned(),
                SlashArgument::Optional | SlashArgument::Required => format!("{} ", spec.command),
            },
            unicode_glyph: spec.unicode_glyph,
            ascii_glyph: spec.ascii_glyph,
            description: spec.description.to_owned(),
            opens_sub_options: spec.argument == SlashArgument::Required,
        })
        .collect()
}

/// Entries for the argument of a command, as far as its values are known here.
fn argument_entries(spec: &SlashCommandSpec, argument: &str) -> Vec<PopupEntry> {
    let command = spec.command;
    let choices = match command {
        "/settings" => return settings_entries(spec, argument),
        "/theme" => SettingKey::Theme.choices(),
        "/shape" => SettingKey::ComposerShape.choices(),
        "/mode" => SettingKey::ExecutionMode.choices(),
        "/effort" => {
            if let Some((level, rest)) = argument.split_once(' ') {
                return match SettingKey::ThinkingEffort.parse_value(level) {
                    Some(level) => value_entries(
                        spec,
                        &format!("{command} {level}"),
                        &[SettingChoice {
                            value: "save",
                            description: "Also use it for later sessions",
                        }],
                        rest.trim_start(),
                    ),
                    None => Vec::new(),
                };
            }
            SettingKey::ThinkingEffort.choices()
        }
        "/branch" => vec![SettingChoice {
            value: "new",
            description: "Copy the conversation into a new branch and go on there",
        }],
        "/resume" => vec![SettingChoice {
            value: "last",
            description: "The session that was used before this one",
        }],
        _ => Vec::new(),
    };
    value_entries(spec, command, &choices, argument)
}

fn settings_entries(spec: &SlashCommandSpec, argument: &str) -> Vec<PopupEntry> {
    if let Some((name, value)) = argument.split_once(' ') {
        return SettingKey::parse(name).map_or_default(|key| {
            value_entries(
                spec,
                &format!("{} {}", spec.command, key.name()),
                &key.choices(),
                value.trim_start(),
            )
        });
    }
    let list = SettingChoice {
        value: "list",
        description: "Print all settings",
    };
    let mut entries = value_entries(spec, spec.command, &[list], argument);
    let editable = SettingKey::ALL
        .into_iter()
        .filter(|key| key.name().starts_with(argument) && !key.choices().is_empty());
    entries.extend(editable.map(|key| {
        let label = format!("{} {}", spec.command, key.name());
        PopupEntry {
            completion: format!("{label} "),
            label,
            unicode_glyph: spec.unicode_glyph,
            ascii_glyph: spec.ascii_glyph,
            description: key.description().to_owned(),
            opens_sub_options: true,
        }
    }));
    entries
}

/// Entries for the values that begin with `typed`, behind the text `before`.
fn value_entries(
    spec: &SlashCommandSpec,
    before: &str,
    choices: &[SettingChoice],
    typed: &str,
) -> Vec<PopupEntry> {
    choices
        .iter()
        .filter(|choice| choice.value.starts_with(typed.trim_end()))
        .map(|choice| {
            let text = format!("{before} {}", choice.value);
            PopupEntry {
                label: text.clone(),
                completion: text,
                unicode_glyph: spec.unicode_glyph,
                ascii_glyph: spec.ascii_glyph,
                description: choice.description.to_owned(),
                opens_sub_options: false,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    fn labels(text: &str) -> Vec<String> {
        slash_popup_entries(text)
            .into_iter()
            .map(|entry| entry.label)
            .collect()
    }

    #[test]
    fn no_two_commands_share_a_name() {
        let mut names = BTreeSet::new();
        for spec in BUILTIN_SLASH_COMMANDS {
            for name in std::iter::once(&spec.command).chain(spec.aliases) {
                assert!(names.insert(*name), "{name}");
            }
        }
    }

    #[test]
    fn arguments_with_known_values_are_completed() {
        for (text, expected) in [
            ("/effort h", vec!["/effort high"]),
            (
                "/think m",
                vec!["/effort minimal", "/effort medium", "/effort max"],
            ),
            ("/effort high ", vec!["/effort high save"]),
            ("/effort typo ", vec![]),
            ("/mode p", vec!["/mode plan"]),
            ("/theme l", vec!["/theme light"]),
            ("/shape cl", vec!["/shape claude"]),
            ("/branch ", vec!["/branch new"]),
            ("/resume l", vec!["/resume last"]),
            ("/settings l", vec!["/settings list"]),
            ("/settings app", vec!["/settings approval"]),
            (
                "/settings approval ",
                vec![
                    "/settings approval default",
                    "/settings approval prompt-all",
                    "/settings approval yolo",
                ],
            ),
            ("/settings shell_sandbox o", vec!["/settings sandbox off"]),
            ("/settings denied-tools ", vec![]),
            ("/rename l", vec![]),
            ("/nonsense ", vec![]),
        ] {
            assert_eq!(labels(text), expected, "{text}");
        }
    }

    #[test]
    fn a_command_is_found_by_its_other_names() {
        for (alias, command) in [
            ("/fresh", "/new"),
            ("/stats", "/usage"),
            ("/permissions", "/security"),
            ("/think", "/effort"),
            ("/exit", "/quit"),
        ] {
            assert_eq!(labels(alias), [command], "{alias}");
        }
    }
}
