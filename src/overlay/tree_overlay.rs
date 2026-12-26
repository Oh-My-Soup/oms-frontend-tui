//! Interactive `/tree` overlay: conversation branch/entry navigation, 6 filter modes,
//! entry jump, and inline label action.

use oms_contracts::BranchId;
use unicode_segmentation::UnicodeSegmentation;

use super::{SelectionStep, filter::FilterInput};
use crate::{
    slash::subsequence_score,
    tsp::{is_unicode_bidi_control, sanitize_single_line},
};

/// Maximum conversation tree nodes retained in the overlay (`CS-37`).
pub const MAX_TREE_OVERLAY_NODES: usize = 2_000;

/// Filter views supported by the `/tree` overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TreeFilter {
    Branches,
    #[default]
    Default,
    NoTools,
    UserOnly,
    LabeledOnly,
    All,
}

impl TreeFilter {
    /// All 6 filter modes in canonical cycle order.
    pub const ALL: [Self; 6] = [
        Self::Branches,
        Self::Default,
        Self::NoTools,
        Self::UserOnly,
        Self::LabeledOnly,
        Self::All,
    ];

    /// Short display label.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Branches => "branches",
            Self::Default => "default",
            Self::NoTools => "no-tools",
            Self::UserOnly => "user-only",
            Self::LabeledOnly => "labeled-only",
            Self::All => "all",
        }
    }

    /// Parse a `/tree <filter>` argument.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "branches" => Some(Self::Branches),
            "default" => Some(Self::Default),
            "no-tools" | "notools" => Some(Self::NoTools),
            "user-only" | "user" => Some(Self::UserOnly),
            "labeled-only" | "labeled" => Some(Self::LabeledOnly),
            "all" => Some(Self::All),
            _ => None,
        }
    }

    /// Cycle to the next filter mode (`Tab`).
    pub const fn cycle_next(self) -> Self {
        match self {
            Self::Branches => Self::Default,
            Self::Default => Self::NoTools,
            Self::NoTools => Self::UserOnly,
            Self::UserOnly => Self::LabeledOnly,
            Self::LabeledOnly => Self::All,
            Self::All => Self::Branches,
        }
    }
}

/// Semantic kind of one conversation tree node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreeNodeRole {
    User,
    Assistant,
    Tool,
    BranchPoint,
}

/// One conversation node shown in the interactive `/tree` overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeNodeEntry {
    pub entry_id: u64,
    pub parent_entry_id: Option<u64>,
    pub branch_id: BranchId,
    pub depth: usize,
    pub role: TreeNodeRole,
    pub summary: String,
    pub label: Option<String>,
    pub is_current: bool,
    pub timestamp_ms: u64,
}

impl TreeNodeEntry {
    pub fn sanitized(mut self) -> Self {
        self.summary = sanitize_single_line(&self.summary);
        self.label = self
            .label
            .as_deref()
            .map(sanitize_single_line)
            .filter(|val| !val.is_empty());
        self
    }

    fn matches_filter_mode(&self, mode: TreeFilter) -> bool {
        match mode {
            TreeFilter::Branches => self.role == TreeNodeRole::BranchPoint || self.is_current,
            TreeFilter::Default => self.role != TreeNodeRole::Tool || self.label.is_some(),
            TreeFilter::NoTools => self.role != TreeNodeRole::Tool,
            TreeFilter::UserOnly => self.role == TreeNodeRole::User,
            TreeFilter::LabeledOnly => self.label.is_some(),
            TreeFilter::All => true,
        }
    }

    fn matches_query(&self, query: &str) -> bool {
        if query.is_empty() {
            return true;
        }
        let id_str = format!("#{}", self.entry_id);
        let branch_str = format!("b{}", self.branch_id.as_u64());
        subsequence_score(query, &self.summary).is_some()
            || self
                .label
                .as_deref()
                .is_some_and(|lbl| subsequence_score(query, lbl).is_some())
            || subsequence_score(query, &id_str).is_some()
            || subsequence_score(query, &branch_str).is_some()
    }
}

