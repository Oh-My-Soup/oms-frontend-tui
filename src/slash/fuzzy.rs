//! Fuzzy subsequence + description scoring, frecency ranking, and dynamic state badges
//! for the `/` slash-command completion popup.

use std::collections::HashMap;

use super::find_slash_command;
use crate::{composer::ComposerShapeId, theme::ThinkingEffort, tsp::sanitize_single_line};

/// Maximum distinct slash commands tracked in the frecency table (`CS-37`).
pub const MAX_FRECENCY_COMMANDS: usize = 256;

/// Dynamic runtime context used to render right-aligned state badges and dynamic completions
/// inside the `/` slash popup (e.g. `Context: 42%`, `/model <id>`, `/export <path>`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SlashBadgeContext {
    pub context_percent: Option<u8>,
    pub model_label: String,
    pub thinking_effort: ThinkingEffort,
    pub theme_name: String,
    pub composer_shape: ComposerShapeId,
    pub expanded: bool,
    pub available_models: Vec<String>,
    pub workspace_paths: Vec<String>,
}

impl SlashBadgeContext {
    /// Dynamic right-aligned status badge shown beside a slash command in the popup.
    pub fn badge_for_command(&self, command: &str) -> Option<String> {
        match command {
            "/context" | "/compact" => self.context_percent.map(|pct| format!("Context: {pct}%")),
            "/model" if !self.model_label.is_empty() => {
                Some(sanitize_single_line(&self.model_label))
            }
            "/effort" => Some(self.thinking_effort.as_str().to_owned()),
            "/theme" if !self.theme_name.is_empty() => Some(sanitize_single_line(&self.theme_name)),
            "/shape" => Some(self.composer_shape.as_str().to_owned()),
            "/expand" => Some(if self.expanded { "on" } else { "off" }.to_owned()),
            _ => None,
        }
    }
}

/// Deterministic frecency entry combining usage count and logical recency tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct FrecencyEntry {
    uses: u32,
    last_tick: u64,
}

/// Bounded frecency tracker ranking frequently and recently executed slash commands higher.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FrecencyTracker {
    entries: HashMap<String, FrecencyEntry>,
    tick: u64,
}

impl FrecencyTracker {
    /// Construct an empty frecency tracker.
    pub fn new() -> Self {
        Self::default()
    }

    /// Record one execution of `command`. An alias counts for the command that it runs.
    pub fn record_usage(&mut self, command: &str) {
        let Some(head) = command.split_whitespace().next() else {
            return;
        };
        let name = find_slash_command(head).map_or(head, |spec| spec.command);
        let key = name.to_ascii_lowercase();
        self.tick = self.tick.saturating_add(1);
        let now_tick = self.tick;
        if let Some(existing) = self.entries.get_mut(&key) {
            existing.uses = existing.uses.saturating_add(1);
            existing.last_tick = now_tick;
            return;
        }
        if self.entries.len() >= MAX_FRECENCY_COMMANDS {
            if let Some(oldest_key) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| (entry.last_tick, entry.uses))
                .map(|(name, _)| name.clone())
            {
                self.entries.remove(&oldest_key);
            }
        }
        self.entries.insert(
            key,
            FrecencyEntry {
                uses: 1,
                last_tick: now_tick,
            },
        );
    }

    /// Compute a deterministic frecency bonus (`0` if never used).
    pub fn score(&self, command: &str) -> i64 {
        let key = command.to_ascii_lowercase();
        let Some(entry) = self.entries.get(&key) else {
            return 0;
        };
        let age = self.tick.saturating_sub(entry.last_tick);
        let recency_bonus = if age == 0 {
            120
        } else if age <= 4 {
            80
        } else if age <= 16 {
            40
        } else {
            10
        };
        i64::from(entry.uses)
            .saturating_mul(50)
            .saturating_add(recency_bonus)
    }

    /// Usage count recorded for `command`.
    pub fn uses(&self, command: &str) -> u32 {
        self.entries
            .get(&command.to_ascii_lowercase())
            .map_or(0, |entry| entry.uses)
    }
}

