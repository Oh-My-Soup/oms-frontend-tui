//! Recognition of pasted text on consoles that report it as key presses.
//!
//! The Windows console has no paste event: every pasted character arrives as a key press and its
//! release. Taken as typing, a line break in the text would send the prompt, and a `y` would
//! answer an approval prompt. The keys of a paste arrive together, much faster than anybody types.

use std::time::Duration;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use super::session::TerminalInputEvent;

/// Keys that arrive without a pause of this length belong together. Shorter than the time a key
/// is held down.
const KEY_GAP: Duration = Duration::from_millis(10);
/// Longest pause within a paste, which can reach the console in several parts.
const PASTE_GAP: Duration = Duration::from_millis(50);

/// Collects keys until a pause, and turns them into typed keys or pasted text.
#[derive(Debug, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each one is an independent observation about the console or the waiting keys"
)]
pub(super) struct PasteDetector {
    /// Keys since the last pause.
    group: Vec<KeyEvent>,
    /// Whether a key of `group` was released again.
    group_released: bool,
    /// The last key passed on, until its release arrives.
    held: Option<KeyCode>,
    /// Whether the console reports when a key is really released. Some terminals report the
    /// release together with the press, for typed keys too.
    reports_releases: bool,
    /// Characters of the keys that are held down.
    held_characters: Vec<char>,
    /// Whether a character of `group` was entered by its number, not with its key.
    group_by_number: bool,
    /// Whether the input that waited when the program started was read. It can have releases of keys
    /// that were pressed before.
    is_started: bool,
}

impl PasteDetector {
    /// How long to wait for more input before [`Self::finish`]. `None` if no key waits.
    pub(super) fn pending_gap(&self) -> Option<Duration> {
        match self.group.len() {
            0 => None,
            1 => Some(KEY_GAP),
            _ => Some(PASTE_GAP),
        }
    }

    /// Take the next event. Adds what is complete to `out`.
    pub(super) fn push(&mut self, event: Event, out: &mut Vec<TerminalInputEvent>) {
        match event {
            Event::Key(key) if key.kind == KeyEventKind::Release => self.push_release(key),
            Event::Key(key) => {
                if let KeyCode::Char(character) = key.code {
                    // A key that is held down is reported again and again.
                    if self.held_position(character).is_none() {
                        self.held_characters.push(character);
                    }
                }
                self.group.push(key);
            }
            Event::Paste(text) => {
                self.finish(out);
                out.push(TerminalInputEvent::Paste(text));
            }
            Event::Resize(width, height) => out.push(TerminalInputEvent::Resize(width, height)),
            // Keys released in another window are not reported.
            Event::FocusGained | Event::FocusLost => self.held_characters.clear(),
            Event::Mouse(_) => {}
        }
    }

    fn push_release(&mut self, key: KeyEvent) {
        if self.group.is_empty() {
            if self.held == Some(key.code) {
                self.held = None;
                self.reports_releases = true;
            }
        } else {
            self.group_released = true;
        }
        let KeyCode::Char(character) = key.code else {
            return;
        };
        if let Some(index) = self.held_position(character) {
            self.held_characters.remove(index);
        } else if !self.held_characters.is_empty() {
            // `Shift` or `AltGr` was released before the key, so the key has another character now.
            self.held_characters.remove(0);
        } else if self.is_started {
            // A character that is on no key is entered by its number, and arrives with the
            // release of `Alt`.
            self.group
                .push(KeyEvent::new(key.code, KeyModifiers::empty()));
            self.group_by_number = true;
        }
    }

    fn held_position(&self, character: char) -> Option<usize> {
        self.held_characters
            .iter()
            .position(|held| held.to_lowercase().eq(character.to_lowercase()))
    }