/// Interactive `/tree` overlay state with filtering, jump, and inline label editing.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TreeOverlay {
    nodes: Vec<TreeNodeEntry>,
    mode: TreeFilter,
    filter: FilterInput,
    selected: usize,
    /// Whether the operator explicitly moved selection, edited the filter, switched filter mode,
    /// or started editing a label.
    selection_moved: bool,
    /// `(target_entry_id, draft_label)` when the operator pressed `Ctrl+L` to label a node.
    editing_label: Option<(u64, String)>,
}

impl TreeOverlay {
    /// Construct a `/tree` overlay with `nodes` and initial `mode`.
    pub fn new(nodes: Vec<TreeNodeEntry>, mode: TreeFilter) -> Self {
        let clean: Vec<TreeNodeEntry> = nodes
            .into_iter()
            .take(MAX_TREE_OVERLAY_NODES)
            .map(TreeNodeEntry::sanitized)
            .collect();
        let mut overlay = Self {
            nodes: clean,
            mode,
            filter: FilterInput::default(),
            selected: 0,
            selection_moved: false,
            editing_label: None,
        };
        if let Some(cur) = overlay.visible().iter().position(|node| node.is_current) {
            overlay.selected = cur;
        }
        overlay
    }

    /// Replace tree nodes (e.g. from host update). Preserves the highlighted node by `entry_id`
    /// only if the operator explicitly moved selection or edited a label; otherwise selects the
    /// new list's `is_current` node.
    pub fn set_nodes(&mut self, nodes: Vec<TreeNodeEntry>) {
        let prev_id = self
            .selection_moved
            .then(|| self.selected().map(|node| node.entry_id))
            .flatten();
        self.nodes = nodes
            .into_iter()
            .take(MAX_TREE_OVERLAY_NODES)
            .map(TreeNodeEntry::sanitized)
            .collect();
        let visible = self.visible();
        self.selected = match prev_id {
            Some(id) => visible
                .iter()
                .position(|node| node.entry_id == id)
                .unwrap_or_else(|| self.selected.min(visible.len().saturating_sub(1))),
            None => visible.iter().position(|node| node.is_current).unwrap_or(0),
        };
    }

    pub const fn mode(&self) -> TreeFilter {
        self.mode
    }

    /// Cycle through `branches|default|no-tools|user-only|labeled-only|all`.
    pub fn cycle_mode(&mut self) {
        self.mode = self.mode.cycle_next();
        self.selected = 0;
        self.selection_moved = true;
    }

    /// Switch explicitly to `mode`.
    pub fn set_mode(&mut self, mode: TreeFilter) {
        self.mode = mode;
        self.selected = 0;
        self.selection_moved = true;
    }

    pub fn filter(&self) -> &FilterInput {
        &self.filter
    }

    pub(crate) fn edit_filter(&mut self, edit: impl FnOnce(&mut FilterInput)) {
        edit(&mut self.filter);
        self.selected = 0;
        self.selection_moved = true;
    }

    pub fn editing_label(&self) -> Option<&str> {
        self.editing_label.as_ref().map(|(_, text)| text.as_str())
    }

    /// Entry ID targeted by an active inline label edit, if any.
    pub fn editing_label_entry_id(&self) -> Option<u64> {
        self.editing_label.as_ref().map(|(entry_id, _)| *entry_id)
    }

    /// Begin editing the label on the currently selected node (`Ctrl+L`), binding the edit to its
    /// `entry_id` so subsequent node refreshes cannot redirect the label to another entry.
    pub fn start_label_edit(&mut self) -> bool {
        let Some((entry_id, current_label)) = self
            .selected()
            .map(|node| (node.entry_id, node.label.clone().unwrap_or_default()))
        else {
            return false;
        };
        self.selection_moved = true;
        self.editing_label = Some((entry_id, current_label));
        true
    }

    /// Append a character to the inline label editor.
    pub fn push_label_char(&mut self, ch: char) {
        if let Some((_, buf)) = &mut self.editing_label {
            if !ch.is_control() && !is_unicode_bidi_control(ch) && buf.len() < 80 {
                buf.push(ch);
            }
        }
    }

