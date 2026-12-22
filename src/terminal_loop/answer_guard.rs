//! Keeps keys that were not meant for an approval prompt from answering it.

use std::time::{Duration, Instant};

/// How long no key may arrive after a prompt became visible before a key can answer it.
///
/// Somebody who is typing needs this long to notice the prompt. The next letter could be a `y`.
/// It is also longer than the usual delay before a held key repeats, which is up to 660 ms.
/// Otherwise the key that answers one prompt could also answer the next one.
pub(super) const SETTLE_TIME: Duration = Duration::from_millis(700);

/// Knows since when the current prompt is on the screen.
#[derive(Debug)]
pub(super) struct AnswerGuard {
    settle_time: Duration,
    /// The number of the prompt in the last frame, and when it can be answered.
    visible: Option<(u64, Instant)>,
}

impl AnswerGuard {
    pub(super) const fn new(settle_time: Duration) -> Self {
        Self {
            settle_time,
            visible: None,
        }
    }

    /// A frame with this prompt, or without one, was drawn at `now`.
    pub(super) fn frame_drawn(&mut self, prompt: Option<u64>, now: Instant) {
        if self.visible.map(|(shown, _)| shown) != prompt {
            self.visible = prompt.map(|number| (number, now + self.settle_time));
        }
    }

    /// Whether a key that arrives at `now` can answer `prompt`. If not, the time starts again.
    pub(super) fn accepts_key(&mut self, prompt: u64, now: Instant) -> bool {
        match &mut self.visible {
            Some((shown, ready_at)) if *shown == prompt => {
                let is_ready = now >= *ready_at;
                if !is_ready {
                    *ready_at = now + self.settle_time;
                }
                is_ready
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_key_after_a_pause_answers_a_visible_prompt() {
        let start = Instant::now();
        let at = |millis| start + Duration::from_millis(millis);
        let mut guard = AnswerGuard::new(Duration::from_millis(500));
        assert!(!guard.accepts_key(1, at(0)), "not drawn yet");

        guard.frame_drawn(Some(1), at(0));
        assert!(!guard.accepts_key(1, at(100)));
        guard.frame_drawn(Some(1), at(200));
        assert!(!guard.accepts_key(1, at(599)), "typing goes on");
        assert!(guard.accepts_key(1, at(1_099)));

        // A key that is held down must not answer the next prompt too.
        guard.frame_drawn(Some(2), at(1_100));
        assert!(!guard.accepts_key(2, at(1_110)));
        assert!(!guard.accepts_key(3, at(9_000)), "not drawn yet");
        assert!(guard.accepts_key(2, at(9_000)));

        guard.frame_drawn(None, at(9_010));
        guard.frame_drawn(Some(2), at(9_020));
        assert!(!guard.accepts_key(2, at(9_030)));
    }

    #[test]
    fn the_first_repeat_of_a_held_key_does_not_answer_the_next_prompt() {
        let pressed = Instant::now();
        let mut guard = AnswerGuard::new(SETTLE_TIME);
        // The key has just answered prompt 1, and prompt 2 opens at once.
        guard.frame_drawn(Some(2), pressed);
        assert!(!guard.accepts_key(2, pressed + Duration::from_millis(660)));
        assert!(!guard.accepts_key(2, pressed + Duration::from_millis(700)));
    }
}
