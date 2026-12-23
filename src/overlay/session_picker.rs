//! The list of stored sessions, from which one is resumed.

use oms_contracts::{BranchId, SessionId};

use super::{SelectionStep, filter::FilterInput};
use crate::tsp::sanitize_terminal_text;

/// A stored session as the picker shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionEntry {
    pub session_id: SessionId,
    /// The branch that a resume opens.
    pub branch_id: BranchId,
    pub title: Option<String>,
    /// The first and the last message of the user.
    pub first_message: Option<String>,
    pub last_message: Option<String>,
    /// How often the user wrote.
    pub turn_count: u64,
    pub updated_at_ms: u64,
    /// The session that is open now.
    pub is_current: bool,
    /// The session belongs to another workspace than the open one.
    pub is_elsewhere: bool,
}

impl SessionEntry {
    /// What names the session in the list.
    pub fn headline(&self) -> &str {
        self.title
            .as_deref()
            .or(self.first_message.as_deref())
            .unwrap_or("(no messages yet)")
    }

    /// The text below the headline. It says what the headline does not.
    pub fn preview(&self) -> Option<&str> {
        let headline = self.headline();
        [&self.last_message, &self.first_message]
            .into_iter()
            .flatten()
            .map(String::as_str)
            .find(|text| *text != headline)
    }

    fn sanitized(mut self) -> Self {
        for text in [
            &mut self.title,
            &mut self.first_message,
            &mut self.last_message,
        ] {
            *text = text
                .as_deref()
                .map(sanitize_terminal_text)
                .map(|clean| clean.split_whitespace().collect::<Vec<_>>().join(" "))
                .filter(|clean| !clean.is_empty());
        }
        self
    }

    fn matches(&self, filter: &FilterInput) -> bool {
        let id = format!("#{}", self.session_id.as_u64());
        let texts = [&self.title, &self.first_message, &self.last_message];
        filter.matches(
            texts
                .into_iter()
                .flatten()
                .map(String::as_str)
                .chain([id.as_str()]),
        )
    }
}

/// The open session picker.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionPicker {
    /// `None` until the host has sent the list.
    sessions: Option<Vec<SessionEntry>>,
    has_more: bool,
    filter: FilterInput,
    /// Position among the sessions that match the filter.
    selected: usize,
    /// Whether no session is open yet, so that closing the picker starts a new one.
    at_start: bool,
}

impl SessionPicker {
    pub(crate) fn new(at_start: bool) -> Self {
        Self {
            at_start,
            ..Self::default()
        }
    }

    pub(crate) fn set_sessions(&mut self, sessions: Vec<SessionEntry>, has_more: bool) {
        self.sessions = Some(sessions.into_iter().map(SessionEntry::sanitized).collect());
        self.has_more = has_more;
        self.selected = 0;
    }

    /// Whether the host has not sent the list yet.
    pub fn is_loading(&self) -> bool {
        self.sessions.is_none()
    }

    /// Whether there are older sessions that the list leaves out.
    pub fn has_more(&self) -> bool {
        self.has_more
    }

    pub fn is_at_start(&self) -> bool {
        self.at_start
    }

    pub fn filter(&self) -> &FilterInput {
        &self.filter
    }

    pub(crate) fn edit_filter(&mut self, edit: impl FnOnce(&mut FilterInput)) {
        edit(&mut self.filter);
        self.selected = 0;
    }

    /// How many sessions the host has sent.
    pub fn total(&self) -> usize {
        self.sessions.as_ref().map_or(0, Vec::len)
    }

    /// The sessions that match the filter, in the order of the host.
    pub fn visible(&self) -> Vec<&SessionEntry> {
        self.sessions
            .iter()
            .flatten()
            .filter(|session| session.matches(&self.filter))
            .collect()
    }

    /// Position of the selected session in [`Self::visible`].
    pub fn selected_index(&self) -> usize {
        self.selected
    }

    pub fn selected(&self) -> Option<&SessionEntry> {
        self.visible().into_iter().nth(self.selected)
    }

    pub(crate) fn move_selection(&mut self, step: SelectionStep) {
        self.selected = step.apply(self.selected, self.visible().len());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: u64, title: Option<&str>, messages: [Option<&str>; 2]) -> SessionEntry {
        let [first, last] = messages.map(|text| text.map(str::to_owned));
        SessionEntry {
            session_id: SessionId::new(id),
            branch_id: BranchId::initial(),
            title: title.map(str::to_owned),
            first_message: first,
            last_message: last,
            turn_count: 1,
            updated_at_ms: 0,
            is_current: false,
            is_elsewhere: false,
        }
    }

    #[test]
    fn a_session_is_named_by_its_title_or_first_message() {
        let named = entry(1, Some("Parser"), [Some("hello"), Some("bye")]);
        assert_eq!((named.headline(), named.preview()), ("Parser", Some("bye")));
        let unnamed = entry(1, None, [Some("hello"), Some("bye")]);
        assert_eq!(
            (unnamed.headline(), unnamed.preview()),
            ("hello", Some("bye"))
        );
        let short = entry(1, None, [Some("hello"), Some("hello")]);
        assert_eq!((short.headline(), short.preview()), ("hello", None));
        assert_eq!(entry(1, None, [None, None]).preview(), None);
    }

    #[test]
    fn the_filter_finds_ids_titles_and_messages_and_selects_the_first_match() {
        let mut picker = SessionPicker::new(false);
        assert!(picker.is_loading());
        picker.set_sessions(
            vec![
                entry(12, Some("Parser"), [Some("hello"), None]),
                entry(7, None, [Some("fix\nthe \x1b[31mlexer"), None]),
                entry(3, None, [Some("other"), Some("about lexers")]),
            ],
            true,
        );
        picker.move_selection(SelectionStep::Last);
        assert_eq!(
            picker.selected().map(|entry| entry.session_id.as_u64()),
            Some(3)
        );

        let mut found = |text: &str| {
            picker.edit_filter(|filter| {
                filter.clear();
                filter.push_str(text);
            });
            assert_eq!(picker.selected_index(), 0);
            picker
                .visible()
                .iter()
                .map(|entry| entry.session_id.as_u64())
                .collect::<Vec<_>>()
        };
        assert_eq!(found("lexer"), [7, 3]);
        assert_eq!(found("#12"), [12]);
        assert_eq!(found("PARS"), [12]);
        assert_eq!(found("nothing"), [] as [u64; 0]);
        assert_eq!(picker.selected(), None);
        picker.edit_filter(FilterInput::clear);
        assert_eq!(picker.visible()[1].headline(), "fix the lexer");
    }
}
