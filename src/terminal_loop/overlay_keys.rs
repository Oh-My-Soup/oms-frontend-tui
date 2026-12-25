//! Keyboard dispatch for all interactive overlays (`P0-21`, `P0-24`, `P0-25`).
//!
//! **Security Note (`R16`)**: This module is ONLY invoked after `approval_modal` has been checked
//! as `None`. An approval prompt always takes strict priority over every overlay.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::{
    keys::{KeyDispatchOutcome, is_altgr_text},
    rich_overlay_keys::{
        dispatch_btw_key, dispatch_setup_wizard_key, dispatch_transcript_search_step,
        is_btw_inject_key,
    },
};
use crate::{
    actions::TuiAction,
    app::TuiAppState,
    overlay::{Overlay, SecretPasteChoice, SelectionStep, ValueStep, encode_key_to_pty_bytes},
};

/// What a key means in a filterable list panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PanelKey {
    Close,
    Select(SelectionStep),
    Accept,
    ChangeValue(ValueStep),
    TabAction,
    PinOrRoleAction,
    DeleteAction,
    LabelEditAction,
    Type(char),
    DeleteLast,
    DeleteWord,
    ClearFilter,
}

fn panel_key(overlay: &Overlay, key: KeyEvent) -> Option<PanelKey> {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let settings = match overlay {
        Overlay::Settings(panel) => Some(panel),
        _ => None,
    };
    let uses_tab_toggle = matches!(
        overlay,
        Overlay::Sessions(_)
            | Overlay::Settings(_)
            | Overlay::ModelPicker(_)
            | Overlay::Tree(_)
            | Overlay::Context(_)
            | Overlay::CopyExtractor(_)
    );
    let is_history = matches!(overlay, Overlay::HistorySearch(_));
    let settings_backtab = matches!(overlay, Overlay::Settings(_));
    Some(match key.code {
        KeyCode::Esc => PanelKey::Close,
        KeyCode::BackTab if settings_backtab => PanelKey::PinOrRoleAction,
        KeyCode::Up | KeyCode::BackTab => PanelKey::Select(SelectionStep::Previous),
        KeyCode::Tab if uses_tab_toggle => PanelKey::TabAction,
        KeyCode::Down | KeyCode::Tab => PanelKey::Select(SelectionStep::Next),
        KeyCode::Char('r' | 'R') if ctrl && !alt && is_history => {
            PanelKey::Select(SelectionStep::Next)
        }
        KeyCode::Char('p' | 'P') if ctrl && !alt => PanelKey::Select(SelectionStep::Previous),
        KeyCode::Char('n' | 'N') if ctrl && !alt => PanelKey::Select(SelectionStep::Next),
        KeyCode::Char('s' | 'S') if ctrl && !alt && matches!(overlay, Overlay::Sessions(_)) => {
            PanelKey::PinOrRoleAction
        }
        KeyCode::F(2) if matches!(overlay, Overlay::Sessions(_) | Overlay::ModelPicker(_)) => {
            PanelKey::PinOrRoleAction
        }
        KeyCode::Char('r' | 'R') if ctrl && !alt && matches!(overlay, Overlay::ModelPicker(_)) => {
            PanelKey::PinOrRoleAction
        }
        KeyCode::Delete if matches!(overlay, Overlay::Sessions(_)) => PanelKey::DeleteAction,
        KeyCode::Char('d' | 'D') if ctrl && !alt && matches!(overlay, Overlay::Sessions(_)) => {
            PanelKey::DeleteAction
        }
        KeyCode::Char('l' | 'L') if ctrl && !alt && matches!(overlay, Overlay::Tree(_)) => {
            PanelKey::LabelEditAction
        }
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
    /// It acts on the selected entry (resumes, changes setting, deletes, confirms).
    Act,
    /// It moves the selection, which only somebody does who sees the panel.
    Look,
    /// It types into the filter, closes the panel, or does nothing.
    Harmless,
}

/// What `key` would do in the open panel. Without one, keys do nothing here.
pub(super) fn effect_on_overlay(state: &TuiAppState, key: KeyEvent) -> PanelEffect {
    let Some(overlay) = state.overlay().filter(|_| state.has_active_overlay()) else {
        return PanelEffect::Harmless;
    };
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    match overlay {
        Overlay::PtyConsole(_) => return PanelEffect::Harmless,
        Overlay::Btw(_) => {
            if is_btw_inject_key(state, key) {
                return PanelEffect::Act;
            }
            return match key.code {
                KeyCode::Char('c' | 'C' | 'b' | 'B') if !ctrl && !alt => PanelEffect::Act,
                KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown => {
                    PanelEffect::Look
                }
                _ => PanelEffect::Harmless,
            };
        }
        Overlay::SetupWizard(_) => {
            return match key.code {
                KeyCode::Left | KeyCode::Right | KeyCode::Backspace => PanelEffect::Act,
                KeyCode::Char(' ') if !ctrl && !alt => PanelEffect::Act,
                KeyCode::Enter if key.modifiers.is_empty() => PanelEffect::Act,
                KeyCode::Up | KeyCode::Down => PanelEffect::Look,
                _ => PanelEffect::Harmless,
            };
        }
        _ => {}
    }
    let meaning = panel_key(overlay, key);
    match meaning {
        Some(PanelKey::Accept | PanelKey::ChangeValue(_) | PanelKey::DeleteAction) => {
            PanelEffect::Act
        }
        Some(PanelKey::Select(_)) => PanelEffect::Look,
        Some(
            PanelKey::Close
            | PanelKey::TabAction
            | PanelKey::PinOrRoleAction
            | PanelKey::LabelEditAction
            | PanelKey::Type(_)
            | PanelKey::DeleteLast
            | PanelKey::DeleteWord
            | PanelKey::ClearFilter,
        )
        | None => PanelEffect::Harmless,
    }
}

/// Give a key to the open overlay. `None` if no active (non-minimized) overlay is open.
pub(super) fn dispatch_overlay_key(
    state: &mut TuiAppState,
    key: KeyEvent,
) -> Option<KeyDispatchOutcome> {
    if !state.has_active_overlay() {
        return None;
    }

    // Specialized handlers for overlays with non-list input semantics
    if matches!(state.overlay(), Some(Overlay::PtyConsole(_))) {
        return Some(dispatch_pty_console_key(state, key));
    }
    if matches!(state.overlay(), Some(Overlay::SecretPaste(_))) {
        return Some(dispatch_secret_paste_key(state, key));
    }
    if matches!(state.overlay(), Some(Overlay::Btw(_))) {
        return Some(dispatch_btw_key(state, key));
    }
    if matches!(state.overlay(), Some(Overlay::SetupWizard(_))) {
        return Some(dispatch_setup_wizard_key(state, key));
    }
    if let Some(outcome) = dispatch_transcript_search_step(state, key) {
        return Some(outcome);
    }
    if let Some(Overlay::Tree(tree)) = state.overlay() {
        if tree.editing_label().is_some() {
            return Some(dispatch_tree_label_key(state, key));
        }
    }

    let meaning = panel_key(state.overlay()?, key);
    Some(match meaning {
        None => KeyDispatchOutcome::None,
        Some(PanelKey::Close) => close(state),
        Some(PanelKey::Accept) => accept(state),
        Some(PanelKey::ChangeValue(step)) => change_setting(state, step),
        Some(PanelKey::TabAction) => handle_tab_action(state),
        Some(PanelKey::PinOrRoleAction) => handle_pin_or_role_action(state),
        Some(PanelKey::DeleteAction) => handle_delete_action(state),
        Some(PanelKey::LabelEditAction) => {
            if let Some(Overlay::Tree(tree)) = state.overlay_mut() {
                tree.start_label_edit();
            }
            KeyDispatchOutcome::None
        }
        Some(PanelKey::Select(step)) => {
            move_overlay_selection(state, step);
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

fn dispatch_pty_console_key(state: &mut TuiAppState, key: KeyEvent) -> KeyDispatchOutcome {
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    if key.code == KeyCode::F(12) || (alt && !ctrl && matches!(key.code, KeyCode::Char('b' | 'B')))
    {
        state.minimize_pty_console();
        return KeyDispatchOutcome::None;
    }
    if key.code == KeyCode::PageUp {
        if let Some(Overlay::PtyConsole(pty)) = state.overlay_mut() {
            pty.scroll_up(8);
        }
        return KeyDispatchOutcome::None;
    }
    if key.code == KeyCode::PageDown {
        if let Some(Overlay::PtyConsole(pty)) = state.overlay_mut() {
            pty.scroll_down(8);
        }
        return KeyDispatchOutcome::None;
    }
    if key.code == KeyCode::Esc {
        let is_exited = matches!(
            state.overlay(),
            Some(Overlay::PtyConsole(pty)) if pty.exited().is_some()
        );
        if is_exited {
            state.close_overlay();
            return KeyDispatchOutcome::None;
        }
    }
    let Some(Overlay::PtyConsole(pty)) = state.overlay() else {
        return KeyDispatchOutcome::None;
    };
    let pty_id = pty.pty_id().to_owned();
    if let Some(data) = encode_key_to_pty_bytes(key) {
        return KeyDispatchOutcome::Action(TuiAction::PtyInput { pty_id, data });
    }
    KeyDispatchOutcome::None
}

fn dispatch_secret_paste_key(state: &mut TuiAppState, key: KeyEvent) -> KeyDispatchOutcome {
    match key.code {
        KeyCode::Up => {
            if let Some(Overlay::SecretPaste(prompt)) = state.overlay_mut() {
                prompt.move_selection(SelectionStep::Previous);
            }
            KeyDispatchOutcome::None
        }
        KeyCode::Down => {
            if let Some(Overlay::SecretPaste(prompt)) = state.overlay_mut() {
                prompt.move_selection(SelectionStep::Next);
            }
            KeyDispatchOutcome::None
        }
        KeyCode::Esc => {
            let kind = match state.overlay() {
                Some(Overlay::SecretPaste(prompt)) => prompt.pending().detected_kinds().join(", "),
                _ => String::new(),
            };
            state.close_overlay();
            KeyDispatchOutcome::Action(TuiAction::PastedSecretDecision {
                detected_kind: kind,
                allow_paste: false,
            })
        }
        KeyCode::Enter if key.modifiers.is_empty() => {
            let Some(Overlay::SecretPaste(prompt)) = state.overlay().cloned() else {
                return KeyDispatchOutcome::None;
            };
            let choice = prompt.selected_choice();
            let detected_kind = prompt.pending().detected_kinds().join(", ");
            let pending = prompt.into_pending();
            state.close_overlay();
            match choice {
                SecretPasteChoice::InsertRedacted => {
                    let redacted = pending.redacted_text();
                    let _ = state
                        .composer
                        .insert_pasted_text(&redacted, pending.raw_mode);
                    KeyDispatchOutcome::Action(TuiAction::PastedSecretDecision {
                        detected_kind,
                        allow_paste: false,
                    })
                }
                SecretPasteChoice::Discard => {
                    KeyDispatchOutcome::Action(TuiAction::PastedSecretDecision {
                        detected_kind,
                        allow_paste: false,
                    })
                }
                SecretPasteChoice::InsertRaw => {
                    let raw_mode = pending.raw_mode;
                    let raw = pending.into_raw_text();
                    let _ = state.composer.insert_pasted_text(&raw, raw_mode);
                    KeyDispatchOutcome::Action(TuiAction::PastedSecretDecision {
                        detected_kind,
                        allow_paste: true,
                    })
                }
            }
        }
        _ => KeyDispatchOutcome::None,
    }
}

fn dispatch_tree_label_key(state: &mut TuiAppState, key: KeyEvent) -> KeyDispatchOutcome {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    match key.code {
        KeyCode::Esc => {
            if let Some(Overlay::Tree(tree)) = state.overlay_mut() {
                tree.cancel_label_edit();
            }
            KeyDispatchOutcome::None
        }
        KeyCode::Enter if key.modifiers.is_empty() => {
            let committed = if let Some(Overlay::Tree(tree)) = state.overlay_mut() {
                tree.commit_label_edit()
            } else {
                None
            };
            if let Some((entry_id, label)) = committed {
                KeyDispatchOutcome::Action(TuiAction::TreeLabel { entry_id, label })
            } else {
                KeyDispatchOutcome::None
            }
        }
        KeyCode::Backspace | KeyCode::Char('\u{8}' | '\u{7f}') => {
            if let Some(Overlay::Tree(tree)) = state.overlay_mut() {
                tree.backspace_label();
            }
            KeyDispatchOutcome::None
        }
        KeyCode::Char(ch) if (!ctrl && !alt) || is_altgr_text(ch, key.modifiers) => {
            if let Some(Overlay::Tree(tree)) = state.overlay_mut() {
                tree.push_label_char(ch);
            }
            KeyDispatchOutcome::None
        }
        _ => KeyDispatchOutcome::None,
    }
}

fn move_overlay_selection(state: &mut TuiAppState, step: SelectionStep) {
    let rows = state.settings_rows();
    match state.overlay_mut() {
        Some(Overlay::Sessions(picker)) => picker.move_selection(step),
        Some(Overlay::Settings(panel)) => panel.move_selection(step, &rows),
        Some(Overlay::ModelPicker(picker)) => picker.move_selection(step),
        Some(Overlay::Thinking(selector)) => selector.move_selection(step),
        Some(Overlay::Tree(tree)) => tree.move_selection(step),
        Some(Overlay::Rewind(rewind)) => rewind.move_selection(step),
        Some(Overlay::HistorySearch(history)) => history.move_selection(step),
        Some(Overlay::TranscriptSearch(search)) => search.move_selection(step),
        Some(Overlay::SecretPaste(prompt)) => prompt.move_selection(step),
        Some(Overlay::Hotkeys(hotkeys)) => hotkeys.move_selection(step),
        Some(Overlay::Context(ctx)) => ctx.move_selection(step),
        Some(Overlay::BranchGraph(graph)) => graph.move_selection(step),
        Some(Overlay::CopyExtractor(extractor)) => extractor.move_selection(step),
        Some(Overlay::LinkBrowser(browser)) => browser.move_selection(step),
        Some(Overlay::PtyConsole(_) | Overlay::Btw(_) | Overlay::SetupWizard(_)) | None => {}
    }
}

fn handle_tab_action(state: &mut TuiAppState) -> KeyDispatchOutcome {
    match state.overlay_mut() {
        Some(Overlay::Sessions(picker)) => {
            picker.toggle_scope();
        }
        Some(Overlay::Settings(panel)) => {
            panel.next_tab();
        }
        Some(Overlay::ModelPicker(picker)) => {
            picker.toggle_persistent();
        }
        Some(Overlay::Tree(tree)) => {
            tree.cycle_mode();
        }
        Some(Overlay::Context(ctx)) => {
            ctx.toggle_tab();
        }
        Some(Overlay::CopyExtractor(extractor)) => {
            extractor.cycle_kind_filter();
        }
        _ => {}
    }
    KeyDispatchOutcome::None
}

fn handle_pin_or_role_action(state: &mut TuiAppState) -> KeyDispatchOutcome {
    match state.overlay_mut() {
        Some(Overlay::Sessions(picker)) => {
            if let Some((session_id, pinned)) = picker.toggle_pin_selected() {
                return KeyDispatchOutcome::Action(TuiAction::TogglePinSession {
                    session_id,
                    pinned,
                });
            }
        }
        Some(Overlay::Settings(panel)) => {
            panel.prev_tab();
        }
        Some(Overlay::ModelPicker(picker)) => {
            picker.cycle_target_role();
        }
        _ => {}
    }
    KeyDispatchOutcome::None
}

fn handle_delete_action(state: &mut TuiAppState) -> KeyDispatchOutcome {
    if let Some(Overlay::Sessions(picker)) = state.overlay_mut() {
        if let Some(session_id) = picker.delete_selected() {
            return KeyDispatchOutcome::Action(TuiAction::DeleteSession { session_id });
        }
    }
    KeyDispatchOutcome::None
}

/// Add text to the filter of the open panel.
pub(super) fn type_into_filter(state: &mut TuiAppState, text: &str) {
    edit_filter(state, |filter| filter.push_str(text));
}

fn edit_filter(state: &mut TuiAppState, edit: impl FnOnce(&mut crate::overlay::FilterInput)) {
    match state.overlay_mut() {
        Some(Overlay::Sessions(picker)) => picker.edit_filter(edit),
        Some(Overlay::Settings(panel)) => panel.edit_filter(edit),
        Some(Overlay::ModelPicker(picker)) => picker.edit_filter(edit),
        Some(Overlay::Thinking(selector)) => selector.edit_filter(edit),
        Some(Overlay::Tree(tree)) => tree.edit_filter(edit),
        Some(Overlay::Rewind(rewind)) => rewind.edit_filter(edit),
        Some(Overlay::HistorySearch(history)) => history.edit_filter(edit),
        Some(Overlay::TranscriptSearch(search)) => search.edit_filter(edit),
        Some(Overlay::Hotkeys(hotkeys)) => hotkeys.edit_filter(edit),
        Some(Overlay::Context(ctx)) => ctx.edit_filter(edit),
        Some(Overlay::BranchGraph(graph)) => graph.edit_filter(edit),
        Some(Overlay::CopyExtractor(extractor)) => extractor.edit_filter(edit),
        Some(Overlay::LinkBrowser(browser)) => browser.edit_filter(edit),
        Some(
            Overlay::PtyConsole(_)
            | Overlay::SecretPaste(_)
            | Overlay::Btw(_)
            | Overlay::SetupWizard(_),
        )
        | None => {}
    }
}

fn close(state: &mut TuiAppState) -> KeyDispatchOutcome {
    if let Some(Overlay::Context(ctx)) = state.overlay_mut() {
        if ctx.exit_drill() {
            return KeyDispatchOutcome::None;
        }
    }
    let restore_scroll = match state.overlay() {
        Some(Overlay::TranscriptSearch(search)) => Some(search.saved_scroll_offset()),
        _ => None,
    };
    let has_no_session = match state.overlay() {
        Some(Overlay::Sessions(picker)) => picker.is_at_start(),
        _ => false,
    };
    state.close_overlay();
    if let Some(saved) = restore_scroll {
        state.scroll_offset = saved;
    }
    if has_no_session {
        return KeyDispatchOutcome::RuntimeCommand("/new".to_owned());
    }
    KeyDispatchOutcome::None
}

fn accept(state: &mut TuiAppState) -> KeyDispatchOutcome {
    match state.overlay().cloned() {
        Some(Overlay::Settings(_)) => change_setting(state, ValueStep::Cycle),
        Some(Overlay::Sessions(picker)) => {
            let Some(session) = picker.selected() else {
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
        Some(Overlay::ModelPicker(picker)) => {
            let Some(model) = picker.selected() else {
                return KeyDispatchOutcome::None;
            };
            let action = TuiAction::SelectModel {
                model_id: model.model_id.clone(),
                provider: model.provider.clone(),
                persistent: picker.is_persistent(),
                role: picker.target_role().cloned(),
            };
            state.chrome.model_label.clone_from(&model.display_name);
            state.close_overlay();
            KeyDispatchOutcome::Action(action)
        }
        Some(Overlay::Thinking(selector)) => {
            let Some(effort) = selector.selected() else {
                return KeyDispatchOutcome::None;
            };
            state.chrome.thinking_effort = effort;
            state.close_overlay();
            KeyDispatchOutcome::Action(TuiAction::SelectThinkingEffort { effort })
        }
        Some(Overlay::Tree(tree)) => {
            let Some(node) = tree.selected() else {
                return KeyDispatchOutcome::None;
            };
            let action = TuiAction::TreeJump {
                entry_id: node.entry_id,
                branch_id: node.branch_id,
            };
            state.close_overlay();
            KeyDispatchOutcome::Action(action)
        }
        Some(Overlay::Rewind(rewind)) => {
            let Some(entry) = rewind.selected() else {
                return KeyDispatchOutcome::None;
            };
            let prompt = entry.prompt_text.clone();
            let attachments = entry.attachments.clone();
            let entry_id = entry.entry_id;
            state.composer.set_text(prompt.clone());
            state.composer.set_attachments(attachments.clone());
            state.close_overlay();
            KeyDispatchOutcome::Action(TuiAction::RewindTo {
                entry_id,
                restored_prompt: prompt,
                attachments,
            })
        }
        Some(Overlay::HistorySearch(history)) => {
            let chosen = history.selected().map(str::to_owned);
            state.close_overlay();
            if let Some(entry) = chosen {
                state.composer.set_text(entry);
            }
            KeyDispatchOutcome::None
        }
        Some(Overlay::TranscriptSearch(search)) => {
            let hit_index = search
                .active_match()
                .map(|span| span.entry_index)
                .or_else(|| search.selected().map(|hit| hit.entry_index));
            state.close_overlay();
            if let Some(idx) = hit_index {
                let from_end = state.transcript.len().saturating_sub(idx.saturating_add(1));
                state.scroll_offset = from_end.saturating_mul(3);
                state.clamp_scroll_to_last_layout();
            }
            KeyDispatchOutcome::None
        }
        Some(Overlay::Context(_)) => {
            if let Some(Overlay::Context(ctx)) = state.overlay_mut() {
                let _ = ctx.drill_selected();
            }
            KeyDispatchOutcome::None
        }
        Some(Overlay::BranchGraph(graph)) => {
            let Some(row) = graph.selected() else {
                return KeyDispatchOutcome::None;
            };
            let branch_id = row.node.branch_id;
            state.close_overlay();
            KeyDispatchOutcome::Action(TuiAction::SwitchBranch { branch_id })
        }
        Some(Overlay::CopyExtractor(extractor)) => {
            let Some(item) = extractor.selected() else {
                return KeyDispatchOutcome::None;
            };
            let content = item.content.clone();
            state.close_overlay();
            KeyDispatchOutcome::Copy(content)
        }
        Some(Overlay::LinkBrowser(browser)) => {
            let Some(link) = browser.selected() else {
                return KeyDispatchOutcome::None;
            };
            let url = link.url.clone();
            let label = link.label.clone();
            state.close_overlay();
            KeyDispatchOutcome::Action(TuiAction::OpenLink { url, label })
        }
        Some(
            Overlay::Hotkeys(_)
            | Overlay::PtyConsole(_)
            | Overlay::SecretPaste(_)
            | Overlay::Btw(_)
            | Overlay::SetupWizard(_),
        )
        | None => KeyDispatchOutcome::None,
    }
}

fn change_setting(state: &mut TuiAppState, step: ValueStep) -> KeyDispatchOutcome {
    state
        .step_selected_setting(step)
        .map_or(KeyDispatchOutcome::None, |(key, change)| {
            KeyDispatchOutcome::ChangeSetting { key, change }
        })
}
