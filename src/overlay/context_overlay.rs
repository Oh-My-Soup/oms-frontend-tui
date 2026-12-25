//! Interactive `/context` token breakdown + subagent tree overlay (`ContextOverlay`).

use super::{SelectionStep, filter::FilterInput};
use crate::{app::TranscriptEntry, tsp::sanitize_single_line};

/// Maximum context categories tracked (`CS-37`).
pub const MAX_CONTEXT_CATEGORIES: usize = 32;

/// Maximum subagent tree nodes tracked (`CS-37`).
pub const MAX_SUBAGENT_TREE_NODES: usize = 128;

/// Active tab inside [`ContextOverlay`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ContextOverlayTab {
    #[default]
    Breakdown,
    Subagents,
}

impl ContextOverlayTab {
    pub const fn toggle(self) -> Self {
        match self {
            Self::Breakdown => Self::Subagents,
            Self::Subagents => Self::Breakdown,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Breakdown => "Token Breakdown",
            Self::Subagents => "Subagent Tree",
        }
    }
}

/// One token-usage category inside `/context` (e.g., system prompt, tools, user messages).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextBreakdownCategory {
    pub id: String,
    pub label: String,
    pub tokens: u64,
    pub entry_count: usize,
    pub previews: Vec<String>,
}

/// One subagent node displayed in the `/context` Subagent Tree tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentTreeNode {
    pub agent_id: String,
    pub parent_id: Option<String>,
    pub role: String,
    pub model: String,
    pub status: String,
    pub tokens_used: u64,
    pub context_window: u64,
    pub depth: usize,
}

/// Interactive `/context` overlay showing a stacked token occupancy meter, category breakdown
/// with drill-down previews, and the active subagent tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextOverlay {
    used_tokens: u64,
    window_tokens: u64,
    categories: Vec<ContextBreakdownCategory>,
    subagents: Vec<SubagentTreeNode>,
    tab: ContextOverlayTab,
    drilled_category: Option<String>,
    filter: FilterInput,
    selected: usize,
}

impl ContextOverlay {
    /// Construct a `/context` overlay from explicit host-provided breakdown & subagent tree data.
    pub fn new(
        used_tokens: u64,
        window_tokens: u64,
        categories: Vec<ContextBreakdownCategory>,
        subagents: Vec<SubagentTreeNode>,
    ) -> Self {
        Self {
            used_tokens,
            window_tokens,
            categories: categories
                .into_iter()
                .take(MAX_CONTEXT_CATEGORIES)
                .map(|cat| ContextBreakdownCategory {
                    id: sanitize_single_line(&cat.id),
                    label: sanitize_single_line(&cat.label),
                    tokens: cat.tokens,
                    entry_count: cat.entry_count,
                    previews: cat
                        .previews
                        .into_iter()
                        .take(32)
                        .map(|line| sanitize_single_line(&line))
                        .collect(),
                })
                .collect(),
            subagents: subagents
                .into_iter()
                .take(MAX_SUBAGENT_TREE_NODES)
                .map(|node| SubagentTreeNode {
                    agent_id: sanitize_single_line(&node.agent_id),
                    parent_id: node.parent_id.as_deref().map(sanitize_single_line),
                    role: sanitize_single_line(&node.role),
                    model: sanitize_single_line(&node.model),
                    status: sanitize_single_line(&node.status),
                    tokens_used: node.tokens_used,
                    context_window: node.context_window,
                    depth: node.depth.min(8),
                })
                .collect(),
            tab: ContextOverlayTab::Breakdown,
            drilled_category: None,
            filter: FilterInput::default(),
            selected: 0,
        }
    }

