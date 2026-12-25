//! Bounded GNU Readline-style kill ring (`Ctrl+K`/`Ctrl+U`/`Ctrl+W`/`Alt+D` + `Ctrl+Y`/`Alt+Y`).

use std::collections::VecDeque;

use super::atom_doc::AtomFragment;

/// Maximum entries retained in the kill ring (`CS-37`).
pub const MAX_KILL_RING_ENTRIES: usize = 64;

/// Maximum display UTF-8 bytes retained per kill-ring entry (`CS-37`).
pub const MAX_KILL_ENTRY_BYTES: usize = 64 * 1024;

/// Maximum total payload bytes (including collapsed paste chips) retained per kill entry (`CS-37`).
const MAX_KILL_ENTRY_TOTAL_BYTES: usize = 1024 * 1024;

/// Maximum cumulative bytes retained across the entire kill ring (`CS-37`).
const MAX_KILL_RING_TOTAL_BYTES: usize = 2 * 1024 * 1024;

/// Direction of a kill operation used to merge consecutive kills cleanly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KillDirection {
    /// Killed text after the cursor (`Ctrl+K`, `Alt+D`) — consecutive kills append.
    Forward,
    /// Killed text before the cursor (`Ctrl+U`, `Ctrl+W`) — consecutive kills prepend.
    Backward,
}

/// Active yank range recorded after `Ctrl+Y` so `Alt+Y` can rotate through older ring entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ActiveYank {
    pub(crate) start_byte: usize,
    pub(crate) end_byte: usize,
    pub(crate) ring_offset: usize,
}

/// Bounded readline kill ring with consecutive-kill merging, atomic chip preservation,
/// and `yank`/`yank_pop` support.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct KillRing {
    /// Newest killed fragment sits at index `0`.
    entries: VecDeque<AtomFragment>,
    total_bytes: usize,
    last_kill_direction: Option<KillDirection>,
    active_yank: Option<ActiveYank>,
}

impl KillRing {
    /// Construct an empty kill ring.
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of stored kill entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the kill ring is empty.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Most recently killed display text, if any.
    pub fn latest(&self) -> Option<&str> {
        self.entries.front().map(|entry| entry.text.as_str())
    }

    /// Record a killed plain-text fragment, merging into the top entry if the previous edit was
    /// also a kill.
    pub fn push(&mut self, fragment: &str, direction: KillDirection) {
        self.push_fragment(&AtomFragment::plain(fragment), direction);
    }

    /// Record a killed [`AtomFragment`] (preserving inline collapsed paste and mention chips),
    /// merging into the top entry if the previous edit was also a kill.
    pub(crate) fn push_fragment(&mut self, fragment: &AtomFragment, direction: KillDirection) {
        if fragment.is_empty() {
            return;
        }
        self.active_yank = None;
        let clipped = fragment.clipped(MAX_KILL_ENTRY_BYTES, MAX_KILL_ENTRY_TOTAL_BYTES);
        if clipped.is_empty() {
            return;
        }
        if self.last_kill_direction.is_some() {
            if let Some(front) = self.entries.front_mut() {
                let old_bytes = front.approx_bytes();
                let merged = match direction {
                    KillDirection::Forward => front.concat(&clipped),
                    KillDirection::Backward => clipped.concat(front),
                };
                let next = merged.clipped(MAX_KILL_ENTRY_BYTES, MAX_KILL_ENTRY_TOTAL_BYTES);
                self.total_bytes = self
                    .total_bytes
                    .saturating_sub(old_bytes)
                    .saturating_add(next.approx_bytes());
                *front = next;
                self.evict_over_budget();
                self.last_kill_direction = Some(direction);
                return;
            }
        }
        self.total_bytes = self.total_bytes.saturating_add(clipped.approx_bytes());
        self.entries.push_front(clipped);
        self.evict_over_budget();
        self.last_kill_direction = Some(direction);
    }

    /// Break consecutive-kill merging and active yank-pop state after any non-kill/non-yank action.
    pub fn break_chain(&mut self) {
        self.last_kill_direction = None;
        self.active_yank = None;
    }

    /// Begin a `Ctrl+Y` yank at `start_byte`, returning the fragment to insert.
    pub(crate) fn start_yank(&mut self, start_byte: usize) -> Option<AtomFragment> {
        self.last_kill_direction = None;
        let fragment = self.entries.front()?.clone();
        self.active_yank = Some(ActiveYank {
            start_byte,
            end_byte: start_byte.saturating_add(fragment.text.len()),
            ring_offset: 0,
        });
        Some(fragment)
    }

    /// Record the actual inserted end offset after placing a yanked fragment into the document.
    pub(crate) fn update_yank_bounds(&mut self, start_byte: usize, end_byte: usize) {
        if let Some(active) = &mut self.active_yank {
            active.start_byte = start_byte;
            active.end_byte = end_byte;
        }
    }

    /// Rotate to the next older ring entry (`Alt+Y`) if a yank is currently active.
    ///
    /// Returns `(replace_start, replace_end, replacement_fragment)` when rotation succeeds.
    pub(crate) fn rotate_yank(&mut self) -> Option<(usize, usize, AtomFragment)> {
        let active = self.active_yank?;
        if self.entries.len() < 2 {
            return None;
        }
        let next_offset = (active.ring_offset + 1) % self.entries.len();
        let replacement = self.entries.get(next_offset)?.clone();
        self.active_yank = Some(ActiveYank {
            start_byte: active.start_byte,
            end_byte: active.start_byte.saturating_add(replacement.text.len()),
            ring_offset: next_offset,
        });
        Some((active.start_byte, active.end_byte, replacement))
    }

    fn evict_over_budget(&mut self) {
        while self.entries.len() > MAX_KILL_RING_ENTRIES
            || (self.total_bytes > MAX_KILL_RING_TOTAL_BYTES && self.entries.len() > 1)
        {
            if let Some(oldest) = self.entries.pop_back() {
                self.total_bytes = self.total_bytes.saturating_sub(oldest.approx_bytes());
            } else {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consecutive_kills_merge_and_yank_pop_cycles_older_entries() {
        let mut ring = KillRing::new();
        ring.push("first", KillDirection::Forward);
        ring.break_chain();
        ring.push("second", KillDirection::Backward);
        ring.push("pre-", KillDirection::Backward);
        assert_eq!(ring.latest(), Some("pre-second"));
        assert_eq!(ring.len(), 2);

        let yanked = ring.start_yank(0).expect("yank entry");
        assert_eq!(yanked.text, "pre-second");
        let rotated = ring.rotate_yank().expect("rotate to older");
        assert_eq!(
            (rotated.0, rotated.1, rotated.2.text),
            (0, "pre-second".len(), "first".to_owned())
        );
        let wrapped = ring.rotate_yank().expect("wrap to newest");
        assert_eq!(
            (wrapped.0, wrapped.1, wrapped.2.text),
            (0, "first".len(), "pre-second".to_owned())
        );
    }

    #[test]
    fn kill_ring_is_bounded_to_max_entries() {
        let mut ring = KillRing::new();
        for idx in 0..(MAX_KILL_RING_ENTRIES + 20) {
            ring.push(&format!("item-{idx}"), KillDirection::Forward);
            ring.break_chain();
        }
        assert_eq!(ring.len(), MAX_KILL_RING_ENTRIES);
        assert_eq!(
            ring.latest(),
            Some(format!("item-{}", MAX_KILL_RING_ENTRIES + 19).as_str())
        );
    }
}
