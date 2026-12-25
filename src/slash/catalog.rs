//! The table of built-in commands, in the order of the completion popup.

use super::{
    SlashArgument::{self, Optional, Required},
    SlashCategory::{self, Agent, Context, Display, Knowledge, Session, Swarm, System, Workspace},
    SlashCommandSpec,
};

impl SlashCommandSpec {
    /// A command that the interface runs itself. `glyphs` are the Unicode and the ASCII one.
    const fn local(
        command: &'static str,
        category: SlashCategory,
        glyphs: [&'static str; 2],
        description: &'static str,
    ) -> Self {
        let [unicode_glyph, ascii_glyph] = glyphs;
        Self {
            command,
            aliases: &[],
            keeps_aliases: false,
            category,
            unicode_glyph,
            ascii_glyph,
            description,
            argument: SlashArgument::None,
            runtime_handled: false,
        }
    }

    /// A command that the runtime worker runs.
    const fn runtime(
        command: &'static str,
        category: SlashCategory,
        glyphs: [&'static str; 2],
        description: &'static str,
    ) -> Self {
        let mut spec = Self::local(command, category, glyphs, description);
        spec.runtime_handled = true;
        spec
    }

    const fn with_aliases(mut self, aliases: &'static [&'static str]) -> Self {
        self.aliases = aliases;
        self
    }

    /// Names that are as good as the first one.
    const fn or(mut self, names: &'static [&'static str]) -> Self {
        self.aliases = names;
        self.keeps_aliases = true;
        self
    }

    const fn takes(mut self, argument: SlashArgument) -> Self {
        self.argument = argument;
        self
    }
}