    /// Remove the last grapheme cluster from the inline label editor.
    pub fn backspace_label(&mut self) {
        let Some((_, buf)) = &mut self.editing_label else {
            return;
        };
        if let Some((start, _)) = buf.grapheme_indices(true).next_back() {
            buf.truncate(start);
        }
    }

    /// Cancel inline label editing without modifying the node.
    pub fn cancel_label_edit(&mut self) {
        self.editing_label = None;
    }

    /// Commit the edited label to the captured target entry, returning `(entry_id, clean_label)`.
    pub fn commit_label_edit(&mut self) -> Option<(u64, String)> {
        let (entry_id, raw) = self.editing_label.take()?;
        let clean = sanitize_single_line(&raw);
        let node = self
            .nodes
            .iter_mut()
            .find(|node| node.entry_id == entry_id)?;
        node.label = (!clean.is_empty()).then_some(clean.clone());
        Some((entry_id, clean))
    }

    pub fn total(&self) -> usize {
        self.nodes.len()
    }

    pub fn visible(&self) -> Vec<&TreeNodeEntry> {
        let query = self.filter.text();
        self.nodes
            .iter()
            .filter(|node| node.matches_filter_mode(self.mode) && node.matches_query(query))
            .collect()
    }

    pub fn selected_index(&self) -> usize {
        let len = self.visible().len();
        self.selected.min(len.saturating_sub(1))
    }

    pub fn selected(&self) -> Option<&TreeNodeEntry> {
        self.visible().into_iter().nth(self.selected_index())
    }

    pub(crate) fn move_selection(&mut self, step: SelectionStep) {
        let len = self.visible().len();
        if len > 0 {
            self.selection_moved = true;
        }
        self.selected = step.apply(self.selected, len);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tree_overlay_supports_all_six_filters_and_inline_labeling() {
        let nodes = vec![
            TreeNodeEntry {
                entry_id: 1,
                parent_entry_id: None,
                branch_id: BranchId::new(1),
                depth: 0,
                role: TreeNodeRole::User,
                summary: "inspect parser".to_owned(),
                label: None,
                is_current: false,
                timestamp_ms: 100,
            },
            TreeNodeEntry {
                entry_id: 2,
                parent_entry_id: Some(1),
                branch_id: BranchId::new(1),
                depth: 1,
                role: TreeNodeRole::Tool,
                summary: "read_file Cargo.toml".to_owned(),
                label: None,
                is_current: false,
                timestamp_ms: 200,
            },
            TreeNodeEntry {
                entry_id: 3,
                parent_entry_id: Some(2),
                branch_id: BranchId::new(2),
                depth: 1,
                role: TreeNodeRole::BranchPoint,
                summary: "forked refactor".to_owned(),
                label: Some("checkpoint".to_owned()),
                is_current: true,
                timestamp_ms: 300,
            },
        ];

        let mut tree = TreeOverlay::new(nodes, TreeFilter::All);
        assert_eq!(tree.visible().len(), 3);
        tree.set_mode(TreeFilter::NoTools);
        assert_eq!(tree.visible().len(), 2);
        tree.set_mode(TreeFilter::UserOnly);
        assert_eq!(tree.visible().len(), 1);
        tree.set_mode(TreeFilter::LabeledOnly);
        assert_eq!(tree.visible().len(), 1);
        assert_eq!(tree.visible()[0].entry_id, 3);

        tree.set_mode(TreeFilter::UserOnly);
        assert!(tree.start_label_edit());
        for ch in "start".chars() {
            tree.push_label_char(ch);
        }
        assert_eq!(tree.commit_label_edit(), Some((1, "start".to_owned())));
        tree.set_mode(TreeFilter::LabeledOnly);
        assert_eq!(tree.visible().len(), 2);
    }

    #[test]
    fn backspace_in_a_label_deletes_a_whole_character() {
        let mut tree = TreeOverlay {
            editing_label: Some((1, "ok 👨‍👩‍👧".to_owned())),
            ..TreeOverlay::default()
        };
        tree.backspace_label();
        assert_eq!(tree.editing_label(), Some("ok "));
    }
}
