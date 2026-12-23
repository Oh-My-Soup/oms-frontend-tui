//! Drawing of the `/` completion popup.

use ratatui::{
    style::Style,
    text::{Line, Span},
};
use unicode_width::UnicodeWidthStr;

use super::ComposerEditor;
use crate::{
    text_layout::clip_to_cols,
    theme::{OmsTheme, SymbolPreset},
};

/// Render the `/` slash-command completion popup (`packages/coding-agent/src/ui/styles/composer/popup.ts`).
pub fn render_slash_popup(
    theme: &OmsTheme,
    editor: &ComposerEditor,
    width: usize,
    max_visible_rows: usize,
) -> Vec<Line<'static>> {
    let entries = editor.matching_popup_items();
    if entries.is_empty() || width < 10 || max_visible_rows == 0 {
        return Vec::new();
    }

    let sym = theme.symbols();
    let term_bg = theme.terminal_bg.to_ratatui();
    let accent_style = Style::default().fg(theme.accent.to_ratatui()).bg(term_bg);
    let text_style = Style::default().fg(theme.text.to_ratatui()).bg(term_bg);
    let muted_style = Style::default().fg(theme.muted.to_ratatui()).bg(term_bg);

    let selected = editor.highlighted(&entries);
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
        .map(|entry| UnicodeWidthStr::width(entry.label.as_str()) + 2)
        .max()
        .unwrap_or(16)
        .clamp(16, 26);

    let start = if overflow {
        selected
            .unwrap_or_default()
            .saturating_sub(visible / 2)
            .min(entries.len() - visible)
    } else {
        0
    };
    #[expect(
        clippy::indexing_slicing,
        reason = "start is at most entries.len() - visible when overflowing, else 0"
    )]
    let slice = &entries[start..(start + visible).min(entries.len())];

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
        let denom = (entries.len() - visible).max(1);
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

        let prefix_w = cursor_w + widest_glyph + 1;
        let label_w = UnicodeWidthStr::width(entry.label.as_str());
        let label_spacing = " ".repeat(widest_label.saturating_sub(label_w).max(2));
        let desc_start = prefix_w + label_w + label_spacing.len();
        let desc_room = row_width.saturating_sub(desc_start + 1);
        let desc = if row_width > 40 && desc_room >= 8 {
            clip_to_cols(&entry.description, desc_room)
        } else {
            String::new()
        };

        let used_cols = desc_start + UnicodeWidthStr::width(desc.as_str());
        let trailing_pad = " ".repeat(row_width.saturating_sub(used_cols));

        let mut spans = Vec::with_capacity(6);
        if is_sel {
            spans.push(Span::styled(
                format!(
                    "{cursor_marker}{glyph}{glyph_pad}{}{label_spacing}{desc}{trailing_pad}",
                    entry.label
                ),
                accent_style,
            ));
        } else {
            spans.push(Span::styled(blank_marker.clone(), text_style));
            spans.push(Span::styled(format!("{glyph}{glyph_pad}"), muted_style));
            spans.push(Span::styled(entry.label.clone(), text_style));
            spans.push(Span::styled(
                format!("{label_spacing}{desc}{trailing_pad}"),
                muted_style,
            ));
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
