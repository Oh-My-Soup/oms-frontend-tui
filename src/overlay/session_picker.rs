//! Enhanced `/resume` session picker: `Tab` folder/all scope toggle, fuzzy search,
//! pin/unpin, and confirmed delete actions.

use std::collections::BTreeSet;

use oms_contracts::{BranchId, SessionId};

use super::{SelectionStep, filter::FilterInput};
use crate::{slash::subsequence_score, tsp::sanitize_terminal_text};

/// Folder scope toggled via `Tab` inside the `/resume` session picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SessionScope {
    /// Show sessions across all workspaces/folders.
    #[default]
    AllFolders,
    /// Show only sessions belonging to the current folder (`!is_elsewhere`).
    CurrentFolder,
}

impl SessionScope {
    /// Toggle between `AllFolders` and `CurrentFolder`.
    pub const fn toggle(self) -> Self {
        match self {
            Self::AllFolders => Self::CurrentFolder,
            Self::CurrentFolder => Self::AllFolders,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::AllFolders => "all folders",
            Self::CurrentFolder => "this folder",
        }
    }
}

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
        if filter.matches(
            texts
                .into_iter()
                .flatten()
                .map(String::as_str)
                .chain([id.as_str()]),
        ) {
            return true;
        }
        // Fallback fuzzy subsequence matching when multi-word substring didn't match directly.
        let query = filter.text();
        if query.is_empty() || query.contains(' ') {
            return false;
        }
        let matched = texts
            .into_iter()
            .flatten()
            .map(String::as_str)
            .chain([id.as_str()])
            .any(|text| subsequence_score(query, text).is_some());
        matched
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
    /// Folder scope (`AllFolders` vs `CurrentFolder`, toggled with `Tab`).
    scope: SessionScope,
    /// Pinned session IDs sorted to the top of the list.
    pinned: BTreeSet<SessionId>,
    /// Session awaiting explicit user confirmation before emitting a delete request.
    pending_delete: Option<SessionId>,
}

impl SessionPicker {
    pub(crate) fn new(at_start: bool) -> Self {
        Self {
            at_start,
            ..Self::default()
        }
    }

