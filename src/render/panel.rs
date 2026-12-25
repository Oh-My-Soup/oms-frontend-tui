//! The card of an open panel in the dock, and what the session picker and the settings share.

use std::ops::Range;

use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};

use super::{
    overlay_views::{
        render_history_search, render_model_picker, render_rewind_overlay,
        render_thinking_selector, render_transcript_search, render_tree_overlay,
    },
    pty_console::{render_pty_console, render_secret_paste_prompt},
    rich_overlays::{
        render_branch_graph_overlay, render_btw_panel_overlay, render_context_overlay,
        render_copy_extractor_overlay, render_hotkeys_overlay, render_link_browser_overlay,
        render_setup_wizard_overlay,
    },
    session_picker::render_session_picker,
    settings_panel::render_settings_panel,
};
use crate::{
    app::TuiAppState,
    overlay::{FilterInput, Overlay},
    text_layout::{clip_to_cols, display_width},
    theme::OmsTheme,
};

/// Smallest size of a panel with a frame. Below, only its rows are drawn.
const MIN_FRAMED_COLS: usize = 32;
const MIN_FRAMED_ROWS: usize = 10;

/// In a narrower panel, rows have no text at their right end.
const MIN_COLS_WITH_RIGHT_TEXT: usize = 24;

/// A drawn panel.
pub(super) struct PanelRows {
    pub(super) lines: Vec<Line<'static>>,
    /// Column and row of the cursor, which stands in the filter.
    pub(super) cursor: Option<(usize, usize)>,
}

/// Draw the open panel in at most `max_height` rows.
pub(super) fn render_panel(
    theme: &OmsTheme,
    state: &TuiAppState,
    width: usize,
    max_height: usize,
) -> PanelRows {
    let content = match state.overlay() {
        Some(Overlay::Sessions(picker)) => render_session_picker(theme, state, picker, width),
        Some(Overlay::Settings(panel)) => render_settings_panel(theme, state, panel, width),
        Some(Overlay::ModelPicker(picker)) => render_model_picker(theme, picker, width),
        Some(Overlay::Thinking(selector)) => render_thinking_selector(theme, selector),
        Some(Overlay::Tree(tree)) => render_tree_overlay(theme, state, tree),
        Some(Overlay::Rewind(rewind)) => render_rewind_overlay(theme, state, rewind),
        Some(Overlay::HistorySearch(history)) => render_history_search(theme, history),
        Some(Overlay::TranscriptSearch(search)) => render_transcript_search(theme, search),
        Some(Overlay::PtyConsole(pty)) => return render_pty_console(theme, pty, width, max_height),
        Some(Overlay::SecretPaste(prompt)) => {
            return render_secret_paste_prompt(theme, prompt, width, max_height);
        }
        Some(Overlay::Hotkeys(hotkeys)) => render_hotkeys_overlay(theme, hotkeys),
        Some(Overlay::Context(ctx)) => render_context_overlay(theme, ctx, width),
        Some(Overlay::BranchGraph(graph)) => render_branch_graph_overlay(theme, state, graph),
        Some(Overlay::Btw(btw)) => {
            return render_btw_panel_overlay(theme, btw, state.chrome.now_ms, width, max_height);
        }
        Some(Overlay::CopyExtractor(extractor)) => render_copy_extractor_overlay(theme, extractor),
        Some(Overlay::LinkBrowser(browser)) => render_link_browser_overlay(theme, browser),
        Some(Overlay::SetupWizard(wizard)) => {
            return render_setup_wizard_overlay(theme, wizard, width, max_height);
        }
        None => {
            return PanelRows {
                lines: Vec::new(),
                cursor: None,
            };
        }
    };
    content.draw(theme, width, max_height)
}

/// The parts of a panel, before the height of its list is known.
pub(super) struct PanelContent<'state> {
    pub(super) title: &'static str,
    /// Text at the right end of the title row.
    pub(super) count: String,
    pub(super) filter: &'state FilterInput,
    pub(super) body: Vec<Row>,
    /// The rows of `body` that must stay visible.
    pub(super) selected: Range<usize>,
    /// Rows of one entry of `body`. An entry is never cut.
    pub(super) entry_rows: usize,
    pub(super) details: Vec<Row>,
    pub(super) hints: &'static str,
}

/// A row between the borders.
#[derive(Clone, Default)]
pub(super) struct Row {
    pub(super) left: Vec<Span<'static>>,
    /// Keeps its place at the right end if the row is too long.
    pub(super) right: Option<Span<'static>>,
    pub(super) is_selected: bool,
}

impl Row {
    pub(super) fn text(text: impl Into<String>, style: Style) -> Self {
        Self {
            left: vec![Span::styled(text.into(), style)],
            ..Self::default()
        }
    }

