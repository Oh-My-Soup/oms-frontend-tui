//! Drawing of the unified completion popup (`/`, `#` actions, `:emoji:`).

use ratatui::{
    style::Style,
    text::{Line, Span},
};
use unicode_width::UnicodeWidthStr;

use super::ComposerEditor;
use crate::{
    app::TuiAppState,
    autocomplete::{ActiveCompletionPopup, AutocompleteSuggestion, CompletionPopupKind},
    overlay::SelectionStep,
    slash::{PopupEntry, is_complete_without, slash_popup_entries},
    text_layout::clip_to_cols,
    theme::{OmsTheme, SymbolPreset},
    tsp::sanitize_single_line,
};

impl ComposerEditor {
    /// Dismiss the active completion popup (`Esc`).
    pub fn dismiss_popup(&mut self) {
        self.popup_dismissed = true;
    }

    /// Whether the popup was explicitly dismissed via `Esc`.
    pub const fn is_popup_dismissed(&self) -> bool {
        self.popup_dismissed
    }

    /// Compute all live-filtered `/` popup entries for the current draft.
    pub fn matching_popup_items(&self) -> Vec<PopupEntry> {
        let text = self.doc.text();
        if self.popup_dismissed || !text.starts_with('/') || text.contains('\n') {
            return Vec::new();
        }
        slash_popup_entries(text)
    }

    /// Whether the `/` slash-command completion popup is currently visible.
    pub fn is_slash_popup_open(&self) -> bool {
        !self.matching_popup_items().is_empty()
    }

    /// The entry that the popup highlights. `items` are the entries for the draft.
    ///
    /// The first one is highlighted without a key only if the draft needs it. If the draft is a
    /// complete command, `Enter` runs just that.
    pub(crate) fn highlighted(&self, items: &[PopupEntry]) -> Option<usize> {
        let last = items.len().checked_sub(1)?;
        match self.popup_selected {
            Some(selected) => Some(selected.min(last)),
            None => (!is_complete_without(self.doc.text(), items)).then_some(0),
        }
    }

    /// Move the highlight in the popup (`Up` and `Down`) across `items`.
    pub(crate) fn popup_step_items(
        &mut self,
        items: &[PopupEntry],
        step: SelectionStep,
        current: Option<&str>,
    ) {
        if items.is_empty() {
            return;
        }
        let next = if let Some(selected) = self.highlighted(items) {
            step.apply(selected, items.len())
        } else {
            let edge = if step == SelectionStep::Previous {
                SelectionStep::Last
            } else {
                SelectionStep::First
            };
            current
                .and_then(|value| {
                    items
                        .iter()
                        .position(|item| item.label.split(' ').next_back() == Some(value))
                })
                .unwrap_or_else(|| edge.apply(0, items.len()))
        };
        self.popup_selected = Some(next);
    }

    /// Move the highlight in the `/` popup (`Up` and `Down`). If there is none yet, a list of
    /// values starts at `current`, the value that is set now.
    pub fn popup_step(&mut self, step: SelectionStep, current: Option<&str>) {
        let items = self.matching_popup_items();
        self.popup_step_items(&items, step, current);
    }

    /// Autocomplete the highlighted `/` popup entry into the editor (`Tab`).
    pub fn popup_tab_complete(&mut self) -> bool {
        let items = self.matching_popup_items();
        let Some(entry) = self.highlighted(&items).and_then(|index| items.get(index)) else {
            return false;
        };
        self.complete_draft(entry);
        true
    }

    /// Accept the `/` popup on `Enter`:
    /// - If something has to follow the highlighted entry (`/theme` or `/shape` without an
    ///   argument), expands into `"/theme "` / `"/shape "` and returns `None` so the sub-option
    ///   picker opens.
    /// - Otherwise clears the composer and returns the command of the highlighted entry, or the
    ///   draft if no entry is highlighted.
    pub fn popup_enter_accept(&mut self) -> Option<String> {
        let items = self.matching_popup_items();
        self.popup_enter_accept_items(&items)
    }

