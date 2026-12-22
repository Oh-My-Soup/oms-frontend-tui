//! The catalog of built-in `/` slash commands and the entries of their completion popup.

use crate::{composer::ComposerShapeId, theme::BUILTIN_THEMES};

/// Built-in slash command metadata displayed in the `/` completion popup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlashCommandSpec {
    pub command: &'static str,
    /// Other names that run the same command. The popup does not list them.
    pub aliases: &'static [&'static str],
    pub unicode_glyph: &'static str,
    pub ascii_glyph: &'static str,
    pub description: &'static str,
    pub takes_sub_arg: bool,
    /// Whether a live runtime worker executes the command.
    pub runtime_handled: bool,
}

/// Canonical built-in `/` slash commands.
pub const BUILTIN_SLASH_COMMANDS: &[SlashCommandSpec] = &[
    SlashCommandSpec {
        command: "/model",
        aliases: &[],
        unicode_glyph: "🎛",
        ascii_glyph: "[M]",
        description: "Switch model or reasoning effort",
        takes_sub_arg: false,
        runtime_handled: true,
    },
    SlashCommandSpec {
        command: "/shape",
        aliases: &[],
        unicode_glyph: "🎛",
        ascii_glyph: "[S]",
        description: "Switch composer shape (box, band, claude, pi, borderless, rule, field, rail)",
        takes_sub_arg: true,
        runtime_handled: false,
    },
    SlashCommandSpec {
        command: "/theme",
        aliases: &[],
        unicode_glyph: "🎨",
        ascii_glyph: "[T]",
        description: "Switch color theme (dark, light, alabaster, amethyst)",
        takes_sub_arg: true,
        runtime_handled: false,
    },
    SlashCommandSpec {
        command: "/plan",
        aliases: &[],
        unicode_glyph: "🗺",
        ascii_glyph: "[P]",
        description: "Toggle structured planning mode",
        takes_sub_arg: false,
        runtime_handled: true,
    },
    SlashCommandSpec {
        command: "/goal",
        aliases: &[],
        unicode_glyph: "🎯",
        ascii_glyph: "[G]",
        description: "Set or inspect the active session goal",
        takes_sub_arg: false,
        runtime_handled: true,
    },
    SlashCommandSpec {
        command: "/compact",
        aliases: &[],
        unicode_glyph: "🗜",
        ascii_glyph: "[C]",
        description: "Compact conversation context window",
        takes_sub_arg: false,
        runtime_handled: true,
    },
    SlashCommandSpec {
        command: "/clear",
        aliases: &[],
        unicode_glyph: "🧹",
        ascii_glyph: "[X]",
        description: "Clear transcript and restore welcome card",
        takes_sub_arg: false,
        runtime_handled: false,
    },
    SlashCommandSpec {
        command: "/expand",
        aliases: &[],
        unicode_glyph: "⤢",
        ascii_glyph: "[+]",
        description: "Toggle expanded thinking and tool output (Ctrl+O)",
        takes_sub_arg: false,
        runtime_handled: false,
    },
    SlashCommandSpec {
        command: "/tools",
        aliases: &[],
        unicode_glyph: "🛠",
        ascii_glyph: "[#]",
        description: "Inspect active tools and capabilities",
        takes_sub_arg: false,
        runtime_handled: true,
    },
    SlashCommandSpec {
        command: "/provider",
        aliases: &["/providers"],
        unicode_glyph: "☁",
        ascii_glyph: "[V]",
        description: "List or switch active LLM provider (9 supported)",
        takes_sub_arg: false,
        runtime_handled: true,
    },
    SlashCommandSpec {
        command: "/mode",
        aliases: &[],
        unicode_glyph: "⚙",
        ascii_glyph: "[O]",
        description: "Switch agent mode (normal, plan, explore)",
        takes_sub_arg: false,
        runtime_handled: true,
    },
    SlashCommandSpec {
        command: "/memory",
        aliases: &[],
        unicode_glyph: "🧠",
        ascii_glyph: "[E]",
        description: "Inspect or recall Mnemopi cognitive memory",
        takes_sub_arg: false,
        runtime_handled: true,
    },
    SlashCommandSpec {
        command: "/beads",
        aliases: &[],
        unicode_glyph: "📿",
        ascii_glyph: "[B]",
        description: "Inspect Verus-verified Beads task DAG & ready frontier",
        takes_sub_arg: false,
        runtime_handled: true,
    },
    SlashCommandSpec {
        command: "/board",
        aliases: &[],
        unicode_glyph: "📋",
        ascii_glyph: "[D]",
        description: "Inspect governed blackboard state and dibs turf",
        takes_sub_arg: false,
        runtime_handled: true,
    },
    SlashCommandSpec {
        command: "/doctor",
        aliases: &[],
        unicode_glyph: "🩺",
        ascii_glyph: "[!]",
        description: "Run Verus kernel, confinement, provider, and tool health check",
        takes_sub_arg: false,
        runtime_handled: true,
    },
    SlashCommandSpec {
        command: "/session",
        aliases: &[],
        unicode_glyph: "🆔",
        ascii_glyph: "[I]",
        description: "Show session, branch, and lease epoch info",
        takes_sub_arg: false,
        runtime_handled: true,
    },
    SlashCommandSpec {
        command: "/status",
        aliases: &[],
        unicode_glyph: "📊",
        ascii_glyph: "[%]",
        description: "Show runtime status and token throughput",
        takes_sub_arg: false,
        runtime_handled: true,
    },
    SlashCommandSpec {
        command: "/btw",
        aliases: &[],
        unicode_glyph: "✎",
        ascii_glyph: "[?]",
        description: "Ask a side question without adding to context",
        takes_sub_arg: false,
        runtime_handled: true,
    },
    SlashCommandSpec {
        command: "/help",
        aliases: &[],
        unicode_glyph: "❓",
        ascii_glyph: "[H]",
        description: "Show available slash commands and keybindings",
        takes_sub_arg: false,
        runtime_handled: false,
    },
    SlashCommandSpec {
        command: "/quit",
        aliases: &["/exit"],
        unicode_glyph: "⏻",
        ascii_glyph: "[Q]",
        description: "Exit interactive session",
        takes_sub_arg: false,
        runtime_handled: false,
    },
];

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
    pub opens_sub_options: bool,
}