    /// No input arrived for [`Self::pending_gap`]: add the waiting keys to `out`.
    pub(super) fn finish(&mut self, out: &mut Vec<TerminalInputEvent>) {
        self.is_started = true;
        let released = std::mem::take(&mut self.group_released);
        let by_number = std::mem::take(&mut self.group_by_number);
        if let [key] = self.group.as_slice() {
            let key = *key;
            self.group.clear();
            if by_number || (released && self.reports_releases) {
                out.push(TerminalInputEvent::PastedKey(key));
            } else {
                self.held = (!released).then_some(key.code);
                out.push(TerminalInputEvent::Key(key));
            }
            return;
        }

        let mut text = String::new();
        for key in self.group.drain(..) {
            if let Some(character) = pasted_character(key) {
                text.push(character);
            } else {
                if !text.is_empty() {
                    out.push(TerminalInputEvent::Paste(std::mem::take(&mut text)));
                }
                out.push(if may_be_pasted(key) {
                    TerminalInputEvent::PastedKey(key)
                } else {
                    TerminalInputEvent::Key(key)
                });
            }
        }
        if !text.is_empty() {
            out.push(TerminalInputEvent::Paste(text));
        }
    }
}

/// Whether pasted text can hold what a console reports as this key, which is not text. Keys that end
/// the program always work.
fn may_be_pasted(key: KeyEvent) -> bool {
    let ends_program = key.modifiers.contains(KeyModifiers::CONTROL)
        && matches!(key.code, KeyCode::Char('c' | 'C' | 'q' | 'Q'));
    matches!(key.code, KeyCode::Char(_)) && !ends_program
}

