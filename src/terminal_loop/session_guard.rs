//! Answer-guard integration preventing premature keystrokes from answering prompts or panels.

use std::time::Instant;

use crossterm::event::{KeyCode, KeyEventKind};
use ratatui::layout::Rect;

use super::{
    answer_guard::Question,
    host_ui_keys::{HostUiKey, HostUiKeyKind, host_ui_key},
    keys::{ends_session, is_interrupt, is_navigation, prompt_key},
    messages::TerminalInputEvent,
    overlay_keys::{PanelEffect, effect_on_overlay},
    session::{InteractiveSessionError, InteractiveTuiSession},
};

impl InteractiveTuiSession {
    /// What a key would answer now. An approval prompt comes before a panel, which comes before a
    /// non-security `HostUiRequest` dialog.
    pub(super) fn open_question(&self) -> Option<Question> {
        let as_panel = if self.state.overlay_asks_to_confirm() {
            Question::Confirmation
        } else {
            Question::Panel
        };
        self.state
            .open_approval_prompt()
            .map(Question::Approval)
            .or_else(|| self.state.open_overlay_number().map(as_panel))
            .or_else(|| self.state.open_host_ui_dialog().map(Question::HostUiDialog))
    }

    /// A frame was drawn onto `area` at `now`. Nobody can see a question on an empty one.
    pub(super) fn frame_drawn(&mut self, area: Rect, now: Instant) {
        let question = self.open_question().filter(|_| !area.is_empty());
        self.answer_guard.frame_drawn(question, now);
    }

    /// Process an event of the frame loop that arrives at `now`, unless it is too early for what it
    /// would answer. Returns `Ok(true)` when the session should exit.
    pub(super) async fn receive(
        &mut self,
        event: TerminalInputEvent,
        now: Instant,
    ) -> Result<bool, InteractiveSessionError> {
        if self.is_early_answer(&event, now) {
            return Ok(false);
        }
        let had_question = self.open_question().is_some();
        let is_esc = matches!(
            &event,
            TerminalInputEvent::Key(key)
                | TerminalInputEvent::PastedKey(key)
                | TerminalInputEvent::BurstKey(key)
                if key.code == KeyCode::Esc
        );
        let quits = self.handle_input_event(event).await?;
        if is_esc && had_question && self.open_question().is_none() {
            self.answer_guard.closed_by_esc(now);
        }
        Ok(quits)
    }

    /// Whether `event` is a key for something that the user may not have seen yet, or a key that is
    /// still held down after it had another effect.
    fn is_early_answer(&mut self, event: &TerminalInputEvent, now: Instant) -> bool {
        let question = self.open_question();
        if let Some(prompt @ Question::Approval(_)) = question {
            return self.is_early_for_prompt(prompt, event, now);
        }
        if let Some(dialog @ Question::HostUiDialog(_)) = question {
            return self.is_early_for_host_ui(dialog, event, now);
        }
        if let Some(confirmation @ Question::Confirmation(_)) = question {
            return self.is_early_for_confirmation(confirmation, event, now);
        }
        let (key, is_typed) = match event {
            TerminalInputEvent::Key(key) | TerminalInputEvent::BurstKey(key) => (*key, true),
            TerminalInputEvent::PastedKey(key) => (*key, false),
            TerminalInputEvent::Paste(_) | TerminalInputEvent::Resize(_, _) => return false,
        };
        if key.kind == KeyEventKind::Release || ends_session(key) {
            return false;
        }
        match question {
            Some(panel) if is_typed => match effect_on_overlay(&self.state, key) {
                PanelEffect::Act => {
                    // `Left` and `Right` may go on through the values. Any other key that is held
                    // down may be the one that opened the panel.
                    let is_held = key.kind == KeyEventKind::Repeat
                        && !matches!(key.code, KeyCode::Left | KeyCode::Right);
                    is_held || !self.answer_guard.accepts_key(panel, now)
                }
                PanelEffect::Look => {
                    self.answer_guard.settle(panel, now);
                    false
                }
                PanelEffect::Harmless => false,
            },
            Some(_) => false,
            // While it is held down, `Esc` would also cancel the turn or open the rewind list.
            None => {
                key.code == KeyCode::Esc
                    && self.state.composer.is_empty()
                    && (key.kind == KeyEventKind::Repeat || !self.answer_guard.accepts_esc(now))
            }
        }
    }