    /// Estimate a live breakdown directly from the in-memory transcript when the host has not
    /// provided detailed category counts yet.
    pub fn estimate_from_transcript(
        transcript: &[TranscriptEntry],
        used_tokens: u64,
        window_tokens: u64,
        subagents: Vec<SubagentTreeNode>,
    ) -> Self {
        let mut prompt_tokens = 0u64;
        let mut user_count = 0usize;
        let mut user_previews = Vec::new();
        let mut asst_tokens = 0u64;
        let mut asst_count = 0usize;
        let mut asst_previews = Vec::new();
        let mut tool_tokens = 0u64;
        let mut tool_count = 0usize;
        let mut tool_previews = Vec::new();

        for entry in transcript {
            match entry {
                TranscriptEntry::User { text } => {
                    user_count += 1;
                    prompt_tokens = prompt_tokens.saturating_add(estimate_tokens(text));
                    if user_previews.len() < 16 {
                        user_previews.push(sanitize_single_line(text));
                    }
                }
                TranscriptEntry::Assistant { text, .. } => {
                    asst_count += 1;
                    asst_tokens = asst_tokens.saturating_add(estimate_tokens(text));
                    if asst_previews.len() < 16 {
                        asst_previews.push(sanitize_single_line(text));
                    }
                }
                TranscriptEntry::Tool(tool) => {
                    tool_count += 1;
                    let chars: usize = tool.output_text.iter().map(String::len).sum();
                    tool_tokens =
                        tool_tokens.saturating_add(u64::try_from(chars / 4).unwrap_or(0).max(8));
                    if tool_previews.len() < 16 {
                        tool_previews.push(format!(
                            "{}: {}",
                            tool.tool_name,
                            tool.terminal_summary.as_deref().unwrap_or("ok")
                        ));
                    }
                }
                TranscriptEntry::Notice { .. } => {}
            }
        }

        let categories = vec![
            ContextBreakdownCategory {
                id: "user-messages".to_owned(),
                label: "User Messages".to_owned(),
                tokens: prompt_tokens,
                entry_count: user_count,
                previews: user_previews,
            },
            ContextBreakdownCategory {
                id: "assistant-messages".to_owned(),
                label: "Assistant Messages".to_owned(),
                tokens: asst_tokens,
                entry_count: asst_count,
                previews: asst_previews,
            },
            ContextBreakdownCategory {
                id: "tool-output".to_owned(),
                label: "Tool Calls & Output".to_owned(),
                tokens: tool_tokens,
                entry_count: tool_count,
                previews: tool_previews,
            },
        ];
        let computed_used = if used_tokens > 0 {
            used_tokens
        } else {
            prompt_tokens
                .saturating_add(asst_tokens)
                .saturating_add(tool_tokens)
        };
        Self::new(computed_used, window_tokens, categories, subagents)
    }

    pub const fn used_tokens(&self) -> u64 {
        self.used_tokens
    }

    pub const fn window_tokens(&self) -> u64 {
        self.window_tokens
    }

    /// Context window occupancy percentage (`0..=100`).
    pub fn occupancy_percent(&self) -> u8 {
        if self.window_tokens == 0 {
            return 0;
        }
        let pct = self
            .used_tokens
            .saturating_mul(100)
            .checked_div(self.window_tokens)
            .unwrap_or(0)
            .min(100);
        u8::try_from(pct).unwrap_or(100)
    }

    pub const fn active_tab(&self) -> ContextOverlayTab {
        self.tab
    }

    pub fn toggle_tab(&mut self) {
        self.tab = self.tab.toggle();
        self.drilled_category = None;
        self.selected = 0;
    }

    pub fn drilled_category(&self) -> Option<&ContextBreakdownCategory> {
        let id = self.drilled_category.as_deref()?;
        self.categories.iter().find(|cat| cat.id == id)
    }

    /// Drill into the currently selected category when on the Breakdown tab.
    pub fn drill_selected(&mut self) -> bool {
        if self.tab != ContextOverlayTab::Breakdown || self.drilled_category.is_some() {
            return false;
        }
        let Some(cat) = self
            .visible_categories()
            .get(self.selected_index())
            .copied()
        else {
            return false;
        };
        self.drilled_category = Some(cat.id.clone());
        self.selected = 0;
        true
    }

    /// Exit category drill-down back to overview. Returns `true` if previously drilled in.
    pub fn exit_drill(&mut self) -> bool {
        if self.drilled_category.take().is_some() {
            self.selected = 0;
            true
        } else {
            false
        }
    }

    pub fn filter(&self) -> &FilterInput {
        &self.filter
    }

    pub(crate) fn edit_filter(&mut self, edit: impl FnOnce(&mut FilterInput)) {
        edit(&mut self.filter);
        self.selected = 0;
    }

    pub fn visible_categories(&self) -> Vec<&ContextBreakdownCategory> {
        self.categories
            .iter()
            .filter(|cat| self.filter.matches([cat.id.as_str(), cat.label.as_str()]))
            .collect()
    }

    pub fn visible_subagents(&self) -> Vec<&SubagentTreeNode> {
        self.subagents
            .iter()
            .filter(|node| {
                self.filter.matches([
                    node.agent_id.as_str(),
                    node.role.as_str(),
                    node.model.as_str(),
                    node.status.as_str(),
                ])
            })
            .collect()
    }

    pub fn visible_len(&self) -> usize {
        if let Some(cat) = self.drilled_category() {
            return cat.previews.len();
        }
        match self.tab {
            ContextOverlayTab::Breakdown => self.visible_categories().len(),
            ContextOverlayTab::Subagents => self.visible_subagents().len(),
        }
    }

    pub fn selected_index(&self) -> usize {
        self.selected.min(self.visible_len().saturating_sub(1))
    }

    pub(crate) fn move_selection(&mut self, step: SelectionStep) {
        self.selected = step.apply(self.selected, self.visible_len());
    }
}

fn estimate_tokens(text: &str) -> u64 {
    let bytes = u64::try_from(text.len()).unwrap_or(u64::MAX);
    bytes.saturating_add(3) / 4
}
