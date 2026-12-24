//! Interactive Thinking Effort Selector overlay (`P0-25`).

use super::{SelectionStep, filter::FilterInput};
use crate::theme::ThinkingEffort;

/// All 7 reasoning effort levels in display order with descriptions.
pub const THINKING_EFFORT_OPTIONS: &[(ThinkingEffort, &str)] = &[
    (ThinkingEffort::Off, "Disable extended reasoning"),
    (ThinkingEffort::Minimal, "Minimal reasoning tokens"),
    (ThinkingEffort::Low, "Fast, lightweight reasoning"),
    (ThinkingEffort::Medium, "Balanced depth and latency"),
    (ThinkingEffort::High, "Thorough multi-step reasoning"),
    (ThinkingEffort::Xhigh, "Deep reasoning for hard tasks"),
    (ThinkingEffort::Max, "Maximum model reasoning budget"),
];

/// Interactive Thinking Effort Selector overlay state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThinkingSelector {
    current: ThinkingEffort,
    selected: usize,
    filter: FilterInput,
}

impl ThinkingSelector {
    /// Open the thinking effort selector highlighting `current`.
    pub fn new(current: ThinkingEffort) -> Self {
        let selected = THINKING_EFFORT_OPTIONS
            .iter()
            .position(|(effort, _)| *effort == current)
            .unwrap_or(0);
        Self {
            current,
            selected,
            filter: FilterInput::default(),
        }
    }

    pub const fn current(&self) -> ThinkingEffort {
        self.current
    }

    pub fn filter(&self) -> &FilterInput {
        &self.filter
    }

    pub(crate) fn edit_filter(&mut self, edit: impl FnOnce(&mut FilterInput)) {
        edit(&mut self.filter);
        self.selected = 0;
    }

    /// Matching effort options for the current filter.
    pub fn visible(&self) -> Vec<(ThinkingEffort, &'static str)> {
        THINKING_EFFORT_OPTIONS
            .iter()
            .copied()
            .filter(|(effort, desc)| self.filter.matches([effort.as_str(), *desc]))
            .collect()
    }

    pub fn selected_index(&self) -> usize {
        let len = self.visible().len();
        self.selected.min(len.saturating_sub(1))
    }

    pub fn selected(&self) -> Option<ThinkingEffort> {
        self.visible()
            .into_iter()
            .nth(self.selected_index())
            .map(|(effort, _)| effort)
    }

    pub(crate) fn move_selection(&mut self, step: SelectionStep) {
        self.selected = step.apply(self.selected, self.visible().len());
    }
}
