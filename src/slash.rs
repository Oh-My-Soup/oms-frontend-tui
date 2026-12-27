//! The built-in `/` slash commands and the entries of their completion popup.

mod catalog;
mod fuzzy;
mod help;
mod subcommands;

pub(crate) use self::help::help_text;
pub use self::{
    catalog::BUILTIN_SLASH_COMMANDS,
    fuzzy::{
        FrecencyTracker, MAX_FRECENCY_COMMANDS, SlashBadgeContext, description_match_score,
        subsequence_score,
    },
};
use crate::{
    settings::{SettingChoice, SettingKey},
    tsp::sanitize_single_line,
};

/// Built-in slash command metadata displayed in the `/` completion popup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlashCommandSpec {
    pub command: &'static str,
    /// Other names that run the same command. The popup finds the command by them.
    pub aliases: &'static [&'static str],
    /// Whether the aliases are as good as the name. The popup then completes the one that was
    /// typed, and `/help` lists all of them.
    pub keeps_aliases: bool,
    pub category: SlashCategory,
    pub unicode_glyph: &'static str,
    pub ascii_glyph: &'static str,
    pub description: &'static str,
    pub argument: SlashArgument,
    /// Whether a live runtime worker executes the command.
    pub runtime_handled: bool,
}

impl SlashCommandSpec {
    /// All names that run the command, the main one first.
    pub fn names(&self) -> impl Iterator<Item = &'static str> {
        std::iter::once(self.command).chain(self.aliases.iter().copied())
    }

    /// The name that the popup shows for `typed`, which is in lower case, or `None` if no name of
    /// this command starts with it.
    fn shown_name(&self, typed: &str) -> Option<&'static str> {
        let name = self.names().find(|name| name.starts_with(typed))?;
        Some(if self.keeps_aliases {
            name
        } else {
            self.command
        })
    }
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
    Swarm,
    Knowledge,
    Workspace,
    System,
    Display,
}

impl SlashCategory {
    /// All categories in the order of `/help`.
    pub const ALL: [Self; 8] = [
        Self::Session,
        Self::Agent,
        Self::Context,
        Self::Swarm,
        Self::Knowledge,
        Self::Workspace,
        Self::System,
        Self::Display,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Session => "Session",
            Self::Agent => "Agent",
            Self::Context => "Context",
            Self::Swarm => "Swarm & Mesh",
            Self::Knowledge => "Knowledge & Forum",
            Self::Workspace => "Workspace",
            Self::System => "System",
            Self::Display => "Display",
        }
    }
}

/// Find a built-in command by its name or an alias, in any letter case.
pub(crate) fn find_slash_command(name: &str) -> Option<&'static SlashCommandSpec> {
    BUILTIN_SLASH_COMMANDS
        .iter()
        .find(|spec| spec.names().any(|known| known.eq_ignore_ascii_case(name)))
}

/// A single filtered item inside the `/` slash-command completion popup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PopupEntry {
    pub label: String,
    pub completion: String,
    pub unicode_glyph: &'static str,
    pub ascii_glyph: &'static str,
    pub description: String,
    /// Optional dynamic right-aligned state badge (e.g. `Context: 42%`).
    pub badge: Option<String>,
    /// Whether `Enter` only completes the entry, because something has to follow.
    pub opens_sub_options: bool,
}

/// Popup entries for the draft `text`, which starts with `/` and has one line.
pub(crate) fn slash_popup_entries(text: &str) -> Vec<PopupEntry> {
    slash_popup_entries_with_context(
        text,
        &SlashBadgeContext::default(),
        &FrecencyTracker::default(),
    )
}

