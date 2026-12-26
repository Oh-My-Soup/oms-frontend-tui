//! Registry of 40 built-in per-tool transcript presenters (`ToolPresenterRegistry`) and
//! consecutive `read_file` group collapsing (`ReadGroupCollapse`).
//!
//! All presented strings are sanitized via [`crate::tsp::sanitize_terminal_text`] and NEVER
//! emit raw ANSI from tool payloads (`R16`).

mod builtin;
mod formatters;
mod read_group;

use std::collections::BTreeMap;

pub use self::{
    builtin::{BUILTIN_TOOL_PRESENTER_NAMES, builtin_presenter_count},
    read_group::{ReadGroupCollapse, TranscriptGroupItem, collapse_consecutive_reads},
};
use crate::{
    app::ToolExecutionView,
    theme::OmsTheme,
    tsp::{sanitize_single_line, sanitize_terminal_text},
};

/// Semantic category for visual accenting of a tool presenter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ToolPresenterCategory {
    Files,
    Edit,
    Shell,
    Search,
    Web,
    Diagnostics,
    Remote,
    Integration,
    UiAutomation,
    Coordination,
    Knowledge,
    Vcs,
    Eval,
    Interaction,
    Planning,
    Jobs,
    Generic,
}

/// Visual line classification inside a [`PresentedToolCard`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ToolLineKind {
    Normal,
    Added,
    Removed,
    HunkHeader,
    Path,
    Code,
    Dim,
    Accent,
    Success,
    Warning,
    Error,
}

/// One sanitized, styled line inside a presented tool card body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresentedToolLine {
    pub text: String,
    pub kind: ToolLineKind,
}

impl PresentedToolLine {
    pub fn new(text: impl Into<String>, kind: ToolLineKind) -> Self {
        Self {
            text: text.into(),
            kind,
        }
    }
}

/// Structured presentation emitted by a per-tool presenter for [`crate::render`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresentedToolCard {
    pub presenter_name: &'static str,
    pub category: ToolPresenterCategory,
    pub icon: &'static str,
    pub subtitle: String,
    pub summary_badges: Vec<String>,
    pub body_lines: Vec<PresentedToolLine>,
    pub collapsed_limit: usize,
}

/// Pure presentation function formatting one [`ToolExecutionView`] into a [`PresentedToolCard`].
pub type ToolPresenterFn = fn(&ToolExecutionView, &OmsTheme) -> PresentedToolCard;

/// Registry mapping canonical tool names and aliases to specialized transcript presenters.
#[derive(Clone)]
pub struct ToolPresenterRegistry {
    presenters: BTreeMap<String, ToolPresenterFn>,
    aliases: BTreeMap<String, String>,
}

impl std::fmt::Debug for ToolPresenterRegistry {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ToolPresenterRegistry")
            .field("presenter_count", &self.presenters.len())
            .field("alias_count", &self.aliases.len())
            .finish()
    }
}

impl Default for ToolPresenterRegistry {
    fn default() -> Self {
        Self::with_builtins()
    }
}

impl ToolPresenterRegistry {
    /// Construct a registry pre-populated with all 40 built-in per-tool presenters and aliases.
    pub fn with_builtins() -> Self {
        let mut reg = Self {
            presenters: BTreeMap::new(),
            aliases: BTreeMap::new(),
        };
        builtin::register_all_builtins(&mut reg);
        reg
    }

    /// Register or override a presenter for `canonical_name`.
    pub fn register(&mut self, canonical_name: impl Into<String>, presenter: ToolPresenterFn) {
        self.presenters
            .insert(canonical_name.into().to_ascii_lowercase(), presenter);
    }

    /// Register an alias resolving to an existing canonical presenter name.
    pub fn register_alias(&mut self, alias: impl Into<String>, canonical_name: impl Into<String>) {
        self.aliases.insert(
            alias.into().to_ascii_lowercase(),
            canonical_name.into().to_ascii_lowercase(),
        );
    }

    /// Number of distinct canonical presenters registered.
    pub fn len(&self) -> usize {
        self.presenters.len()
    }

    pub fn is_empty(&self) -> bool {
        self.presenters.is_empty()
    }

    /// All registered canonical presenter names in sorted order.
    pub fn presenter_names(&self) -> Vec<&str> {
        self.presenters.keys().map(String::as_str).collect()
    }

    /// Look up the presenter matching `tool_name` (exact, alias, or namespace prefix).
    pub fn lookup(&self, tool_name: &str) -> Option<ToolPresenterFn> {
        let normalized = tool_name.trim().to_ascii_lowercase();
        if let Some(&func) = self.presenters.get(&normalized) {
            return Some(func);
        }
        if let Some(target) = self.aliases.get(&normalized) {
            if let Some(&func) = self.presenters.get(target) {
                return Some(func);
            }
        }
        // Prefix routing for namespaced external/MCP/LSP/Git/Browser tools.
        let prefix_target = if normalized.starts_with("mcp__") || normalized.starts_with("mcp_") {
            Some("mcp")
        } else if normalized.starts_with("lsp_") {
            Some("lsp")
        } else if normalized.starts_with("dap_") || normalized.starts_with("debug_") {
            Some("dap")
        } else if normalized.starts_with("browser_") {
            Some("browser")
        } else if normalized.starts_with("desktop_") || normalized.starts_with("gui_") {
            Some("desktop")
        } else if normalized.starts_with("git_") {
            Some("git")
        } else if normalized.starts_with("github_") || normalized.starts_with("gitlab_") {
            Some("forge")
        } else if normalized.starts_with("board_") {
            Some("board")
        } else if normalized.starts_with("beads_") || normalized.starts_with("bead_") {
            Some("beads")
        } else if normalized.starts_with("memory_") || normalized.starts_with("mnemopi_") {
            Some("memory")
        } else if normalized.starts_with("mesh_") || normalized.starts_with("subagent_") {
            Some("mesh")
        } else if normalized.starts_with("ssh_") {
            Some("ssh")
        } else {
            None
        };
        prefix_target.and_then(|key| self.presenters.get(key).copied())
    }

    /// Present `tool` using the best matching presenter, falling back to the generic presenter,
    /// and enforce `R16` escape sanitization across every returned string field.
    pub fn present(&self, tool: &ToolExecutionView, theme: &OmsTheme) -> PresentedToolCard {
        let func = self
            .lookup(&tool.tool_name)
            .unwrap_or(builtin::present_generic);
        let mut card = func(tool, theme);
        card.subtitle = sanitize_single_line(&card.subtitle);
        for badge in &mut card.summary_badges {
            *badge = sanitize_single_line(badge);
        }
        card.summary_badges.retain(|badge| !badge.is_empty());
        for line in &mut card.body_lines {
            line.text = sanitize_terminal_text(&line.text).replace(['\r', '\n'], " ");
        }
        card
    }
}