    pub(crate) fn popup_enter_accept_items(&mut self, items: &[PopupEntry]) -> Option<String> {
        if items.is_empty() {
            return None;
        }
        let entry = self.highlighted(items).and_then(|index| items.get(index));
        if let Some(entry) = entry.filter(|entry| entry.opens_sub_options) {
            self.complete_draft(entry);
            return None;
        }
        // `Tab` leaves room for an argument that can be left out.
        let cmd = entry
            .map_or(self.doc.text(), |entry| entry.completion.as_str())
            .trim_end()
            .to_owned();
        self.end_undo_group();
        self.push_history_entry(cmd.clone());
        self.clear();
        self.undo_stack.clear();
        Some(cmd)
    }

    pub(crate) fn complete_draft(&mut self, entry: &PopupEntry) {
        self.record_undo();
        self.doc.set_plain_text(entry.completion.clone());
        self.cursor_byte = self.doc.text().len();
        self.after_mutation(true);
    }
}

/// Render the `/` slash-command completion popup (`packages/coding-agent/src/ui/styles/composer/popup.ts`).
pub fn render_slash_popup(
    theme: &OmsTheme,
    editor: &ComposerEditor,
    width: usize,
    max_visible_rows: usize,
) -> Vec<Line<'static>> {
    let entries = editor.matching_popup_items();
    let selected = editor.highlighted(&entries);
    render_popup_entries(theme, &entries, selected, width, max_visible_rows)
}

/// Render the active unified completion popup (slash with dynamic badges & frecency,
/// `#` actions/refs, or `:emoji:`) for `state`.
pub fn render_completion_popup(
    theme: &OmsTheme,
    state: &TuiAppState,
    width: usize,
    max_visible_rows: usize,
) -> Vec<Line<'static>> {
    let Some(popup) = state.active_completion_popup() else {
        return Vec::new();
    };
    render_active_popup(theme, &state.composer, &popup, width, max_visible_rows)
}

pub(crate) fn render_active_popup(
    theme: &OmsTheme,
    editor: &ComposerEditor,
    popup: &ActiveCompletionPopup,
    width: usize,
    max_visible_rows: usize,
) -> Vec<Line<'static>> {
    let entries: Vec<PopupEntry> = popup
        .items
        .iter()
        .map(AutocompleteSuggestion::to_popup_entry)
        .collect();
    let selected = match popup.kind {
        CompletionPopupKind::Slash => editor.highlighted(&entries),
        CompletionPopupKind::PromptAction | CompletionPopupKind::Emoji => {
            let last = entries.len().checked_sub(1);
            last.map(|max_idx| editor.highlighted(&entries).unwrap_or(0).min(max_idx))
        }
    };
    render_popup_entries(theme, &entries, selected, width, max_visible_rows)
}