/// The character that a console reports as `key`. `None` for keys that are not text.
fn pasted_character(key: KeyEvent) -> Option<char> {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    match key.code {
        KeyCode::Enter => Some('\r'),
        KeyCode::Tab => Some('\t'),
        // Starts the marks that some terminals put around pasted text.
        KeyCode::Esc => Some('\u{1b}'),
        KeyCode::Char('j' | 'J') if ctrl && !alt => Some('\n'),
        KeyCode::Char('m' | 'M') if ctrl && !alt => Some('\r'),
        // `AltGr` is reported as `Ctrl` and `Alt`.
        KeyCode::Char(character) if ctrl == alt => Some(character),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode, modifiers: KeyModifiers, kind: KeyEventKind) -> Event {
        Event::Key(KeyEvent::new_with_kind(code, modifiers, kind))
    }

    fn down(code: KeyCode) -> Event {
        key(code, KeyModifiers::NONE, KeyEventKind::Press)
    }

    fn up(code: KeyCode) -> Event {
        key(code, KeyModifiers::NONE, KeyEventKind::Release)
    }

    /// The events of `text` as a console reports a paste.
    fn paste(text: &str) -> Vec<Event> {
        text.chars()
            .flat_map(|character| {
                let code = match character {
                    '\n' => KeyCode::Enter,
                    '\t' => KeyCode::Tab,
                    '\u{1b}' => KeyCode::Esc,
                    other => KeyCode::Char(other),
                };
                [down(code), up(code)]
            })
            .collect()
    }

    /// What `detector` reports for events without a pause between them, and a pause after them.
    fn burst(
        detector: &mut PasteDetector,
        events: impl IntoIterator<Item = Event>,
    ) -> Vec<TerminalInputEvent> {
        let mut out = Vec::new();
        for event in events {
            detector.push(event, &mut out);
        }
        detector.finish(&mut out);
        assert_eq!(detector.pending_gap(), None);
        out
    }

    fn typed(code: KeyCode) -> TerminalInputEvent {
        TerminalInputEvent::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    #[test]
    fn typed_keys_stay_keys() {
        let mut detector = PasteDetector::default();
        for code in [KeyCode::Char('y'), KeyCode::Enter, KeyCode::Up] {
            assert_eq!(burst(&mut detector, [down(code)]), [typed(code)]);
            assert_eq!(burst(&mut detector, [up(code)]), []);
        }
    }

    #[test]
    fn a_burst_of_keys_is_one_paste() {
        let mut detector = PasteDetector::default();
        assert_eq!(
            burst(&mut detector, paste("yes\n\tsı")),
            [TerminalInputEvent::Paste("yes\r\tsı".to_owned())]
        );
        assert_eq!(
            burst(&mut detector, paste("y\n")),
            [TerminalInputEvent::Paste("y\r".to_owned())]
        );
        assert_eq!(
            burst(&mut detector, paste("\u{1b}[200~y\u{1b}[201~")),
            [TerminalInputEvent::Paste(
                "\u{1b}[200~y\u{1b}[201~".to_owned()
            )],
            "a marked paste of one character"
        );
    }

    #[test]
    fn a_paste_may_arrive_in_parts() {
        let mut detector = PasteDetector::default();
        let mut out = Vec::new();
        detector.push(down(KeyCode::Char('a')), &mut out);
        let first = detector.pending_gap().unwrap();
        detector.push(down(KeyCode::Char('b')), &mut out);
        assert!(detector.pending_gap().unwrap() > first);
        assert_eq!(out, []);
    }

    #[test]
    fn a_single_pasted_key_is_told_apart_once_the_console_reports_releases() {
        let mut detector = PasteDetector::default();
        let code = KeyCode::Char('y');
        // The release of the key that started the program proves nothing.
        assert_eq!(burst(&mut detector, [up(KeyCode::Enter)]), []);
        assert_eq!(burst(&mut detector, paste("y")), [typed(code)]);

        assert_eq!(burst(&mut detector, [down(code)]), [typed(code)]);
        assert_eq!(burst(&mut detector, [up(code)]), []);
        assert_eq!(
            burst(&mut detector, paste("y")),
            [TerminalInputEvent::PastedKey(KeyEvent::new(
                code,
                KeyModifiers::NONE
            ))]
        );
    }

    #[test]
    fn keys_that_are_not_text_are_never_swallowed() {
        let mut detector = PasteDetector::default();
        let ctrl_c = key(
            KeyCode::Char('c'),
            KeyModifiers::CONTROL,
            KeyEventKind::Press,
        );
        let Event::Key(ctrl_c_key) = ctrl_c.clone() else {
            panic!("a key");
        };
        let events = [down(KeyCode::Char('a')), down(KeyCode::Left), ctrl_c];
        assert_eq!(
            burst(&mut detector, events),
            [
                TerminalInputEvent::Paste("a".to_owned()),
                typed(KeyCode::Left),
                TerminalInputEvent::Key(ctrl_c_key),
            ]
        );
    }

    #[test]
    fn a_character_entered_by_its_number_arrives_with_a_release() {
        let mut detector = PasteDetector::default();
        // Left over from the command that started the program.
        assert_eq!(burst(&mut detector, [up(KeyCode::Char('t'))]), []);

        for character in ['ж', '@'] {
            let code = KeyCode::Char(character);
            assert_eq!(
                burst(&mut detector, [up(code)]),
                [TerminalInputEvent::PastedKey(KeyEvent::new(
                    code,
                    KeyModifiers::NONE
                ))]
            );
        }
        // A paste on a keyboard layout without brackets.
        let events = [up(KeyCode::Char('['))]
            .into_iter()
            .chain(paste("ж1"))
            .chain([up(KeyCode::Char(']'))]);
        assert_eq!(
            burst(&mut detector, events),
            [TerminalInputEvent::Paste("[ж1]".to_owned())]
        );

        // The release of a typed key is no second character, also if `Shift` was released first.
        assert_eq!(
            burst(
                &mut detector,
                [down(KeyCode::Char('Ö')), up(KeyCode::Char('ö'))]
            ),
            [typed(KeyCode::Char('Ö'))]
        );
        let shifted = KeyCode::Char('@');
        assert_eq!(burst(&mut detector, [down(shifted)]), [typed(shifted)]);
        assert_eq!(burst(&mut detector, [down(shifted)]), [typed(shifted)]);
        assert_eq!(burst(&mut detector, [up(KeyCode::Char('2'))]), []);
    }

    #[test]
    fn shortcuts_in_a_paste_are_marked_as_pasted() {
        let mut detector = PasteDetector::default();
        let alt_y = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::ALT);
        let ctrl_n = KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL);
        assert_eq!(
            burst(&mut detector, [Event::Key(alt_y), Event::Key(ctrl_n)]),
            [
                TerminalInputEvent::PastedKey(alt_y),
                TerminalInputEvent::PastedKey(ctrl_n),
            ]
        );
    }

    #[test]
    fn altgr_characters_are_part_of_the_paste() {
        let mut detector = PasteDetector::default();
        let events = [
            down(KeyCode::Char('a')),
            key(
                KeyCode::Char('@'),
                KeyModifiers::CONTROL | KeyModifiers::ALT,
                KeyEventKind::Press,
            ),
            down(KeyCode::Char('b')),
        ];
        assert_eq!(
            burst(&mut detector, events),
            [TerminalInputEvent::Paste("a@b".to_owned())]
        );
    }
}
