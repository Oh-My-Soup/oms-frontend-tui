//! Searchable Model Picker / Hub (`Alt+P` session-temp vs `Alt+M` persistent, provider grouping,
//! and pricing/context badges).

use super::{SelectionStep, filter::FilterInput};
use crate::{slash::subsequence_score, tsp::sanitize_single_line};

/// Maximum models retained in the picker (`CS-37`).
pub const MAX_MODEL_PICKER_ENTRIES: usize = 512;

/// One selectable model entry in the Model Picker/Hub.
#[derive(Debug, Clone)]
pub struct ModelPickerEntry {
    pub model_id: String,
    pub display_name: String,
    pub provider: String,
    pub context_window: u64,
    pub input_cost_per_million: Option<f64>,
    pub output_cost_per_million: Option<f64>,
    pub supports_thinking: bool,
    pub supports_vision: bool,
    pub is_active: bool,
}

impl PartialEq for ModelPickerEntry {
    fn eq(&self, other: &Self) -> bool {
        self.model_id == other.model_id
            && self.display_name == other.display_name
            && self.provider == other.provider
            && self.context_window == other.context_window
            && opt_f64_eq(self.input_cost_per_million, other.input_cost_per_million)
            && opt_f64_eq(self.output_cost_per_million, other.output_cost_per_million)
            && self.supports_thinking == other.supports_thinking
            && self.supports_vision == other.supports_vision
            && self.is_active == other.is_active
    }
}

/// Sound because [`PartialEq`] compares optional cost floats via canonical `f64` bit keys, which
/// define a total equivalence relation across all `f64` bit patterns (including `NaN` and `-0.0`).
impl Eq for ModelPickerEntry {}

fn canonical_f64_bits(val: f64) -> Option<u64> {
    if val.is_nan() {
        None
    } else {
        // IEEE 754: `-0.0 + 0.0` normalizes to `+0.0` without altering any other finite/infinite value.
        Some((val + 0.0).to_bits())
    }
}

fn opt_f64_eq(left: Option<f64>, right: Option<f64>) -> bool {
    match (left, right) {
        (Some(lhs), Some(rhs)) => canonical_f64_bits(lhs) == canonical_f64_bits(rhs),
        (None, None) => true,
        _ => false,
    }
}

impl ModelPickerEntry {
    /// Sanitize all display fields against terminal escape injection and drop non-finite costs.
    pub fn sanitized(mut self) -> Self {
        self.model_id = sanitize_single_line(&self.model_id);
        self.display_name = sanitize_single_line(&self.display_name);
        self.provider = sanitize_single_line(&self.provider);
        self.input_cost_per_million = self
            .input_cost_per_million
            .filter(|cost| cost.is_finite() && *cost >= 0.0);
        self.output_cost_per_million = self
            .output_cost_per_million
            .filter(|cost| cost.is_finite() && *cost >= 0.0);
        self
    }

    /// Format compact pricing badge (e.g. `$3/$15`) when pricing metadata is present.
    pub fn pricing_badge(&self) -> Option<String> {
        match (self.input_cost_per_million, self.output_cost_per_million) {
            (Some(inp), Some(out)) if inp.is_finite() && out.is_finite() => {
                Some(format!("${inp:.2}/${out:.2}"))
            }
            _ => None,
        }
    }

    fn match_score(&self, query: &str) -> Option<i64> {
        if query.is_empty() {
            return Some(0);
        }
        let best = [
            subsequence_score(query, &self.model_id),
            subsequence_score(query, &self.display_name),
            subsequence_score(query, &self.provider).map(|score| score / 2),
        ]
        .into_iter()
        .flatten()
        .max()?;
        Some(best)
    }
}

/// Interactive Model Picker / Hub overlay state.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ModelPicker {
    entries: Vec<ModelPickerEntry>,
    filter: FilterInput,
    selected: usize,
    /// `false` = `Alt+P` session-temporary switch, `true` = `Alt+M` persistent default.
    persistent: bool,
    /// Whether the operator explicitly moved selection or edited the filter.
    selection_moved: bool,
}

impl ModelPicker {
    /// Open a model picker populated with `entries` in session-temp (`!persistent`) or
    /// persistent (`persistent`) mode.
    pub fn new(entries: Vec<ModelPickerEntry>, persistent: bool) -> Self {
        let mut clean: Vec<ModelPickerEntry> = entries
            .into_iter()
            .take(MAX_MODEL_PICKER_ENTRIES)
            .map(ModelPickerEntry::sanitized)
            .collect();
        // Group deterministically by provider name, keeping active model first within provider.
        clean.sort_by(|left, right| {
            left.provider
                .to_ascii_lowercase()
                .cmp(&right.provider.to_ascii_lowercase())
                .then_with(|| right.is_active.cmp(&left.is_active))
                .then_with(|| left.model_id.cmp(&right.model_id))
        });
        let selected = clean.iter().position(|entry| entry.is_active).unwrap_or(0);
        Self {
            entries: clean,
            filter: FilterInput::default(),
            selected,
            persistent,
            selection_moved: false,
        }
    }

