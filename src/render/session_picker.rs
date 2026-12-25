//! The list of stored sessions.

use ratatui::{
    style::{Modifier, Style},
    text::Span,
};

use super::panel::{PanelContent, Row, inner_cols, row_color, style};
use crate::{
    app::TuiAppState,
    overlay::{SessionEntry, SessionPicker, SessionScope},
    theme::{OmsTheme, SymbolPreset},
};

/// From this width on, a session has a second row with details.
const TWO_ROW_COLS: usize = 44;

pub(super) fn render_session_picker<'state>(
    theme: &OmsTheme,
    state: &'state TuiAppState,
    picker: &'state SessionPicker,
    width: usize,
) -> PanelContent<'state> {
    let visible = picker.visible();
    let rows_each = if inner_cols(width) >= TWO_ROW_COLS {
        2
    } else {
        1
    };
    let selected = picker.selected_index().min(visible.len().saturating_sub(1));
    let mut body = Vec::with_capacity(visible.len() * rows_each);
    for (index, session) in visible.iter().enumerate() {
        let is_selected = index == selected;
        let is_pinned = picker.is_pinned(session.session_id);
        body.push(headline_row(
            theme,
            session,
            state.chrome.now_ms,
            is_selected,
            is_pinned,
            rows_each == 1,
        ));
        if rows_each == 2 {
            body.push(detail_row(theme, session, is_selected));
        }
    }
    let is_empty = body.is_empty();
    if is_empty {
        let text = if picker.is_loading() {
            if state.dock.active_turn_id.is_some() {
                "The list comes when the running turn is over…"
            } else {
                "Loading sessions…"
            }
        } else if picker.total() == 0 {
            "There are no saved sessions yet."
        } else {
            "No session matches the filter."
        };
        body.push(Row::text(text, style(theme, theme.muted)));
    }

    let total = picker.total();
    let base_count = match (picker.has_more(), visible.len() == total) {
        _ if picker.is_loading() => String::new(),
        (false, true) => total.to_string(),
        (false, false) => format!("{} of {total}", visible.len()),
        (true, true) => format!("the last {total}"),
        (true, false) => format!("{} of the last {total}", visible.len()),
    };
    let count = match picker.scope() {
        SessionScope::AllFolders => base_count,
        SessionScope::CurrentFolder if base_count.is_empty() => "this folder".to_owned(),
        SessionScope::CurrentFolder => format!("{base_count} · this folder"),
    };
    let entry_rows = if is_empty { 1 } else { rows_each };
    let start = selected * entry_rows;
    let mut details = Vec::new();
    let hints = if let Some(session_id) = picker.pending_delete() {
        details.push(Row::text(
            format!(
                "Delete session #{}? Press y or Enter to confirm · n or Esc to cancel",
                session_id.as_u64()
            ),
            style(theme, theme.warning).add_modifier(Modifier::BOLD),
        ));
        "y/enter confirm delete · n/esc cancel"
    } else if picker.is_at_start() {
        "↑/↓ choose · enter resume · tab folder/all · ctrl+s pin · del delete · esc new session"
    } else {
        "↑/↓ choose · enter resume · tab folder/all · ctrl+s pin · del delete · esc close"
    };
    PanelContent {
        title: "Resume a session",
        count,
        filter: picker.filter(),
        body,
        selected: start..start + entry_rows,
        entry_rows,
        details,
        hints,
    }
}

/// The first row of a session. `has_number` is for lists without the row that names it.
fn headline_row(
    theme: &OmsTheme,
    session: &SessionEntry,
    now_ms: u64,
    is_selected: bool,
    is_pinned: bool,
    has_number: bool,
) -> Row {
    let marker = if is_selected {
        format!("{} ", theme.symbols().nav_cursor)
    } else {
        "  ".to_owned()
    };
    let mut headline = Style::default().fg(row_color(theme, is_selected));
    if session.title.is_some() {
        headline = headline.add_modifier(Modifier::BOLD);
    }
    let mut left = vec![Span::styled(marker, style(theme, theme.accent))];
    if is_pinned {
        let pin = if theme.symbol_preset == SymbolPreset::Ascii {
            "* "
        } else {
            "★ "
        };
        left.push(Span::styled(pin, style(theme, theme.accent)));
    }
    if has_number {
        left.push(Span::styled(
            format!("#{} ", session.session_id.as_u64()),
            style(theme, theme.muted),
        ));
    }
    left.push(Span::styled(session.headline().to_owned(), headline));
    Row {
        left,
        right: Some(Span::styled(
            format_age(now_ms.saturating_sub(session.updated_at_ms)),
            style(theme, theme.muted),
        )),
        is_selected,
    }
}

fn detail_row(theme: &OmsTheme, session: &SessionEntry, is_selected: bool) -> Row {
    let turns = if session.turn_count == 1 {
        "turn"
    } else {
        "turns"
    };
    let muted = style(theme, theme.muted);
    let mut left = vec![Span::styled(
        format!(
            "  #{} · branch {} · {} {turns}",
            session.session_id.as_u64(),
            session.branch_id.as_u64(),
            session.turn_count
        ),
        muted,
    )];
    if session.is_current {
        left.push(Span::styled(" · open now", style(theme, theme.success)));
    } else if session.is_elsewhere {
        left.push(Span::styled(" · other folder", style(theme, theme.warning)));
    }
    if let Some(preview) = session.preview() {
        left.push(Span::styled(format!(" · {preview}"), muted));
    }
    Row {
        left,
        right: None,
        is_selected,
    }
}

/// How long ago something was, in one unit.
pub fn format_age(age_ms: u64) -> String {
    let minutes = age_ms / 60_000;
    let hours = minutes / 60;
    let days = hours / 24;
    match (days, hours, minutes) {
        (0, 0, 0) => "just now".to_owned(),
        (0, 0, _) => format!("{minutes}m ago"),
        (0, _, _) => format!("{hours}h ago"),
        (1..=13, _, _) => format!("{days}d ago"),
        (14..=364, _, _) => format!("{}w ago", days / 7),
        _ => format!("{}y ago", days / 365),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_age_has_one_unit() {
        const MINUTE: u64 = 60_000;
        const DAY: u64 = 24 * 60 * MINUTE;
        for (age, expected) in [
            (0, "just now"),
            (MINUTE - 1, "just now"),
            (5 * MINUTE, "5m ago"),
            (125 * MINUTE, "2h ago"),
            (DAY, "1d ago"),
            (13 * DAY, "13d ago"),
            (14 * DAY, "2w ago"),
            (364 * DAY, "52w ago"),
            (800 * DAY, "2y ago"),
        ] {
            assert_eq!(format_age(age), expected);
        }
    }
}
