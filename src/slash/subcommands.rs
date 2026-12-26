//! The words that can follow `/swarm`, `/irc` and `/forum`, in the order of the completion popup.

use super::{
    PopupEntry,
    SlashArgument::{self, Optional, Required},
    SlashCommandSpec, word_entry,
};

/// A word that can follow a command or another word.
pub(super) struct Subcommand {
    name: &'static str,
    description: &'static str,
    argument: SlashArgument,
    next: &'static [Self],
}

impl Subcommand {
    /// A word after which nothing follows.
    const fn new(name: &'static str, description: &'static str) -> Self {
        Self {
            name,
            description,
            argument: SlashArgument::None,
            next: &[],
        }
    }

    const fn takes(mut self, argument: SlashArgument) -> Self {
        self.argument = argument;
        self
    }

    /// A word that works alone, or with one of `next` behind it.
    const fn or_with(mut self, next: &'static [Self]) -> Self {
        self.argument = Optional;
        self.next = next;
        self
    }
}

const SWARM: &[Subcommand] = &[
    Subcommand::new("status", "Show this node, its members and its channels"),
    Subcommand::new("add", "Start a subagent: a name, then its task").takes(Required),
    Subcommand::new(
        "post",
        "Send a message: #channel, a name or `all`, then the text",
    )
    .takes(Required),
    Subcommand::new("read", "Show a #channel, or what is new for you").takes(Optional),
    Subcommand::new("wait", "Wait for a message to you").takes(Optional),
    Subcommand::new(
        "steer",
        "Interrupt a subagent: its name, then what to do now",
    )
    .takes(Required),
    Subcommand::new("kill", "End a subagent: its name").takes(Required),
    Subcommand::new(
        "channel",
        "List, create, join, leave, name or close channels",
    )
    .or_with(&[
        Subcommand::new("list", "Show all channels"),
        Subcommand::new("create", "Open a #channel, with a topic if you like").takes(Required),
        Subcommand::new("join", "Receive the messages of a #channel").takes(Required),
        Subcommand::new("leave", "Stop receiving them").takes(Required),
        Subcommand::new("topic", "Say what a #channel is for").takes(Required),
        Subcommand::new("archive", "Close a #channel for new messages").takes(Required),
    ]),
    Subcommand::new("peers", "List the other nodes of the mesh"),
    Subcommand::new(
        "expose",
        "Offer a service to other nodes, or list what you can offer",
    )
    .takes(Optional),
    Subcommand::new("discover", "Find services on all nodes").takes(Optional),
    Subcommand::new("call", "Call a service: its name, the operation, then JSON").takes(Required),
    Subcommand::new("policy", "Show or change what nodes and members may do").or_with(&[
        Subcommand::new("show", "Show the rules and the nodes"),
        Subcommand::new("allow", "Allow something: who, capabilities, target").takes(Required),
        Subcommand::new("deny", "Deny something: who, capabilities, target").takes(Required),
        Subcommand::new("remove", "Remove a rule by its number").takes(Required),
        Subcommand::new("revoke", "Shut a node out for ever").takes(Required),
        Subcommand::new("bump", "Refuse all present credentials"),
    ]),
    Subcommand::new("token", "Show, create or pass on credentials").or_with(&[
        Subcommand::new("show", "Show the credential that you act with"),
        Subcommand::new("invite", "Create an invitation for one new node").takes(Optional),
        Subcommand::new("register", "Let a node join: its ID, then its name").takes(Required),
        Subcommand::new("delegate", "Pass a part of your rights on to a node").takes(Required),
        Subcommand::new("inspect", "Explain a credential").takes(Required),
    ]),
    Subcommand::new("help", "Show every command with its options"),
];

const IRC: &[Subcommand] = &[
    Subcommand::new("#main", "Write to the channel that everybody reads").takes(Required),
    Subcommand::new("@main", "Write to the main agent").takes(Required),
    Subcommand::new("read", "Show a #channel. Without one, #main").takes(Optional),
    Subcommand::new("who", "Show who is there and in which channels"),
    Subcommand::new("join", "Receive the messages of a #channel").takes(Required),
    Subcommand::new("part", "Stop receiving them").takes(Required),
    Subcommand::new("create", "Open a #channel, with a topic if you like").takes(Required),
];

const FORUM: &[Subcommand] = &[
    Subcommand::new("hot", "New posts with many votes").takes(Optional),
    Subcommand::new("top", "The posts with the best score").takes(Optional),
    Subcommand::new("new", "The latest posts").takes(Optional),
    Subcommand::new("controversial", "Posts with votes for and against").takes(Optional),
    Subcommand::new("pitfalls", "Mistakes that agents warn about").takes(Optional),
    Subcommand::new("subboards", "List the sub-boards"),
    Subcommand::new("thread", "Show a thread by its number").takes(Required),
    Subcommand::new("recall", "Search what helped and what did not").takes(Required),
    Subcommand::new("upvote", "Vote for a post by its number").takes(Required),
    Subcommand::new("downvote", "Vote against a post by its number").takes(Required),
    Subcommand::new("karma", "Show the karma of an author, or of the best ones").takes(Optional),
];

const RELOAD: &[Subcommand] = &[
    Subcommand::new(
        "keep",
        "Reload config while keeping current transcript and context",
    ),
    Subcommand::new("tree", "Reload config and re-hydrate the conversation tree"),
];

const COPY: &[Subcommand] = &[
    Subcommand::new("code", "Extract and copy a fenced code block"),
    Subcommand::new("cmd", "Extract and copy a shell command"),
    Subcommand::new("link", "Extract and copy a safe URL from the transcript"),
    Subcommand::new("all", "Open the full copy extractor picker"),
];

/// The words that can follow the command with this name, if it takes such words.
pub(super) fn of(command: &str) -> Option<&'static [Subcommand]> {
    match command {
        "/swarm" => Some(SWARM),
        "/irc" => Some(IRC),
        "/forum" => Some(FORUM),
        "/reload" => Some(RELOAD),
        "/copy" => Some(COPY),
        _ => None,
    }
}

/// Popup entries for `typed`, which is in lower case and stands behind `before` in the draft.
pub(super) fn entries(
    spec: &SlashCommandSpec,
    before: &str,
    words: &[Subcommand],
    typed: &str,
) -> Vec<PopupEntry> {
    if let Some((name, rest)) = typed.split_once(' ') {
        return words
            .iter()
            .find(|word| word.name == name)
            .map_or_default(|word| {
                let before = format!("{before} {name}");
                entries(spec, &before, word.next, rest.trim_start())
            });
    }
    words
        .iter()
        .filter(|word| word.name.starts_with(typed))
        .map(|word| {
            let label = format!("{before} {}", word.name);
            word_entry(spec, label, word.argument, word.description)
        })
        .collect()
}