    /// Replace model list. Preserves the highlighted model by `(provider, model_id)` only if the
    /// operator explicitly moved selection or filtered; otherwise highlights the new list's
    /// `is_active` model.
    pub fn set_entries(&mut self, entries: Vec<ModelPickerEntry>) {
        let prev_key = self
            .selection_moved
            .then(|| {
                self.selected()
                    .map(|entry| (entry.provider.clone(), entry.model_id.clone()))
            })
            .flatten();
        let prev_idx = self.selected;
        let persistent = self.persistent;
        let filter = self.filter.clone();
        let selection_moved = self.selection_moved;
        *self = Self::new(entries, persistent);
        self.filter = filter;
        self.selection_moved = selection_moved;
        let visible = self.visible();
        self.selected = match prev_key {
            Some((provider, model_id)) => visible
                .iter()
                .position(|entry| entry.provider == provider && entry.model_id == model_id)
                .unwrap_or_else(|| prev_idx.min(visible.len().saturating_sub(1))),
            None => visible
                .iter()
                .position(|entry| entry.is_active)
                .unwrap_or(0),
        };
    }

    /// Whether selections persist to config (`Alt+M`) or apply only to this session (`Alt+P`).
    pub const fn is_persistent(&self) -> bool {
        self.persistent
    }

    /// Toggle session-temp vs persistent mode (`Tab`).
    pub fn toggle_persistent(&mut self) {
        self.persistent = !self.persistent;
    }

    pub fn filter(&self) -> &FilterInput {
        &self.filter
    }

    pub(crate) fn edit_filter(&mut self, edit: impl FnOnce(&mut FilterInput)) {
        edit(&mut self.filter);
        self.selected = 0;
        self.selection_moved = true;
    }

    pub fn total(&self) -> usize {
        self.entries.len()
    }

    /// Filtered entries in provider-grouped order (or scored fuzzy order when filtering).
    pub fn visible(&self) -> Vec<&ModelPickerEntry> {
        let query = self.filter.text();
        if query.is_empty() {
            return self.entries.iter().collect();
        }
        let mut scored: Vec<(i64, usize, &ModelPickerEntry)> = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(idx, entry)| Some((entry.match_score(query)?, idx, entry)))
            .collect();
        scored.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
        scored.into_iter().map(|(_, _, entry)| entry).collect()
    }

    pub fn selected_index(&self) -> usize {
        let len = self.visible().len();
        self.selected.min(len.saturating_sub(1))
    }

    pub fn selected(&self) -> Option<&ModelPickerEntry> {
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
    fn model_picker_groups_by_provider_and_filters_fuzzily() {
        let entries = vec![
            ModelPickerEntry {
                model_id: "gpt-5".to_owned(),
                display_name: "GPT-5".to_owned(),
                provider: "openai".to_owned(),
                context_window: 200_000,
                input_cost_per_million: Some(2.5),
                output_cost_per_million: Some(10.0),
                supports_thinking: true,
                supports_vision: true,
                is_active: false,
            },
            ModelPickerEntry {
                model_id: "claude-sonnet-4".to_owned(),
                display_name: "Claude Sonnet 4".to_owned(),
                provider: "anthropic".to_owned(),
                context_window: 200_000,
                input_cost_per_million: Some(3.0),
                output_cost_per_million: Some(15.0),
                supports_thinking: true,
                supports_vision: true,
                is_active: true,
            },
        ];

        let mut picker = ModelPicker::new(entries, false);
        assert!(!picker.is_persistent());
        assert_eq!(picker.visible()[0].provider, "anthropic");
        assert_eq!(
            picker.selected().map(|model| model.model_id.as_str()),
            Some("claude-sonnet-4")
        );

        picker.toggle_persistent();
        assert!(picker.is_persistent());

        picker.edit_filter(|filter| filter.push_str("gp5"));
        assert_eq!(picker.visible().len(), 1);
        assert_eq!(picker.visible()[0].model_id, "gpt-5");
    }

    #[test]
    fn model_picker_entry_eq_is_reflexive_for_nan_and_normalizes_signed_zero() {
        let base = |inp: Option<f64>, out: Option<f64>| ModelPickerEntry {
            model_id: "m".to_owned(),
            display_name: "M".to_owned(),
            provider: "p".to_owned(),
            context_window: 1000,
            input_cost_per_million: inp,
            output_cost_per_million: out,
            supports_thinking: false,
            supports_vision: false,
            is_active: false,
        };

        let nan_entry = base(Some(f64::NAN), Some(-f64::NAN));
        assert_eq!(nan_entry, nan_entry);
        assert_eq!(nan_entry, base(Some(f64::NAN), Some(f64::NAN)));
        assert_ne!(nan_entry, base(None, None));
        assert_eq!(base(Some(-0.0), Some(0.0)), base(Some(0.0), Some(-0.0)));

        let sanitized = nan_entry.sanitized();
        assert_eq!(sanitized.input_cost_per_million, None);
        assert_eq!(sanitized.output_cost_per_million, None);
    }
}