fn render_popup_entries(
    theme: &OmsTheme,
    entries: &[PopupEntry],
    selected: Option<usize>,
    width: usize,
    max_visible_rows: usize,
) -> Vec<Line<'static>> {
    if entries.is_empty() || width < 10 || max_visible_rows == 0 {
        return Vec::new();
    }

    let sym = theme.symbols();
    let term_bg = theme.terminal_bg.to_ratatui();
    let accent_style = Style::default().fg(theme.accent.to_ratatui()).bg(term_bg);
    let badge_style = Style::default()
        .fg(theme.border_accent.to_ratatui())
        .bg(term_bg);
    let text_style = Style::default().fg(theme.text.to_ratatui()).bg(term_bg);
    let muted_style = Style::default().fg(theme.muted.to_ratatui()).bg(term_bg);

    let visible = max_visible_rows.max(1);
    let overflow = entries.len() > visible;
    let row_width = width.saturating_sub(usize::from(overflow));

    let cursor_marker = format!("{} ", sym.nav_cursor);
    let cursor_w = UnicodeWidthStr::width(cursor_marker.as_str());
    let blank_marker = " ".repeat(cursor_w);

    let is_ascii = theme.symbol_preset == SymbolPreset::Ascii;
    let widest_glyph = entries
        .iter()
        .map(|entry| {
            UnicodeWidthStr::width(if is_ascii {
                entry.ascii_glyph
            } else {
                entry.unicode_glyph
            })
        })
        .max()
        .unwrap_or(1);
    let widest_label = entries
        .iter()
        .map(|entry| UnicodeWidthStr::width(sanitize_single_line(&entry.label).as_str()) + 2)
        .max()
        .unwrap_or(16)
        .clamp(16, 26);

    let start = if overflow {
        selected
            .unwrap_or_default()
            .saturating_sub(visible / 2)
            .min(entries.len().saturating_sub(visible))
    } else {
        0
    };
    let end = start.saturating_add(visible).min(entries.len());
    let Some(slice) = entries.get(start..end) else {
        return Vec::new();
    };

    let thumb = if overflow {
        ((visible * visible) / entries.len()).max(1)
    } else {
        0
    };
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "non-negative scrollbar ratio over a short popup list"
    )]
    let thumb_at = if overflow {
        let denom = entries.len().saturating_sub(visible).max(1);
        (((start as f64 / denom as f64) * (slice.len().saturating_sub(thumb)) as f64).round())
            as usize
    } else {
        0
    };

    let mut rows = Vec::with_capacity(slice.len());
    for (rel_idx, entry) in slice.iter().enumerate() {
        let abs_idx = start + rel_idx;
        let is_sel = selected == Some(abs_idx);
        let glyph = if is_ascii {
            entry.ascii_glyph
        } else {
            entry.unicode_glyph
        };
        let glyph_w = UnicodeWidthStr::width(glyph);
        let glyph_pad = " ".repeat(widest_glyph.saturating_sub(glyph_w) + 1);

        let clean_label = sanitize_single_line(&entry.label);
        let clean_desc_raw = sanitize_single_line(&entry.description);
        let prefix_w = cursor_w + widest_glyph + 1;
        let label_w = UnicodeWidthStr::width(clean_label.as_str());
        let label_spacing = " ".repeat(widest_label.saturating_sub(label_w).max(2));
        let desc_start = prefix_w + label_w + label_spacing.len();

        let badge_str = entry
            .badge
            .as_deref()
            .filter(|_| row_width >= 48)
            .map(|raw| clip_to_cols(&sanitize_single_line(raw), 22))
            .filter(|clipped| !clipped.is_empty());
        let badge_reserve = badge_str
            .as_deref()
            .map_or(0, |text| UnicodeWidthStr::width(text) + 2);

        let desc_room = row_width.saturating_sub(desc_start + badge_reserve + 1);
        let desc = if row_width > 40 && desc_room >= 8 {
            clip_to_cols(&clean_desc_raw, desc_room)
        } else {
            String::new()
        };

        let used_cols = desc_start + UnicodeWidthStr::width(desc.as_str());
        let trailing_pad = " ".repeat(row_width.saturating_sub(used_cols + badge_reserve));

        let mut spans = Vec::with_capacity(8);
        if is_sel {
            spans.push(Span::styled(
                format!(
                    "{cursor_marker}{glyph}{glyph_pad}{clean_label}{label_spacing}{desc}{trailing_pad}"
                ),
                accent_style,
            ));
            if let Some(badge) = badge_str {
                spans.push(Span::styled(format!(" {badge} "), accent_style));
            }
        } else {
            spans.push(Span::styled(blank_marker.clone(), text_style));
            spans.push(Span::styled(format!("{glyph}{glyph_pad}"), muted_style));
            spans.push(Span::styled(clean_label, text_style));
            spans.push(Span::styled(
                format!("{label_spacing}{desc}{trailing_pad}"),
                muted_style,
            ));
            if let Some(badge) = badge_str {
                spans.push(Span::styled(format!(" {badge} "), badge_style));
            }
        }

        if overflow {
            let bar_span = if rel_idx >= thumb_at && rel_idx < thumb_at + thumb {
                Span::styled("█".to_owned(), accent_style)
            } else {
                Span::styled("│".to_owned(), muted_style)
            };
            spans.push(bar_span);
        }

        rows.push(Line::from(spans));
    }

    rows
}