    /// The spans of exactly `cols` columns.
    fn into_spans(self, theme: &OmsTheme, cols: usize) -> Vec<Span<'static>> {
        let background = if self.is_selected {
            theme.selected_bg.to_ratatui()
        } else {
            theme.terminal_bg.to_ratatui()
        };
        let right = self.right.filter(|_| cols >= MIN_COLS_WITH_RIGHT_TEXT);
        let right_cols = right
            .as_ref()
            .map_or(0, |span| display_width(&span.content) + 1)
            .min(cols / 2);
        let mut free = cols - right_cols;
        let mut spans = Vec::with_capacity(self.left.len() + 2);
        for span in self.left {
            let clipped = clip_to_cols(&span.content, free);
            free -= display_width(&clipped);
            spans.push(Span::styled(clipped, span.style.bg(background)));
        }
        spans.push(Span::styled(
            " ".repeat(free),
            Style::default().bg(background),
        ));
        if let Some(right) = right {
            let clipped = clip_to_cols(&right.content, right_cols.saturating_sub(1));
            let pad = right_cols - display_width(&clipped);
            spans.push(Span::styled(
                format!("{}{clipped}", " ".repeat(pad)),
                right.style.bg(background),
            ));
        }
        spans
    }
}

/// The columns that a row of a panel has between the borders.
pub(super) fn inner_cols(width: usize) -> usize {
    if width < MIN_FRAMED_COLS {
        width
    } else {
        width - 4
    }
}

pub(super) fn style(theme: &OmsTheme, color: crate::theme::RgbColor) -> Style {
    Style::default()
        .fg(color.to_ratatui())
        .bg(theme.terminal_bg.to_ratatui())
}

impl PanelContent<'_> {
    fn draw(self, theme: &OmsTheme, width: usize, max_height: usize) -> PanelRows {
        if width < MIN_FRAMED_COLS || max_height < MIN_FRAMED_ROWS {
            return self.draw_without_frame(theme, width, max_height);
        }
        let frame = Frame { theme, width };
        let hints = Row::text(self.hints, style(theme, theme.dim));
        // Two borders, two dividers, the filter and the key hints.
        let chrome_rows = 6 + self.details.len();
        let capacity = max_height.saturating_sub(chrome_rows).max(1);
        let window = self.window(capacity);
        let has_more_below = window.end < self.body.len();

        let mut lines = Vec::with_capacity(chrome_rows + window.len());
        lines.push(frame.top(self.title, &self.count));
        let (filter_row, cursor_col) = filter_row(theme, self.filter, inner_cols(width));
        lines.push(frame.row(filter_row));
        lines.push(frame.divider(if window.start > 0 { " more above " } else { "" }));
        let shown = self.body.into_iter().skip(window.start).take(window.len());
        lines.extend(shown.map(|row| frame.row(row)));
        lines.push(frame.divider(if has_more_below { " more below " } else { "" }));
        lines.extend(self.details.into_iter().map(|row| frame.row(row)));
        lines.push(frame.row(hints));
        lines.push(frame.bottom());
        PanelRows {
            lines,
            cursor: Some((cursor_col + 2, 1)),
        }
    }

    fn window(&self, capacity: usize) -> Range<usize> {
        visible_rows(self.body.len(), &self.selected, self.entry_rows, capacity)
    }

    /// For small terminals: the selected entry first of all, then the filter, then the key hints.
    fn draw_without_frame(self, theme: &OmsTheme, width: usize, max_height: usize) -> PanelRows {
        let mut lines: Vec<Line<'static>> = Vec::new();
        let mut cursor = None;
        let has_filter = max_height >= 2;
        let has_hints = max_height >= 4;
        if has_filter {
            let (row, cursor_col) = filter_row(theme, self.filter, width);
            lines.push(Line::from(row.into_spans(theme, width)));
            cursor = Some((cursor_col, 0));
        }
        let capacity = max_height
            .saturating_sub(usize::from(has_filter) + usize::from(has_hints))
            .max(1);
        let window = self.window(capacity);
        let shown = self.body.into_iter().skip(window.start).take(window.len());
        lines.extend(shown.map(|row| Line::from(row.into_spans(theme, width))));
        if has_hints {
            let hints = Row::text(self.hints, style(theme, theme.dim));
            lines.push(Line::from(hints.into_spans(theme, width)));
        }
        lines.truncate(max_height);
        PanelRows { lines, cursor }
    }
}

/// The row with the filter, and the column of the cursor in it.
fn filter_row(theme: &OmsTheme, filter: &FilterInput, cols: usize) -> (Row, usize) {
    const LABEL: &str = "Filter: ";
    let muted = style(theme, theme.muted);
    if filter.is_empty() {
        let row = Row {
            left: vec![
                Span::styled(LABEL, muted),
                Span::styled("type to narrow the list", style(theme, theme.dim)),
            ],
            ..Row::default()
        };
        return (row, LABEL.len().min(cols.saturating_sub(1)));
    }
    // The end of a long filter is where somebody types.
    let room = cols.saturating_sub(LABEL.len() + 1);
    let mut text = filter.text();
    while display_width(text) > room {
        let mut rest = text.chars();
        rest.next();
        text = rest.as_str();
    }
    let cursor = LABEL.len() + display_width(text);
    let row = Row {
        left: vec![
            Span::styled(LABEL, muted),
            Span::styled(text.to_owned(), style(theme, theme.text)),
        ],
        ..Row::default()
    };
    (row, cursor.min(cols.saturating_sub(1)))
}

