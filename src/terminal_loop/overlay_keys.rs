//! Keys for the open panel: the session picker or the settings.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::keys::{KeyDispatchOutcome, is_altgr_text};
use crate::{
    app::TuiAppState,
    overlay::{Overlay, SelectionStep, ValueStep},
};

/// What a key means in a panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PanelKey {
    Close,
    Select(SelectionStep),
    /// Resume the selected session, or go to the next value of the setting.
    Accept,
    ChangeValue(ValueStep),
    Type(char),
    DeleteLast,
    DeleteWord,
    ClearFilter,
}

fn panel_key(overlay: &Overlay, key: KeyEvent) -> Option<PanelKey> {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let settings = match overlay {
        Overlay::Sessions(_) => None,
        Overlay::Settings(panel) => Some(panel),
    };
    Some(match key.code {
        KeyCode::Esc => PanelKey::Close,
        KeyCode::Up | KeyCode::BackTab => PanelKey::Select(SelectionStep::Previous),
        KeyCode::Down | KeyCode::Tab => PanelKey::Select(SelectionStep::Next),
        KeyCode::Char('p' | 'P') if ctrl && !alt => PanelKey::Select(SelectionStep::Previous),
        KeyCode::Char('n' | 'N') if ctrl && !alt => PanelKey::Select(SelectionStep::Next),
        KeyCode::PageUp => PanelKey::Select(SelectionStep::PreviousPage),
        KeyCode::PageDown => PanelKey::Select(SelectionStep::NextPage),
        KeyCode::Home => PanelKey::Select(SelectionStep::First),
        KeyCode::End => PanelKey::Select(SelectionStep::Last),
        KeyCode::Enter if key.modifiers.is_empty() => PanelKey::Accept,
        KeyCode::Char('m' | 'M') if ctrl && !alt => PanelKey::Accept,
        KeyCode::Left if settings.is_some() => PanelKey::ChangeValue(ValueStep::Previous),
        KeyCode::Right if settings.is_some() => PanelKey::ChangeValue(ValueStep::Next),
        // Behind other text, a space belongs to the filter.
        KeyCode::Char(' ')
            if !ctrl && !alt && settings.is_some_and(|panel| panel.filter().is_empty()) =>
        {
            PanelKey::ChangeValue(ValueStep::Cycle)
        }
        KeyCode::Backspace if ctrl || alt => PanelKey::DeleteWord,
        KeyCode::Backspace | KeyCode::Char('\u{8}' | '\u{7f}') => PanelKey::DeleteLast,
        KeyCode::Char('h' | 'H') if ctrl && !alt => PanelKey::DeleteLast,
        KeyCode::Char('w' | 'W') if ctrl && !alt => PanelKey::DeleteWord,
        KeyCode::Char('u' | 'U') if ctrl && !alt => PanelKey::ClearFilter,
        KeyCode::Char(ch) if (!ctrl && !alt) || is_altgr_text(ch, key.modifiers) => {
            PanelKey::Type(ch)
        }
        _ => return None,
    })
}

/// How much a key does in the open panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PanelEffect {
    /// It resumes a session or changes a setting. The key that opened the panel can still be held
    /// down, and pasted text can contain such a key.
    Act,
    /// It moves the selection, which only somebody does who sees the panel.
    Look,
    /// It types into the filter, closes the panel, or does nothing.
    Harmless,
}

/// What `key` would do in the open panel. Without one, keys do nothing here.
pub(super) fn effect_on_overlay(state: &TuiAppState, key: KeyEvent) -> PanelEffect {
    let meaning = state.overlay().and_then(|overlay| panel_key(overlay, key));
    match meaning {
        Some(PanelKey::Accept | PanelKey::ChangeValue(_)) => PanelEffect::Act,
        Some(PanelKey::Select(_)) => PanelEffect::Look,
        Some(
            PanelKey::Close
            | PanelKey::Type(_)
            | PanelKey::DeleteLast
            | PanelKey::DeleteWord
            | PanelKey::ClearFilter,
        )
        | None => PanelEffect::Harmless,
    }
}

/// Give a key to the open panel, which takes every key. `None` if no panel is open.
pub(super) fn dispatch_overlay_key(
    state: &mut TuiAppState,
    key: KeyEvent,
) -> Option<KeyDispatchOutcome> {
    let meaning = panel_key(state.overlay()?, key);
    Some(match meaning {
        None => KeyDispatchOutcome::None,
        Some(PanelKey::Close) => close(state),
        Some(PanelKey::Accept) => accept(state),
        Some(PanelKey::ChangeValue(step)) => change_setting(state, step),
        Some(PanelKey::Select(step)) => {
            let rows = state.settings_rows();
            match state.overlay_mut() {
                Some(Overlay::Sessions(picker)) => picker.move_selection(step),
                Some(Overlay::Settings(panel)) => panel.move_selection(step, &rows),
                None => {}
            }
            KeyDispatchOutcome::None
        }
        Some(PanelKey::Type(ch)) => {
            type_into_filter(state, ch.encode_utf8(&mut [0; 4]));
            KeyDispatchOutcome::None
        }
        Some(edit @ (PanelKey::DeleteLast | PanelKey::DeleteWord | PanelKey::ClearFilter)) => {
            edit_filter(state, |filter| match edit {
                PanelKey::DeleteLast => filter.delete_last(),
                PanelKey::DeleteWord => filter.delete_last_word(),
                _ => filter.clear(),
            });
            KeyDispatchOutcome::None
        }
    })
}

/// Add text to the filter of the open panel.
pub(super) fn type_into_filter(state: &mut TuiAppState, text: &str) {
    edit_filter(state, |filter| filter.push_str(text));
}

fn edit_filter(state: &mut TuiAppState, edit: impl FnOnce(&mut crate::overlay::FilterInput)) {
    match state.overlay_mut() {
        Some(Overlay::Sessions(picker)) => picker.edit_filter(edit),
        Some(Overlay::Settings(panel)) => panel.edit_filter(edit),
        None => {}
    }
}

fn close(state: &mut TuiAppState) -> KeyDispatchOutcome {
    let has_no_session = match state.overlay() {
        Some(Overlay::Sessions(picker)) => picker.is_at_start(),
        Some(Overlay::Settings(_)) | None => false,
    };
    state.close_overlay();
    if has_no_session {
        return KeyDispatchOutcome::RuntimeCommand("/new".to_owned());
    }
    KeyDispatchOutcome::None
}

fn accept(state: &mut TuiAppState) -> KeyDispatchOutcome {
    let session = match state.overlay() {
        Some(Overlay::Sessions(picker)) => picker.selected(),
        Some(Overlay::Settings(_)) => return change_setting(state, ValueStep::Cycle),
        None => None,
    };
    let Some(session) = session else {
        return KeyDispatchOutcome::None;
    };
    let command = format!("/resume {}", session.session_id.as_u64());
    let is_current = session.is_current;
    state.close_overlay();
    if is_current {
        return KeyDispatchOutcome::None;
    }
    state.scroll_offset = 0;
    KeyDispatchOutcome::RuntimeCommand(command)
}

fn change_setting(state: &mut TuiAppState, step: ValueStep) -> KeyDispatchOutcome {
    state
        .step_selected_setting(step)
        .map_or(KeyDispatchOutcome::None, |(key, change)| {
            KeyDispatchOutcome::ChangeSetting { key, change }
        })
}
