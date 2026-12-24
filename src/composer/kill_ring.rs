//! Bounded GNU Readline-style kill ring (`Ctrl+K`/`Ctrl+U`/`Ctrl+W`/`Alt+D` + `Ctrl+Y`/`Alt+Y`).

use std::collections::VecDeque;

/// Maximum entries retained in the kill ring (`CS-37`).
pub const MAX_KILL_RING_ENTRIES: usize = 64;

/// Maximum UTF-8 bytes retained per kill-ring entry (`CS-37`).
pub const MAX_KILL_ENTRY_BYTES: usize = 64 * 1024;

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

/// Bounded readline kill ring with consecutive-kill merging and `yank`/`yank_pop` support.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct KillRing {
    /// Newest killed text sits at index `0`.
    entries: VecDeque<String>,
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

    /// Most recently killed text, if any.
    pub fn latest(&self) -> Option<&str> {
        self.entries.front().map(String::as_str)
    }

    /// Record a killed fragment, merging into the top entry if the previous edit was also a kill.
    pub fn push(&mut self, fragment: &str, direction: KillDirection) {
        if fragment.is_empty() {
            return;
        }
        self.active_yank = None;
        let clipped = clip_to_byte_limit(fragment, MAX_KILL_ENTRY_BYTES);
        if self.last_kill_direction.is_some() {
            if let Some(front) = self.entries.front_mut() {
                let merged = match direction {
                    KillDirection::Forward => format!("{front}{clipped}"),
                    KillDirection::Backward => format!("{clipped}{front}"),
                };
                clip_to_byte_limit(&merged, MAX_KILL_ENTRY_BYTES).clone_into(front);
                self.last_kill_direction = Some(direction);
                return;
            }
        }
        if self.entries.len() >= MAX_KILL_RING_ENTRIES {
            self.entries.pop_back();
        }
        self.entries.push_front(clipped.to_owned());
        self.last_kill_direction = Some(direction);
    }

    /// Break consecutive-kill merging and active yank-pop state after any non-kill/non-yank action.
    pub fn break_chain(&mut self) {
        self.last_kill_direction = None;
        self.active_yank = None;
    }

    /// Begin a `Ctrl+Y` yank at `start_byte`, returning the text to insert.
    pub(crate) fn start_yank(&mut self, start_byte: usize) -> Option<String> {
        self.last_kill_direction = None;
        let text = self.entries.front()?.clone();
        self.active_yank = Some(ActiveYank {
            start_byte,
            end_byte: start_byte.saturating_add(text.len()),
            ring_offset: 0,
        });
        Some(text)
    }

    /// Rotate to the next older ring entry (`Alt+Y`) if a yank is currently active.
    ///
    /// Returns `(replace_start, replace_end, replacement_text)` when rotation succeeds.
    pub(crate) fn rotate_yank(&mut self) -> Option<(usize, usize, String)> {
        let active = self.active_yank?;
        if self.entries.len() < 2 {
            return None;
        }
        let next_offset = (active.ring_offset + 1) % self.entries.len();
        let replacement = self.entries.get(next_offset)?.clone();
        self.active_yank = Some(ActiveYank {
            start_byte: active.start_byte,
            end_byte: active.start_byte.saturating_add(replacement.len()),
            ring_offset: next_offset,
        });
        Some((active.start_byte, active.end_byte, replacement))
    }
}

fn clip_to_byte_limit(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text.get(..end).unwrap_or("")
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
        assert_eq!(yanked, "pre-second");
        let rotated = ring.rotate_yank().expect("rotate to older");
        assert_eq!(rotated, (0, "pre-second".len(), "first".to_owned()));
        let wrapped = ring.rotate_yank().expect("wrap to newest");
        assert_eq!(wrapped, (0, "first".len(), "pre-second".to_owned()));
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