/// Score a case-insensitive subsequence match of `query` inside `candidate`.
///
/// Higher scores indicate stronger matches: exact > prefix > consecutive/boundary runs > sparse.
/// Returns `None` if `query` is not a subsequence of `candidate`.
pub fn subsequence_score(query: &str, candidate: &str) -> Option<i64> {
    if query.is_empty() {
        return Some(0);
    }
    let query_chars: Vec<char> = query.to_lowercase().chars().collect();
    let cand_chars: Vec<char> = candidate.to_lowercase().chars().collect();
    if query_chars.len() > cand_chars.len() {
        return None;
    }

    let mut q_idx = 0usize;
    let mut score = 0i64;
    let mut prev_match: Option<usize> = None;
    let mut first_match: Option<usize> = None;

    for (c_idx, &cand_ch) in cand_chars.iter().enumerate() {
        let Some(&q_ch) = query_chars.get(q_idx) else {
            break;
        };
        if cand_ch != q_ch {
            continue;
        }
        if first_match.is_none() {
            first_match = Some(c_idx);
        }
        score = score.saturating_add(16);
        if c_idx == 0 {
            score = score.saturating_add(48);
        } else if cand_chars
            .get(c_idx.saturating_sub(1))
            .is_some_and(|prev| matches!(prev, '/' | '-' | '_' | ' ' | ':' | '.'))
        {
            score = score.saturating_add(36);
        }
        if let Some(prev) = prev_match {
            if c_idx == prev + 1 {
                score = score.saturating_add(40);
            } else {
                let gap = i64::try_from(c_idx.saturating_sub(prev + 1)).unwrap_or(100);
                score = score.saturating_sub(gap.min(30));
            }
        }
        prev_match = Some(c_idx);
        q_idx += 1;
    }

    if q_idx != query_chars.len() {
        return None;
    }

    if query_chars == cand_chars {
        score = score.saturating_add(10_000);
    } else if cand_chars.starts_with(&query_chars) {
        score = score.saturating_add(5_000);
    } else if first_match == Some(0) {
        score = score.saturating_add(200);
    }

    // Prefer shorter candidates on ties.
    let excess = i64::try_from(cand_chars.len().saturating_sub(query_chars.len())).unwrap_or(100);
    Some(score.saturating_sub(excess))
}

/// Score a query against a command's description words (substring or multi-word subsequence).
pub fn description_match_score(query: &str, description: &str) -> Option<i64> {
    let trimmed = query.trim();
    if trimmed.chars().count() < 2 {
        return None;
    }
    let query_lower = trimmed.to_lowercase();
    let desc_lower = description.to_lowercase();
    if let Some(pos) = desc_lower.find(&query_lower) {
        let boundary_bonus = if pos == 0
            || desc_lower
                .get(..pos)
                .and_then(|head| head.chars().next_back())
                .is_some_and(|prev| !prev.is_alphanumeric())
        {
            120
        } else {
            40
        };
        let pos_penalty = i64::try_from(pos).unwrap_or(100).min(80);
        return Some(
            300i64
                .saturating_add(boundary_bonus)
                .saturating_sub(pos_penalty),
        );
    }
    // Check individual words for subsequence match when query has >= 3 chars.
    if trimmed.chars().count() >= 3 {
        let best_word = desc_lower
            .split(|ch: char| !ch.is_alphanumeric())
            .filter(|word| word.len() >= query_lower.len())
            .filter_map(|word| subsequence_score(&query_lower, word))
            .max();
        return best_word.map(|val| val / 8);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subsequence_ranks_exact_over_prefix_over_fuzzy() {
        let exact = subsequence_score("model", "model").expect("exact");
        let prefix = subsequence_score("mod", "model").expect("prefix");
        let fuzzy = subsequence_score("mdl", "model").expect("fuzzy");
        assert!(exact > prefix);
        assert!(prefix > fuzzy);
        assert_eq!(subsequence_score("xyz", "model"), None);
    }

    #[test]
    fn badges_show_no_control_sequences() {
        let badge_ctx = SlashBadgeContext {
            model_label: "gpt\x1b[31m-5\n".to_owned(),
            theme_name: "dark\x1b]0;x\x07".to_owned(),
            ..SlashBadgeContext::default()
        };
        let badge = |command| badge_ctx.badge_for_command(command);
        assert_eq!(badge("/model").as_deref(), Some("gpt-5"));
        assert_eq!(badge("/theme").as_deref(), Some("dark"));
    }

    #[test]
    fn an_alias_counts_for_its_command() {
        let mut tracker = FrecencyTracker::new();
        tracker.record_usage("/MESH status");
        assert_eq!(tracker.uses("/swarm"), 1);
    }

    #[test]
    fn frecency_tracker_boosts_recent_and_frequent_commands_with_cap() {
        let mut tracker = FrecencyTracker::new();
        assert_eq!(tracker.score("/model"), 0);
        tracker.record_usage("/theme dark");
        tracker.record_usage("/model");
        tracker.record_usage("/model");
        assert!(tracker.score("/model") > tracker.score("/theme"));
        assert_eq!(tracker.uses("/model"), 2);

        for idx in 0..(MAX_FRECENCY_COMMANDS + 32) {
            tracker.record_usage(&format!("/cmd-{idx}"));
        }
        assert!(tracker.entries.len() <= MAX_FRECENCY_COMMANDS);
    }
}