/// Popup entries for the draft `text`, which starts with `/` and has one line.
pub(crate) fn slash_popup_entries(text: &str) -> Vec<PopupEntry> {
    let lower = text.to_ascii_lowercase();

    if let Some(arg) = lower.strip_prefix("/theme ") {
        let arg_trim = arg.trim();
        return BUILTIN_THEMES
            .into_iter()
            .filter(|(name, _)| name.starts_with(arg_trim))
            .map(|(name, desc)| PopupEntry {
                label: format!("/theme {name}"),
                completion: format!("/theme {name}"),
                unicode_glyph: "🎨",
                ascii_glyph: "[T]",
                description: desc.to_owned(),
                opens_sub_options: false,
            })
            .collect();
    }

    if let Some(arg) = lower.strip_prefix("/shape ") {
        let arg_trim = arg.trim();
        return ComposerShapeId::ALL
            .into_iter()
            .filter(|shape| shape.as_str().starts_with(arg_trim))
            .map(|shape| PopupEntry {
                label: format!("/shape {}", shape.as_str()),
                completion: format!("/shape {}", shape.as_str()),
                unicode_glyph: "🎛",
                ascii_glyph: "[S]",
                description: shape.description().to_owned(),
                opens_sub_options: false,
            })
            .collect();
    }

    if lower.contains(' ') {
        return Vec::new();
    }

    BUILTIN_SLASH_COMMANDS
        .iter()
        .filter(|spec| spec.command.starts_with(&lower))
        .map(|spec| PopupEntry {
            label: spec.command.to_owned(),
            completion: if spec.takes_sub_arg {
                format!("{} ", spec.command)
            } else {
                spec.command.to_owned()
            },
            unicode_glyph: spec.unicode_glyph,
            ascii_glyph: spec.ascii_glyph,
            description: spec.description.to_owned(),
            opens_sub_options: spec.takes_sub_arg,
        })
        .collect()
}