/// The part of `len` rows that fits into `capacity` and holds `selected`, in the middle if it can.
/// It has whole entries of `entry_rows` rows, unless not even one fits. If `selected` is larger,
/// its end stays visible: the rows in front can be the title of a group.
fn visible_rows(
    len: usize,
    selected: &Range<usize>,
    entry_rows: usize,
    capacity: usize,
) -> Range<usize> {
    let mut count = capacity.min(len);
    if count >= entry_rows {
        count -= count % entry_rows;
    }
    let start = match count.checked_sub(selected.len()) {
        Some(spare) => selected.start.saturating_sub(spare / 2).min(len - count),
        None => selected.end - count,
    };
    let start = start - start % entry_rows;
    start..start + count
}

struct Frame<'theme> {
    theme: &'theme OmsTheme,
    width: usize,
}

impl Frame<'_> {
    fn border_style(&self) -> Style {
        style(self.theme, self.theme.border)
    }

    fn row(&self, row: Row) -> Line<'static> {
        let vertical = self.theme.symbols().box_round.vertical;
        let mut spans = vec![Span::styled(format!("{vertical} "), self.border_style())];
        spans.extend(row.into_spans(self.theme, inner_cols(self.width)));
        spans.push(Span::styled(format!(" {vertical}"), self.border_style()));
        Line::from(spans)
    }

    fn top(&self, title: &str, count: &str) -> Line<'static> {
        let glyphs = self.theme.symbols().box_round;
        let title_style = style(self.theme, self.theme.accent).add_modifier(Modifier::BOLD);
        let title = format!(" {title} ");
        let count = if count.is_empty() {
            String::new()
        } else {
            format!(" {count} ")
        };
        // Two corners, and at least one line at each end.
        let used = 2 + 3 + display_width(&title) + 1;
        let count = clip_to_cols(&count, self.width.saturating_sub(used));
        let fill = self.width.saturating_sub(used + display_width(&count));
        let rule = |cols: usize| Span::styled(glyphs.horizontal.repeat(cols), self.border_style());
        Line::from(vec![
            Span::styled(glyphs.top_left, self.border_style()),
            rule(3),
            Span::styled(title, title_style),
            rule(fill),
            Span::styled(count, style(self.theme, self.theme.muted)),
            rule(1),
            Span::styled(glyphs.top_right, self.border_style()),
        ])
    }

    fn divider(&self, label: &str) -> Line<'static> {
        let glyphs = self.theme.symbols().box_round;
        let fill = self.width.saturating_sub(3 + display_width(label));
        Line::from(vec![
            Span::styled(
                format!("{}{}", glyphs.tee_right, glyphs.horizontal.repeat(fill)),
                self.border_style(),
            ),
            Span::styled(label.to_owned(), style(self.theme, self.theme.dim)),
            Span::styled(
                format!("{}{}", glyphs.horizontal, glyphs.tee_left),
                self.border_style(),
            ),
        ])
    }

    fn bottom(&self) -> Line<'static> {
        let glyphs = self.theme.symbols().box_round;
        Line::from(Span::styled(
            format!(
                "{}{}{}",
                glyphs.bottom_left,
                glyphs.horizontal.repeat(self.width.saturating_sub(2)),
                glyphs.bottom_right
            ),
            self.border_style(),
        ))
    }
}

/// The color of a selected or another row.
pub(super) fn row_color(theme: &OmsTheme, is_selected: bool) -> Color {
    if is_selected {
        theme.accent.to_ratatui()
    } else {
        theme.text.to_ratatui()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_end_of_a_selection_that_does_not_fit_is_visible() {
        assert_eq!(visible_rows(9, &(3..5), 1, 1), 4..5);
        // The headline of a session says more than its details.
        assert_eq!(visible_rows(8, &(2..4), 2, 1), 2..3);
    }

    #[test]
    fn the_window_has_whole_entries_and_the_selected_one() {
        for entry_rows in 1..=2_usize {
            for entries in 1..9 {
                let len = entries * entry_rows;
                for (entry, capacity) in
                    (0..entries).flat_map(|entry| (1..14).map(move |rows| (entry, rows)))
                {
                    let selected = entry * entry_rows..(entry + 1) * entry_rows;
                    let window = visible_rows(len, &selected, entry_rows, capacity);
                    let context = format!("{selected:?} of {len} in {capacity}: {window:?}");
                    assert!(window.len() <= capacity && window.end <= len, "{context}");
                    assert_eq!(window.start % entry_rows, 0, "{context}");
                    assert!(window.start <= selected.start, "{context}");
                    if capacity >= entry_rows {
                        assert_eq!(window.len() % entry_rows, 0, "{context}");
                        assert!(selected.end <= window.end, "{context}");
                        assert!(
                            capacity - window.len() < entry_rows || window.len() == len,
                            "{context}"
                        );
                    }
                }
            }
        }
    }
}
