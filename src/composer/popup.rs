//! Drawing of the unified completion popup (`/`, `/skill:`, `@` mentions, `#` actions, `:emoji:`).

use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};
use unicode_width::UnicodeWidthStr;

use super::ComposerEditor;
use crate::{
    app::TuiAppState,
    autocomplete::{
        ActiveCompletionPopup, AutocompleteSuggestion, CompletionPopupKind, MentionScopeId,
    },
    slash::PopupEntry,
    text_layout::clip_to_cols,
    theme::{OmsTheme, SymbolPreset},
    tsp::sanitize_single_line,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PopupHeader {
    None,
    MentionScopes(Option<MentionScopeId>),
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
    render_popup_entries(
        theme,
        &entries,
        selected,
        width,
        max_visible_rows,
        PopupHeader::None,
    )
}

/// Render the active unified completion popup (slash with dynamic badges & frecency, mid-prompt
/// `/skill:`, `@` mention scope bar, `#` actions/refs, or `:emoji:`) for `state`.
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
        CompletionPopupKind::Skill
        | CompletionPopupKind::Mention { .. }
        | CompletionPopupKind::PromptAction
        | CompletionPopupKind::Emoji => {
            let last = entries.len().checked_sub(1);
            last.map(|max_idx| editor.highlighted(&entries).unwrap_or(0).min(max_idx))
        }
    };
    let scope_header = match popup.kind {
        CompletionPopupKind::Mention { active_scope } => PopupHeader::MentionScopes(active_scope),
        CompletionPopupKind::Slash
        | CompletionPopupKind::Skill
        | CompletionPopupKind::PromptAction
        | CompletionPopupKind::Emoji => PopupHeader::None,
    };
    render_popup_entries(
        theme,
        &entries,
        selected,
        width,
        max_visible_rows,
        scope_header,
    )
}

fn render_popup_entries(
    theme: &OmsTheme,
    entries: &[PopupEntry],
    selected: Option<usize>,
    width: usize,
    max_visible_rows: usize,
    header: PopupHeader,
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

    let mut rows = Vec::new();
    let mut remaining_rows = max_visible_rows;
    if let PopupHeader::MentionScopes(active_scope) = header {
        if remaining_rows >= 2 {
            rows.push(render_mention_scope_bar(theme, active_scope, width));
            remaining_rows -= 1;
        }
    }

    let visible = remaining_rows.max(1);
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
        return rows;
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

    rows.reserve(slice.len());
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

fn render_mention_scope_bar(
    theme: &OmsTheme,
    active: Option<MentionScopeId>,
    width: usize,
) -> Line<'static> {
    let term_bg = theme.terminal_bg.to_ratatui();
    let active_style = Style::default()
        .fg(theme.accent.to_ratatui())
        .bg(theme.selected_bg.to_ratatui())
        .add_modifier(Modifier::BOLD);
    let muted_style = Style::default().fg(theme.muted.to_ratatui()).bg(term_bg);
    let dim_style = Style::default().fg(theme.dim.to_ratatui()).bg(term_bg);

    let mut spans = vec![Span::styled("  @ ", dim_style)];
    let mut used = 4usize;
    for scope in MentionScopeId::ALL {
        let token = match scope.namespace() {
            Some(ns) => format!(" {ns}:{} ", scope.label()),
            None => format!(" {} ", scope.label()),
        };
        let token_w = UnicodeWidthStr::width(token.as_str());
        if used + token_w + 1 > width {
            break;
        }
        let style = if active == Some(scope) {
            active_style
        } else {
            muted_style
        };
        spans.push(Span::styled(token, style));
        spans.push(Span::styled(" ".to_owned(), dim_style));
        used += token_w + 1;
    }
    if used < width {
        spans.push(Span::styled(
            " ".repeat(width.saturating_sub(used)),
            dim_style,
        ));
    }
    Line::from(spans)
}