/// Popup entries for the draft `text` with dynamic state badges, frecency ranking,
/// fuzzy subsequence + description matching, and dynamic `/model` / path completions.
pub fn slash_popup_entries_with_context(
    text: &str,
    badge_ctx: &SlashBadgeContext,
    frecency: &FrecencyTracker,
) -> Vec<PopupEntry> {
    let lower = text.to_ascii_lowercase();
    if let Some((name, argument)) = lower.split_once(' ') {
        return find_slash_command(name).map_or_default(|spec| {
            let command = spec.shown_name(name).unwrap_or(spec.command);
            let trimmed_arg = argument.trim_start();
            if spec.command == "/model" && !badge_ctx.available_models.is_empty() {
                let mut dynamic = dynamic_model_entries(spec, command, trimmed_arg, badge_ctx);
                if !dynamic.is_empty() {
                    return dynamic;
                }
                dynamic.extend(argument_entries(spec, command, trimmed_arg));
                return dynamic;
            }
            if matches!(spec.command, "/export") && !badge_ctx.workspace_paths.is_empty() {
                let paths = dynamic_path_entries(spec, command, trimmed_arg, badge_ctx);
                if !paths.is_empty() {
                    return paths;
                }
            }
            argument_entries(spec, command, trimmed_arg)
        });
    }

    let query = lower.strip_prefix('/').unwrap_or(&lower);
    let mut ranked: Vec<(u8, i64, usize, &SlashCommandSpec, &'static str)> = Vec::new();

    // Tier 0: exact match on command name or alias, Tier 1: prefix match on command name or alias.
    for (catalog_idx, spec) in BUILTIN_SLASH_COMMANDS.iter().enumerate() {
        let freq_bonus = frecency.score(spec.command);
        if let Some(shown) = spec.shown_name(&lower) {
            let is_exact = spec.names().any(|name| name == lower);
            let tier = u8::from(!is_exact);
            let score = if query.is_empty() {
                freq_bonus
            } else {
                freq_bonus.saturating_add(1_000)
            };
            ranked.push((tier, score, catalog_idx, spec, shown));
        }
    }

    // Tier 2: subsequence/fuzzy match on command name/alias, Tier 3: description matching
    // (activated whenever the query has no direct prefix match so fuzzy queries like `/mdl`,
    // `/ctx`, `/color`, or `/sandbox` resolve cleanly without polluting exact/prefix matches).
    if ranked.is_empty() && !query.is_empty() {
        for (catalog_idx, spec) in BUILTIN_SLASH_COMMANDS.iter().enumerate() {
            let freq_bonus = frecency.score(spec.command);
            let best_subseq = spec
                .names()
                .filter_map(|name| {
                    let bare = name.strip_prefix('/').unwrap_or(name);
                    subsequence_score(query, bare).map(|score| (score, name))
                })
                .max_by_key(|(score, _)| *score);
            if let Some((score, matched_name)) = best_subseq {
                let shown = if spec.keeps_aliases {
                    matched_name
                } else {
                    spec.command
                };
                ranked.push((
                    2,
                    score.saturating_add(freq_bonus),
                    catalog_idx,
                    spec,
                    shown,
                ));
                continue;
            }
            if let Some(desc_score) = description_match_score(query, spec.description) {
                ranked.push((
                    3,
                    desc_score.saturating_add(freq_bonus),
                    catalog_idx,
                    spec,
                    spec.command,
                ));
            }
        }
    }

    ranked.sort_by(|left, right| {
        left.0
            .cmp(&right.0)
            .then_with(|| right.1.cmp(&left.1))
            .then_with(|| left.2.cmp(&right.2))
    });

    ranked
        .into_iter()
        .map(|(_, _, _, spec, command)| {
            let mut entry = word_entry(spec, command.to_owned(), spec.argument, spec.description);
            entry.badge = badge_ctx.badge_for_command(spec.command);
            entry
        })
        .collect()
}

/// Whether the popup and the draft can show `name` unchanged. File names can have control
/// characters, and without them the completion would mean another file.
fn is_shown_as_it_is(name: &str) -> bool {
    sanitize_single_line(name) == name
}

fn dynamic_model_entries(
    spec: &SlashCommandSpec,
    command: &str,
    argument: &str,
    badge_ctx: &SlashBadgeContext,
) -> Vec<PopupEntry> {
    let typed = argument.trim_end();
    let mut scored: Vec<(i64, usize, &String)> = Vec::new();
    for (idx, model_id) in badge_ctx.available_models.iter().enumerate() {
        let score = if typed.is_empty() {
            Some(0)
        } else {
            subsequence_score(typed, model_id)
        };
        if let Some(val) = score {
            scored.push((val, idx, model_id));
        }
    }
    scored.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
    scored
        .into_iter()
        .filter(|(_, _, model_id)| is_shown_as_it_is(model_id))
        .take(16)
        .map(|(_, _, model_id)| {
            let label = format!("{command} {model_id}");
            let mut entry = word_entry(spec, label, SlashArgument::None, "Switch active model");
            if model_id.eq_ignore_ascii_case(&badge_ctx.model_label) {
                entry.badge = Some("active".to_owned());
            }
            entry
        })
        .collect()
}

fn dynamic_path_entries(
    spec: &SlashCommandSpec,
    command: &str,
    argument: &str,
    badge_ctx: &SlashBadgeContext,
) -> Vec<PopupEntry> {
    let typed = argument.trim_end();
    let mut scored: Vec<(i64, usize, &String)> = Vec::new();
    for (idx, path) in badge_ctx.workspace_paths.iter().enumerate() {
        let score = if typed.is_empty() {
            Some(0)
        } else {
            subsequence_score(typed, path)
        };
        if let Some(val) = score {
            scored.push((val, idx, path));
        }
    }
    scored.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
    scored
        .into_iter()
        .filter(|(_, _, path)| is_shown_as_it_is(path))
        .take(16)
        .map(|(_, _, path)| {
            let label = format!("{command} {path}");
            word_entry(spec, label, SlashArgument::None, "Workspace path")
        })
        .collect()
}

/// Whether the draft `text` is a complete command, and its popup `entries` only offer one more
/// word. Such a word is used only if the user has chosen it.
pub(crate) fn is_complete_without(text: &str, entries: &[PopupEntry]) -> bool {
    let word_count = |text: &str| text.split_whitespace().count();
    let can_stand_alone = text
        .split_whitespace()
        .next()
        .and_then(find_slash_command)
        .is_some_and(|spec| spec.argument != SlashArgument::Required);
    can_stand_alone
        && entries
            .first()
            .is_some_and(|entry| word_count(&entry.label) > word_count(text))
}

/// The setting whose values can follow in the draft `text`.
pub(crate) fn listed_setting(text: &str) -> Option<SettingKey> {
    let mut words = text.split_whitespace();
    let spec = find_slash_command(words.next()?)?;
    if spec.command == "/settings" {
        SettingKey::parse(words.next()?)
    } else {
        setting_of(spec.command)
    }
}

/// The setting that a command changes with the value behind it.
fn setting_of(command: &str) -> Option<SettingKey> {
    match command {
        "/theme" => Some(SettingKey::Theme),
        "/shape" => Some(SettingKey::ComposerShape),
        "/mode" => Some(SettingKey::ExecutionMode),
        "/effort" => Some(SettingKey::ThinkingEffort),
        _ => None,
    }
}

/// An entry for a word after which something can follow.
fn word_entry(
    spec: &SlashCommandSpec,
    label: String,
    argument: SlashArgument,
    description: &str,
) -> PopupEntry {
    PopupEntry {
        completion: match argument {
            SlashArgument::None => label.clone(),
            SlashArgument::Optional | SlashArgument::Required => format!("{label} "),
        },
        label,
        unicode_glyph: spec.unicode_glyph,
        ascii_glyph: spec.ascii_glyph,
        description: description.to_owned(),
        badge: None,
        opens_sub_options: argument == SlashArgument::Required,
    }
}

/// Entries for the argument of a command, as far as its values are known here. `command` is its name
/// in the draft.
fn argument_entries(spec: &SlashCommandSpec, command: &str, argument: &str) -> Vec<PopupEntry> {
    if let Some(words) = subcommands::of(spec.command) {
        return subcommands::entries(spec, command, words, argument);
    }
    let choices = match command {
        "/settings" => return settings_entries(spec, argument),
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
        _ => setting_of(command).map_or_default(SettingKey::choices),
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
        word_entry(spec, label, SlashArgument::Optional, key.description())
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
            let label = format!("{before} {}", choice.value);
            word_entry(spec, label, SlashArgument::None, choice.description)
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
        for name in BUILTIN_SLASH_COMMANDS
            .iter()
            .flat_map(SlashCommandSpec::names)
        {
            assert!(names.insert(name), "{name}");
        }
    }

    /// A completion with other characters than the name would mean another file or model.
    #[test]
    fn names_that_cannot_be_shown_as_they_are_get_no_completion() {
        let names = [
            "notes\x1b]52;c;cHduZWQ=\x07.md",
            "a\u{202E}b.md",
            "notes.md",
        ];
        let names = names.map(str::to_owned).to_vec();
        let badge_ctx = SlashBadgeContext {
            available_models: names.clone(),
            workspace_paths: names,
            ..SlashBadgeContext::default()
        };
        for command in ["/export", "/model"] {
            let entries = slash_popup_entries_with_context(
                &format!("{command} "),
                &badge_ctx,
                &FrecencyTracker::default(),
            );
            let labels: Vec<_> = entries.into_iter().map(|entry| entry.label).collect();
            assert_eq!(labels, [format!("{command} notes.md")]);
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
            ("/theme al", vec!["/theme alabaster"]),
            ("/theme light-cat", vec!["/theme light-catppuccin"]),
            ("/reload ", vec!["/reload keep", "/reload tree"]),
            ("/copy c", vec!["/copy code", "/copy cmd"]),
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
            (
                "/swarm p",
                vec!["/swarm post", "/swarm peers", "/swarm policy"],
            ),
            ("/swarm channel a", vec!["/swarm channel archive"]),
            ("/swarm token d", vec!["/swarm token delegate"]),
            ("/swarm add Scout find the bug", vec![]),
            ("/irc p", vec!["/irc part"]),
            ("/irc #", vec!["/irc #main"]),
            ("/irc #main h", vec![]),
            ("/forum up", vec!["/forum upvote"]),
            ("/forum s", vec!["/forum subboards"]),
        ] {
            assert_eq!(labels(text), expected, "{text}");
        }
    }

    #[test]
    fn a_whole_name_comes_first_and_looking_comes_before_writing() {
        for (text, first) in [
            ("/mode", "/mode"),
            ("/model", "/model"),
            ("/MODE", "/mode"),
            ("/ex", "/expand"),
            ("/exp", "/expand"),
            ("/expo", "/export"),
        ] {
            assert_eq!(labels(text)[0], first, "{text}");
        }
    }

    #[test]
    fn a_word_that_can_be_left_out_is_not_needed() {
        for (text, is_complete) in [
            ("/", false),
            ("/mode", false),
            ("/mode ", true),
            ("/mode p", false),
            ("/mode p ", false),
            ("/think ", true),
            ("/effort high ", true),
            ("/settings ", true),
            ("/settings shell_sandbox  ", true),
            ("/swarm channel ", true),
            ("/theme ", false),
            ("/shape ", false),
        ] {
            let entries = slash_popup_entries(text);
            assert!(!entries.is_empty(), "{text}");
            assert_eq!(is_complete_without(text, &entries), is_complete, "{text}");
        }
    }

    #[test]
    fn choosing_a_setting_name_explains_it_instead_of_selecting_a_value() {
        let entry = slash_popup_entries("/settings app").remove(0);
        assert_eq!(entry.label, "/settings approval");
        assert!(!entry.opens_sub_options);
        assert_eq!(entry.completion, "/settings approval ");
    }

    #[test]
    fn a_command_is_found_by_its_other_names() {
        for (alias, command) in [
            ("/models", "/model"),
            ("/fresh", "/new"),
            ("/stats", "/usage"),
            ("/permissions", "/security"),
            ("/think", "/effort"),
            ("/exit", "/quit"),
        ] {
            assert_eq!(labels(alias), [command], "{alias}");
        }
    }

    /// Whoever types `/mesh` goes on with `/mesh`.
    #[test]
    fn swarm_and_mesh_offer_the_same_under_both_names() {
        assert_eq!(labels("/swar"), ["/swarm"]);
        assert_eq!(labels("/mes"), ["/mesh"]);
        for typed in ["", "st", "channel ", "policy ", "token i"] {
            let swarm = slash_popup_entries(&format!("/swarm {typed}"));
            let mesh = slash_popup_entries(&format!("/MESH {typed}"));
            assert!(!swarm.is_empty(), "{typed}");
            let renamed: Vec<PopupEntry> = swarm
                .into_iter()
                .map(|entry| PopupEntry {
                    label: entry.label.replace("/swarm", "/mesh"),
                    completion: entry.completion.replace("/swarm", "/mesh"),
                    ..entry
                })
                .collect();
            assert_eq!(mesh, renamed, "{typed}");
        }
    }

    /// `Enter` runs only what is complete.
    #[test]
    fn a_word_that_needs_something_behind_it_is_not_run_alone() {
        for (text, is_complete) in [
            ("/swarm status", true),
            ("/swarm read", true),
            ("/swarm channel", true),
            ("/swarm add", false),
            ("/swarm kill", false),
            ("/mesh channel create", false),
            ("/irc who", true),
            ("/irc join", false),
            ("/irc @main", false),
            ("/forum hot", true),
            ("/forum karma", true),
            ("/forum upvote", false),
            ("/forum recall", false),
        ] {
            let entries = slash_popup_entries(text);
            let entry = entries.iter().find(|entry| entry.label == text);
            let entry = entry.unwrap_or_else(|| panic!("{text}: {entries:?}"));
            assert_eq!(!entry.opens_sub_options, is_complete, "{text}");
        }
    }
}