    /// Whether `event` must not reach a panel that asks to confirm something. Input that was not
    /// meant for the question starts the time again in which it takes no answer.
    fn is_early_for_confirmation(
        &mut self,
        question: Question,
        event: &TerminalInputEvent,
        now: Instant,
    ) -> bool {
        let key = match event {
            TerminalInputEvent::Resize(_, _) => return false,
            TerminalInputEvent::Key(key) => *key,
            TerminalInputEvent::PastedKey(_)
            | TerminalInputEvent::BurstKey(_)
            | TerminalInputEvent::Paste(_) => {
                self.answer_guard.restart(question, now);
                return false;
            }
        };
        if key.kind == KeyEventKind::Release || ends_session(key) {
            return false;
        }
        match effect_on_overlay(&self.state, key) {
            PanelEffect::Act if key.kind == KeyEventKind::Repeat => {
                self.answer_guard.restart(question, now);
                true
            }
            PanelEffect::Act => !self.answer_guard.accepts_key(question, now),
            PanelEffect::Look => {
                // Moves at once, but only starts the time again if it is not over yet.
                let _ = self.answer_guard.accepts_key(question, now);
                false
            }
            PanelEffect::Harmless => {
                self.answer_guard.restart(question, now);
                false
            }
        }
    }

    /// Whether `event` must not reach the open `HostUiRequest` dialog.
    ///
    /// - Typed text (`Key` and slow-connection `BurstKey`) and `Paste` into `PromptInput` always
    ///   reach the input field immediately and restart the settle window if not yet settled so an
    ///   immediately following `Enter` cannot submit accidentally.
    /// - Only `Answer` keys (`Enter`, `Esc`, and `Space` on `Notify`) are blocked when early,
    ///   held repeat, `PastedKey`, or `BurstKey`.
    fn is_early_for_host_ui(
        &mut self,
        dialog: Question,
        event: &TerminalInputEvent,
        now: Instant,
    ) -> bool {
        let (key, is_pasted_key, is_burst_key) = match event {
            TerminalInputEvent::Resize(_, _) => return false,
            TerminalInputEvent::Key(key) => (*key, false, false),
            TerminalInputEvent::PastedKey(key) => (*key, true, false),
            TerminalInputEvent::BurstKey(key) => (*key, false, true),
            TerminalInputEvent::Paste(_) => {
                self.answer_guard.restart(dialog, now);
                return false;
            }
        };
        // With a draft, `Ctrl+C` is for what is in front of it, so here it closes the dialog.
        let closes_dialog = is_interrupt(key) && !self.state.composer.is_empty();
        if key.kind == KeyEventKind::Release || (ends_session(key) && !closes_dialog) {
            return false;
        }
        let Some(request) = self.state.dock.pending_host_ui.as_ref() else {
            return false;
        };
        let kind = if closes_dialog {
            Some(HostUiKeyKind::Answer)
        } else {
            host_ui_key(request, key).map(HostUiKey::kind)
        };
        match kind {
            Some(HostUiKeyKind::ToggleHide) => false,
            Some(HostUiKeyKind::Navigate) => {
                if is_pasted_key || is_burst_key {
                    self.answer_guard.restart(dialog, now);
                    return true;
                }
                let _ = self.answer_guard.accepts_key(dialog, now);
                false
            }
            Some(HostUiKeyKind::Input) => {
                if is_pasted_key {
                    self.answer_guard.restart(dialog, now);
                } else {
                    let _ = self.answer_guard.accepts_key(dialog, now);
                }
                false
            }
            Some(HostUiKeyKind::Answer) => {
                if is_pasted_key || is_burst_key || key.kind == KeyEventKind::Repeat {
                    self.answer_guard.restart(dialog, now);
                    return true;
                }
                !self.answer_guard.accepts_key(dialog, now)
            }
            None => {
                self.answer_guard.restart(dialog, now);
                true
            }
        }
    }

    /// Whether `event` must not reach the open approval prompt. Input that was not meant for the
    /// prompt starts the time again in which it takes no answer.
    fn is_early_for_prompt(
        &mut self,
        prompt: Question,
        event: &TerminalInputEvent,
        now: Instant,
    ) -> bool {
        let typed = match event {
            TerminalInputEvent::Resize(_, _) => return false,
            TerminalInputEvent::Key(key)
                if key.kind == KeyEventKind::Release || ends_session(*key) =>
            {
                return false;
            }
            TerminalInputEvent::Key(key) => {
                prompt_key(*key, !self.state.composer.is_empty()).map(|meaning| (*key, meaning))
            }
            TerminalInputEvent::PastedKey(_)
            | TerminalInputEvent::BurstKey(_)
            | TerminalInputEvent::Paste(_) => None,
        };
        let Some((key, meaning)) = typed else {
            self.answer_guard.restart(prompt, now);
            return false;
        };
        if meaning.is_answer() && key.kind == KeyEventKind::Repeat {
            self.answer_guard.restart(prompt, now);
            return true;
        }
        // Arrow and page keys work at once, because they are never part of typed text.
        !self.answer_guard.accepts_key(prompt, now) && !is_navigation(key.code)
    }
}
