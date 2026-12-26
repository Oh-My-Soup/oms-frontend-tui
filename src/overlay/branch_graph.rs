//! Visual branch graph picker (`Alt+B`, `BranchGraphOverlay`) drawing a multi-lane
//! commit/branch topology graph in Unicode or ASCII.

use std::collections::BTreeMap;

use oms_contracts::BranchId;

use super::{SelectionStep, filter::FilterInput};
use crate::tsp::sanitize_single_line;

/// Maximum branches rendered in the visual branch graph picker (`CS-37`).
pub const MAX_BRANCH_GRAPH_NODES: usize = 256;

/// One session branch node in the visual branch graph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchGraphNode {
    pub branch_id: BranchId,
    pub parent_branch_id: Option<BranchId>,
    pub label: String,
    pub tip_summary: String,
    pub entry_count: usize,
    pub is_current: bool,
    pub timestamp_ms: u64,
}

/// Computed graph row containing lane rail glyphs alongside its branch metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchGraphRow {
    pub node: BranchGraphNode,
    pub lane: usize,
    pub unicode_rail: String,
    pub ascii_rail: String,
}

/// Interactive visual branch graph picker (`Alt+B`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BranchGraphOverlay {
    rows: Vec<BranchGraphRow>,
    filter: FilterInput,
    selected: usize,
}

impl BranchGraphOverlay {
    /// Build a visual branch graph from `nodes`, assigning lanes and rendering lane rails.
    pub fn new(nodes: Vec<BranchGraphNode>) -> Self {
        let sanitized: Vec<BranchGraphNode> = nodes
            .into_iter()
            .take(MAX_BRANCH_GRAPH_NODES)
            .map(|node| BranchGraphNode {
                branch_id: node.branch_id,
                parent_branch_id: node.parent_branch_id,
                label: sanitize_single_line(&node.label),
                tip_summary: sanitize_single_line(&node.tip_summary),
                entry_count: node.entry_count,
                is_current: node.is_current,
                timestamp_ms: node.timestamp_ms,
            })
            .collect();

        let rows = compute_graph_rows(sanitized);
        let selected = rows.iter().position(|row| row.node.is_current).unwrap_or(0);
        Self {
            rows,
            filter: FilterInput::default(),
            selected,
        }
    }

    pub fn filter(&self) -> &FilterInput {
        &self.filter
    }

    pub(crate) fn edit_filter(&mut self, edit: impl FnOnce(&mut FilterInput)) {
        edit(&mut self.filter);
        self.selected = 0;
    }

    pub fn total(&self) -> usize {
        self.rows.len()
    }

    pub fn visible(&self) -> Vec<&BranchGraphRow> {
        self.rows
            .iter()
            .filter(|row| {
                let id_str = format!("b{}", row.node.branch_id.as_u64());
                self.filter.matches([
                    row.node.label.as_str(),
                    row.node.tip_summary.as_str(),
                    id_str.as_str(),
                ])
            })
            .collect()
    }

    pub fn selected_index(&self) -> usize {
        let len = self.visible().len();
        self.selected.min(len.saturating_sub(1))
    }

    pub fn selected(&self) -> Option<&BranchGraphRow> {
        self.visible().into_iter().nth(self.selected_index())
    }

    pub(crate) fn move_selection(&mut self, step: SelectionStep) {
        self.selected = step.apply(self.selected, self.visible().len());
    }
}

fn compute_graph_rows(nodes: Vec<BranchGraphNode>) -> Vec<BranchGraphRow> {
    let mut lane_by_branch: BTreeMap<u64, usize> = BTreeMap::new();
    let mut next_lane = 0usize;
    let mut child_counts: BTreeMap<u64, usize> = BTreeMap::new();

    for node in &nodes {
        let id = node.branch_id.as_u64();
        let lane = match node.parent_branch_id {
            None => {
                let assigned = next_lane;
                next_lane = next_lane.saturating_add(1).min(8);
                assigned
            }
            Some(parent) => {
                let p_id = parent.as_u64();
                let count = child_counts.entry(p_id).or_insert(0);
                let assigned = if *count == 0 {
                    lane_by_branch.get(&p_id).copied().unwrap_or(0)
                } else {
                    let fresh = next_lane;
                    next_lane = next_lane.saturating_add(1).min(8);
                    fresh
                };
                *count = count.saturating_add(1);
                assigned
            }
        };
        lane_by_branch.insert(id, lane);
    }

    let total_lanes = next_lane.max(1);
    let mut rows = Vec::with_capacity(nodes.len());
    for node in nodes {
        let lane = lane_by_branch
            .get(&node.branch_id.as_u64())
            .copied()
            .unwrap_or(0);
        let parent_lane = node
            .parent_branch_id
            .and_then(|pid| lane_by_branch.get(&pid.as_u64()).copied());
        let is_fork = parent_lane.is_some_and(|p_lane| p_lane != lane);

        let mut u_rail = String::new();
        let mut a_rail = String::new();
        for col in 0..total_lanes {
            if col == lane {
                if node.is_current {
                    u_rail.push_str("● ");
                    a_rail.push_str("* ");
                } else if is_fork {
                    u_rail.push_str("╭○");
                    a_rail.push_str("+o");
                } else {
                    u_rail.push_str("○ ");
                    a_rail.push_str("o ");
                }
            } else if is_fork
                && parent_lane
                    .is_some_and(|p_lane| col >= p_lane.min(lane) && col <= p_lane.max(lane))
            {
                u_rail.push_str("├─");
                a_rail.push_str("|-");
            } else {
                u_rail.push_str("│ ");
                a_rail.push_str("| ");
            }
        }
        rows.push(BranchGraphRow {
            node,
            lane,
            unicode_rail: u_rail,
            ascii_rail: a_rail,
        });
    }
    rows
}