/// Canonical built-in `/` slash commands.
pub const BUILTIN_SLASH_COMMANDS: &[SlashCommandSpec] = &[
    SlashCommandSpec::runtime(
        "/model",
        Agent,
        ["🎛", "[M]"],
        "Switch model or reasoning effort",
    )
    .takes(Optional),
    SlashCommandSpec::local(
        "/shape",
        Display,
        ["🎛", "[S]"],
        "Switch composer shape (box, band, claude, pi, borderless, rule, field, rail)",
    )
    .takes(Required),
    SlashCommandSpec::local(
        "/theme",
        Display,
        ["🎨", "[T]"],
        "Switch color theme (103 built-in palettes or custom JSON)",
    )
    .takes(Required),
    SlashCommandSpec::local(
        "/settings",
        System,
        ["🔧", "[*]"],
        "Show and change settings: approvals, sandbox, effort, memory, theme",
    )
    .takes(Optional),
    SlashCommandSpec::runtime(
        "/resume",
        Session,
        ["📂", "[R]"],
        "Go back to a saved session",
    )
    .takes(Optional),
    SlashCommandSpec::runtime(
        "/new",
        Session,
        ["🆕", "[N]"],
        "Start a new session. The current one stays saved",
    )
    .with_aliases(&["/fresh"]),
    SlashCommandSpec::runtime("/rename", Session, ["🔖", "[L]"], "Name this session")
        .takes(Required),
    SlashCommandSpec::runtime(
        "/branch",
        Session,
        ["🌿", "[Y]"],
        "List branches, switch to one, or make a new one",
    )
    .takes(Optional),
    SlashCommandSpec::runtime(
        "/fork",
        Session,
        ["🍴", "[F]"],
        "Copy this conversation into a new session and go on there",
    )
    .takes(Optional),
    SlashCommandSpec::runtime(
        "/tree",
        Session,
        ["🌳", "[^]"],
        "Show the forks and branches of this session",
    ),
    SlashCommandSpec::runtime(
        "/rewind",
        Session,
        ["⏪", "[<]"],
        "Rewind conversation to an earlier prompt and restore attachments",
    ),
    SlashCommandSpec::runtime(
        "/effort",
        Agent,
        ["💭", "[~]"],
        "Show or set how much the model reasons",
    )
    .with_aliases(&["/think"])
    .takes(Optional),
    SlashCommandSpec::runtime(
        "/provider",
        Agent,
        ["☁", "[V]"],
        "List or switch active LLM provider (9 supported)",
    )
    .with_aliases(&["/providers"])
    .takes(Optional),
    SlashCommandSpec::runtime(
        "/mode",
        Agent,
        ["⚙", "[O]"],
        "Switch agent mode (normal, plan, explore)",
    )
    .takes(Optional),
    SlashCommandSpec::runtime(
        "/plan",
        Agent,
        ["🗺", "[P]"],
        "Toggle structured planning mode",
    ),
    SlashCommandSpec::runtime(
        "/goal",
        Agent,
        ["🎯", "[G]"],
        "Set or inspect the active session goal",
    )
    .takes(Optional),
    SlashCommandSpec::runtime(
        "/btw",
        Agent,
        ["✎", "[?]"],
        "Ask a side question without adding to context",
    )
    .takes(Required),
    SlashCommandSpec::runtime(
        "/context",
        Context,
        ["📐", "[W]"],
        "Show how full the context window is",
    ),
    SlashCommandSpec::runtime(
        "/compact",
        Context,
        ["🗜", "[C]"],
        "Compact conversation context window",
    ),
    SlashCommandSpec::runtime(
        "/usage",
        Context,
        ["📈", "[U]"],
        "Show turns, tool calls, tokens and speed",
    )
    .with_aliases(&["/stats"]),
    SlashCommandSpec::runtime(
        "/swarm",
        Swarm,
        ["🐝", "[&]"],
        "Unified local swarm & zero-trust agent mesh",
    )
    .or(&["/mesh"])
    .takes(Optional),
    SlashCommandSpec::runtime(
        "/irc",
        Swarm,
        ["💬", "[:]"],
        "Chat with the agents: #channel or @member and a message",
    )
    .takes(Optional),
    SlashCommandSpec::runtime(
        "/forum",
        Knowledge,
        ["📚", "[J]"],
        "Browse, search and vote on what agents have learned",
    )
    .takes(Optional),
    SlashCommandSpec::runtime(
        "/board",
        Knowledge,
        ["📋", "[D]"],
        "Inspect governed blackboard state and dibs turf",
    ),
    SlashCommandSpec::runtime(
        "/beads",
        Knowledge,
        ["📿", "[B]"],
        "Inspect Verus-verified Beads task DAG & ready frontier",
    ),
    SlashCommandSpec::runtime(
        "/memory",
        Knowledge,
        ["🧠", "[E]"],
        "Inspect or recall Mnemopi cognitive memory",
    )
    .takes(Optional),
    SlashCommandSpec::runtime(
        "/tools",
        Workspace,
        ["🛠", "[#]"],
        "Inspect active tools and capabilities",
    ),
    // In front of `/export`, which writes a file: `/ex` and `/exp` find both.
    SlashCommandSpec::local(
        "/expand",
        Display,
        ["⤢", "[+]"],
        "Toggle expanded thinking and tool output (Ctrl+O)",
    ),
    SlashCommandSpec::runtime(
        "/export",
        Session,
        ["📤", "[>]"],
        "Write this session to a .md or .jsonl file in the workspace",
    )
    .takes(Optional),
    SlashCommandSpec::runtime(
        "/security",
        System,
        ["🔒", "[$]"],
        "Show approvals, sandbox and the rules for tools",
    )
    .with_aliases(&["/permissions"]),
    SlashCommandSpec::runtime(
        "/status",
        System,
        ["📊", "[%]"],
        "Show runtime status and token throughput",
    ),
    SlashCommandSpec::runtime(
        "/session",
        Session,
        ["🆔", "[I]"],
        "Show session, branch, and lease epoch info",
    ),
    SlashCommandSpec::runtime(
        "/doctor",
        System,
        ["🩺", "[!]"],
        "Run Verus kernel, confinement, provider, and tool health check",
    ),
    SlashCommandSpec::runtime(
        "/reload",
        System,
        ["🔄", "[@]"],
        "Reload configuration (/reload [keep|tree])",
    )
    .takes(Optional),
    SlashCommandSpec::local(
        "/copy",
        Display,
        ["📎", "[=]"],
        "Copy last answer or extract [code|cmd|link] blocks",
    )
    .takes(Optional),
    SlashCommandSpec::local(
        "/open",
        Display,
        ["🔗", "[O]"],
        "Open interactive link browser for transcript URLs (Alt+O)",
    ),
    SlashCommandSpec::local(
        "/setup",
        System,
        ["✨", "[W]"],
        "Launch 6-scene interactive first-run setup wizard",
    ),
    SlashCommandSpec::local(
        "/clear",
        Display,
        ["🧹", "[X]"],
        "Clear transcript and restore welcome card",
    ),
    SlashCommandSpec::local("/hotkeys", Display, ["🎹", "[K]"], "Show all key bindings"),
    SlashCommandSpec::local(
        "/help",
        Display,
        ["❓", "[H]"],
        "Show available slash commands and keybindings",
    ),
    SlashCommandSpec::local("/quit", Display, ["⏻", "[Q]"], "Exit interactive session")
        .with_aliases(&["/exit"]),
];