    pub(crate) fn set_sessions(&mut self, sessions: Vec<SessionEntry>, has_more: bool) {
        let prev_id = self.selected().map(|entry| entry.session_id);
        let sanitized: Vec<SessionEntry> =
            sessions.into_iter().map(SessionEntry::sanitized).collect();
        if let Some(pending) = self.pending_delete {
            if !sanitized.iter().any(|entry| entry.session_id == pending) {
                self.pending_delete = None;
            }
        }
        self.sessions = Some(sanitized);
        self.has_more = has_more;
        let visible = self.visible();
        self.selected = match prev_id {
            Some(id) => visible
                .iter()
                .position(|entry| entry.session_id == id)
                .unwrap_or_else(|| self.selected.min(visible.len().saturating_sub(1))),
            None => 0,
        };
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

    /// Current folder filter scope (`AllFolders` or `CurrentFolder`).
    pub const fn scope(&self) -> SessionScope {
        self.scope
    }

    /// Toggle between current-folder sessions and all-folder sessions (`Tab`).
    pub fn toggle_scope(&mut self) -> SessionScope {
        self.scope = self.scope.toggle();
        self.selected = 0;
        self.pending_delete = None;
        self.scope
    }

    /// Whether `session_id` is pinned.
    pub fn is_pinned(&self, session_id: SessionId) -> bool {
        self.pinned.contains(&session_id)
    }

    /// Toggle pin state on the selected session, returning `(session_id, is_now_pinned)`. It stays
    /// selected at its new place in the list.
    pub fn toggle_pin_selected(&mut self) -> Option<(SessionId, bool)> {
        self.pending_delete = None;
        let session_id = self.selected()?.session_id;
        let is_pinned = if self.pinned.remove(&session_id) {
            false
        } else {
            self.pinned.insert(session_id);
            true
        };
        let place = self
            .visible()
            .iter()
            .position(|entry| entry.session_id == session_id);
        self.selected = place.unwrap_or(self.selected);
        Some((session_id, is_pinned))
    }

    /// Session currently awaiting explicit delete confirmation, if any.
    pub const fn pending_delete(&self) -> Option<SessionId> {
        self.pending_delete
    }

    /// Arm delete confirmation for the currently selected session without removing it from the list.
    pub fn request_delete_selected(&mut self) -> Option<SessionId> {
        let session_id = self.selected()?.session_id;
        self.pending_delete = Some(session_id);
        Some(session_id)
    }

    /// Confirm the armed delete request, returning its [`SessionId`] while keeping the row visible
    /// until the host sends an updated session list.
    pub fn confirm_pending_delete(&mut self) -> Option<SessionId> {
        let session_id = self.pending_delete.take()?;
        let still_exists = self
            .sessions
            .as_ref()
            .is_some_and(|list| list.iter().any(|entry| entry.session_id == session_id));
        still_exists.then_some(session_id)
    }

    /// Cancel any armed delete confirmation.
    pub fn cancel_pending_delete(&mut self) {
        self.pending_delete = None;
    }

    pub fn filter(&self) -> &FilterInput {
        &self.filter
    }

    pub(crate) fn edit_filter(&mut self, edit: impl FnOnce(&mut FilterInput)) {
        edit(&mut self.filter);
        self.selected = 0;
        self.pending_delete = None;
    }

    /// How many sessions the host has sent.
    pub fn total(&self) -> usize {
        self.sessions.as_ref().map_or(0, Vec::len)
    }

    /// The sessions that match the active scope and filter, with pinned sessions first.
    pub fn visible(&self) -> Vec<&SessionEntry> {
        let mut matched: Vec<&SessionEntry> = self
            .sessions
            .iter()
            .flatten()
            .filter(|session| {
                let in_scope = match self.scope {
                    SessionScope::AllFolders => true,
                    SessionScope::CurrentFolder => !session.is_elsewhere,
                };
                in_scope && session.matches(&self.filter)
            })
            .collect();
        if !self.pinned.is_empty() {
            matched.sort_by_key(|session| !self.pinned.contains(&session.session_id));
        }
        matched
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
        self.pending_delete = None;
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
        // Fuzzy subsequence match (`prsr` -> `Parser`)
        assert_eq!(found("prsr"), [12]);
        assert_eq!(found("nothing"), [] as [u64; 0]);
        assert_eq!(picker.selected(), None);
        picker.edit_filter(FilterInput::clear);
        assert_eq!(picker.visible()[1].headline(), "fix the lexer");
    }

    #[test]
    fn scope_toggle_pin_and_delete_work_cleanly() {
        let mut picker = SessionPicker::new(false);
        let mut remote = entry(20, Some("Other Repo"), [None, None]);
        remote.is_elsewhere = true;
        picker.set_sessions(vec![entry(10, Some("Local"), [None, None]), remote], false);
        assert_eq!(picker.visible().len(), 2);

        picker.toggle_scope();
        assert_eq!(picker.scope(), SessionScope::CurrentFolder);
        assert_eq!(picker.visible().len(), 1);
        assert_eq!(picker.visible()[0].session_id.as_u64(), 10);

        picker.toggle_scope();
        picker.move_selection(SelectionStep::Next);
        assert_eq!(
            picker.toggle_pin_selected(),
            Some((SessionId::new(20), true))
        );
        assert_eq!(picker.visible()[0].session_id.as_u64(), 20);
        // The pinned session moves to the top, and the selection goes with it.
        assert_eq!(
            picker.toggle_pin_selected(),
            Some((SessionId::new(20), false))
        );
        // Delete requires explicit confirmation and keeps the row until the host refreshes the list.
        assert_eq!(picker.request_delete_selected(), Some(SessionId::new(20)));
        assert_eq!(picker.pending_delete(), Some(SessionId::new(20)));
        assert_eq!(picker.visible().len(), 2);
        assert_eq!(picker.confirm_pending_delete(), Some(SessionId::new(20)));
        assert_eq!(picker.pending_delete(), None);
        assert_eq!(picker.visible().len(), 2);
    }
}
