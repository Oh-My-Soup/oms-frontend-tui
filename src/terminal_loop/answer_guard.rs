//! Keeps keys that were not meant for an approval prompt or a panel from answering it.

use std::time::{Duration, Instant};

/// How long no key may arrive after a prompt became visible before a key can answer it.
///
/// Somebody who is typing needs this long to notice the prompt. The next letter could be a `y`.
/// It is also longer than the usual delay before a held key repeats, which is up to 660 ms.
/// Otherwise the key that answers one prompt could also answer the next one, where nothing marks
/// repeated keys. With a longer delay, a held `Enter` can still do that in all terminals except
/// for the Windows console: the kitty protocol does not mark its repeats either.
pub(super) const SETTLE_TIME: Duration = Duration::from_millis(700);
/// An `Esc` that arrives sooner than this after the one before comes from a key that is held down.
const REPEAT_GAP: Duration = Duration::from_millis(100);

/// Something on the screen that a key can answer. The numbers tell apart one after another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Question {
    Approval(u64),
    /// The session picker or the settings. The `Enter` that opened the panel, or that answered the
    /// approval prompt in front of it, may still be held down.
    Panel(u64),
    /// A panel that asks to confirm something that cannot be taken back. A key that moves in it
    /// does not show that somebody has read the question.
    Confirmation(u64),
    /// A non-security `HostUiRequest` dialog (`SelectOption`, `PromptInput`, `Notify`).
    HostUiDialog(u64),
}

/// Knows since when the current question is on the screen.
#[derive(Debug)]
pub(super) struct AnswerGuard {
    settle_time: Duration,
    /// The question in the last frame, and when it can be answered.
    visible: Option<(Question, Instant)>,
    closing: Option<Closing>,
}

/// An `Esc` closed a panel or an approval prompt, and can still be held down.
#[derive(Debug, Clone, Copy)]
struct Closing {
    /// Before this time every `Esc` may belong to that one.
    until: Instant,
    last_esc: Instant,
}

impl AnswerGuard {
    pub(super) const fn new(settle_time: Duration) -> Self {
        Self {
            settle_time,
            visible: None,
            closing: None,
        }
    }

    /// A frame with this question, or without one, was drawn at `now`.
    pub(super) fn frame_drawn(&mut self, question: Option<Question>, now: Instant) {
        if self.visible.map(|(shown, _)| shown) != question {
            self.visible = question.map(|shown| (shown, now + self.settle_time));
        }
    }

    /// Whether a key that arrives at `now` can answer `question`. If not, the time starts again.
    pub(super) fn accepts_key(&mut self, question: Question, now: Instant) -> bool {
        match &mut self.visible {
            Some((shown, ready_at)) if *shown == question => {
                let is_ready = now >= *ready_at;
                if !is_ready {
                    *ready_at = now + self.settle_time;
                }
                is_ready
            }
            _ => false,
        }
    }

    /// Something at `now` was not meant for `question`: the time starts again.
    pub(super) fn restart(&mut self, question: Question, now: Instant) {
        if let Some((shown, ready_at)) = &mut self.visible {
            if *shown == question {
                *ready_at = now + self.settle_time;
            }
        }
    }

    /// An `Esc` at `now` closed the last panel or approval prompt.
    pub(super) fn closed_by_esc(&mut self, now: Instant) {
        self.closing = Some(Closing {
            until: now + self.settle_time,
            last_esc: now,
        });
    }

    /// Whether an `Esc` at `now` is a new one. Somebody who presses it again and again wants to
    /// stop the turn, so only a key that is held down goes on being refused after the time.
    pub(super) fn accepts_esc(&mut self, now: Instant) -> bool {
        let Some(closing) = &mut self.closing else {
            return true;
        };
        let is_held = now.saturating_duration_since(closing.last_esc) < REPEAT_GAP;
        closing.last_esc = now;
        now >= closing.until && !is_held
    }

    /// A key at `now` shows that the user sees `question` and holds down no other key.
    pub(super) fn settle(&mut self, question: Question, now: Instant) {
        if let Some((shown, ready_at)) = &mut self.visible {
            if *shown == question {
                *ready_at = now.min(*ready_at);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_key_after_a_pause_answers_a_visible_prompt() {
        let [first, second, third] = [1, 2, 3].map(Question::Approval);
        let start = Instant::now();
        let at = |millis| start + Duration::from_millis(millis);
        let mut guard = AnswerGuard::new(Duration::from_millis(500));
        assert!(!guard.accepts_key(first, at(0)), "not drawn yet");

        guard.frame_drawn(Some(first), at(0));
        assert!(!guard.accepts_key(first, at(100)));
        guard.frame_drawn(Some(first), at(200));
        assert!(!guard.accepts_key(first, at(599)), "typing goes on");
        assert!(guard.accepts_key(first, at(1_099)));

        // A key that is held down must not answer the next prompt too.
        guard.frame_drawn(Some(second), at(1_100));
        assert!(!guard.accepts_key(second, at(1_110)));
        assert!(!guard.accepts_key(third, at(9_000)), "not drawn yet");
        assert!(guard.accepts_key(second, at(9_000)));

        guard.frame_drawn(None, at(9_010));
        guard.frame_drawn(Some(second), at(9_020));
        assert!(!guard.accepts_key(second, at(9_030)));
    }

    #[test]
    fn the_first_repeat_of_a_held_key_does_not_answer_the_next_prompt() {
        let pressed = Instant::now();
        let prompt = Question::Approval(2);
        let mut guard = AnswerGuard::new(SETTLE_TIME);
        // The key has just answered prompt 1, and prompt 2 opens at once.
        guard.frame_drawn(Some(prompt), pressed);
        assert!(!guard.accepts_key(prompt, pressed + Duration::from_millis(660)));
        assert!(!guard.accepts_key(prompt, pressed + Duration::from_millis(700)));
    }

    #[test]
    fn another_key_shows_that_a_panel_was_seen_but_only_once_it_was_drawn() {
        let start = Instant::now();
        let panel = Question::Panel(1);
        let mut guard = AnswerGuard::new(SETTLE_TIME);
        guard.settle(panel, start);
        assert!(!guard.accepts_key(panel, start), "not drawn yet");

        guard.frame_drawn(Some(panel), start);
        assert!(!guard.accepts_key(panel, start));
        guard.settle(panel, start);
        assert!(guard.accepts_key(panel, start));

        // An approval prompt was in front of the panel.
        guard.frame_drawn(Some(Question::Approval(1)), start);
        guard.frame_drawn(Some(panel), start);
        assert!(!guard.accepts_key(panel, start));
    }
}
