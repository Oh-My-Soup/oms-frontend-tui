//! The settings with their values.

use ratatui::{
    style::{Modifier, Style},
    text::Span,
};

use super::panel::{PanelContent, Row, inner_cols, row_color, style};
use crate::{
    app::TuiAppState,
    overlay::{PendingChanges, SettingsPanel},
    settings::{SettingKey, SettingRow, SettingsTab},
    text_layout::{display_width, wrap_soft_words},
    theme::{OmsTheme, SymbolPreset},
};

/// Rows below the list that explain the selected setting.
const DETAIL_ROWS: usize = 2;

/// Columns for the names of the settings, if there is room.
const LABEL_COLS: usize = 34;

pub(super) fn render_settings_panel<'state>(
    theme: &OmsTheme,
    state: &'state TuiAppState,
    panel: &'state SettingsPanel,
    width: usize,
) -> PanelContent<'state> {
    let rows = state.settings_rows();
    let pending = state.pending_settings();
    let visible = panel.visible(&rows);
    let selected = panel.clamped_selected_index(visible.len());
    let label_cols = LABEL_COLS.min(inner_cols(width) / 2);

    let mut body = Vec::with_capacity(visible.len() + 6);
    body.push(tab_strip_row(theme, panel.active_tab()));
    let mut selected_rows = 1..2;
    let mut group = None;
    for (index, row) in visible.iter().enumerate() {
        let is_new_group = group != Some(row.key.group());
        if is_new_group {
            group = Some(row.key.group());
            body.push(Row::text(
                row.key.group().label(),
                style(theme, theme.muted).add_modifier(Modifier::BOLD),
            ));
        }
        if index == selected {
            // The name of the group stays visible with its first setting.
            let start = body.len() - usize::from(is_new_group);
            selected_rows = start..body.len() + 1;
        }
        body.push(setting_row(
            theme,
            pending,
            row,
            label_cols,
            index == selected,
        ));
    }
    if visible.is_empty() {
        let empty_message = if panel.filter().is_empty() {
            "No settings in this tab."
        } else {
            "No setting matches the filter."
        };
        body.push(Row::text(empty_message, style(theme, theme.muted)));
    }

    let current = visible.get(selected).copied();
    let count = match panel.active_tab() {
        Some(tab) => format!("{} ({}/{})", tab.label(), visible.len(), rows.len()),
        None if visible.len() == rows.len() => String::new(),
        None => format!("{} of {}", visible.len(), rows.len()),
    };
    PanelContent {
        title: "Settings",
        count,
        filter: panel.filter(),
        body,
        selected: selected_rows,
        entry_rows: 1,
        details: detail_rows(theme, state, current, inner_cols(width)),
        hints: match (
            current.is_some_and(|row| pending.can_step(row)),
            panel.filter().is_empty(),
        ) {
            (true, true) => "↑/↓ choose · ←/→/enter/space change · tab pages · esc close",
            (true, false) => "↑/↓ choose · ←/→ or enter change · tab pages · esc close",
            (false, _) => "↑/↓ choose · tab pages · type to filter · esc close",
        },
    }
}

fn tab_strip_row(theme: &OmsTheme, active: Option<SettingsTab>) -> Row {
    let mut left = Vec::with_capacity(SettingsTab::ALL.len() * 2 + 2);
    let all_style = if active.is_none() {
        style(theme, theme.accent).add_modifier(Modifier::BOLD)
    } else {
        style(theme, theme.dim)
    };
    left.push(Span::styled(
        if active.is_none() { "[All]" } else { "All" },
        all_style,
    ));
    for tab in SettingsTab::ALL {
        left.push(Span::styled(" ", style(theme, theme.dim)));
        let is_active = active == Some(tab);
        let tab_style = if is_active {
            style(theme, theme.accent).add_modifier(Modifier::BOLD)
        } else {
            style(theme, theme.dim)
        };
        left.push(Span::styled(
            if is_active {
                format!("[{}]", tab.label())
            } else {
                tab.label().to_owned()
            },
            tab_style,
        ));
    }
    Row {
        left,
        right: None,
        is_selected: false,
    }
}

fn setting_row(
    theme: &OmsTheme,
    pending: &PendingChanges,
    row: &SettingRow,
    label_cols: usize,
    is_selected: bool,
) -> Row {
    let marker = if is_selected {
        format!("{} ", theme.symbols().nav_cursor)
    } else {
        "  ".to_owned()
    };
    let label = row.key.label();
    let gap = label_cols.saturating_sub(2 + display_width(label)).max(1);
    let shown = pending.shown_value(row);
    let value = if is_selected && pending.can_step(row) {
        let [before, after] = if theme.symbol_preset == SymbolPreset::Ascii {
            ["< ", " >"]
        } else {
            ["‹ ", " ›"]
        };
        format!("{before}{shown}{after}")
    } else {
        shown.to_owned()
    };

    let mut left = vec![
        Span::styled(marker, style(theme, theme.accent)),
        Span::styled(
            format!("{label}{}", " ".repeat(gap)),
            Style::default().fg(row_color(theme, is_selected)),
        ),
        Span::styled(value, value_style(theme, row, shown)),
    ];
    if pending.value(row.key).is_some() {
        left.push(Span::styled("  applying…", style(theme, theme.warning)));
    } else if row.note.is_some() {
        left.push(Span::styled("  *", style(theme, theme.warning)));
    }
    Row {
        left,
        right: None,
        is_selected,
    }
}

/// Values that take away protection have the color of an error.
fn value_style(theme: &OmsTheme, row: &SettingRow, shown: &str) -> Style {
    let color = match (row.key, shown) {
        (SettingKey::ApprovalMode, "yolo") | (SettingKey::ShellSandbox, "off") => theme.error,
        _ if row.is_editable() => theme.accent,
        _ => theme.muted,
    };
    style(theme, color)
}

/// What the selected setting is about, and what its value means or why it did not change. Always
/// two rows, so that the list does not jump.
fn detail_rows(
    theme: &OmsTheme,
    state: &TuiAppState,
    row: Option<&SettingRow>,
    cols: usize,
) -> Vec<Row> {
    let mut rows = Vec::with_capacity(DETAIL_ROWS);
    if let Some(problem) = &state.settings().problem {
        let problem_style = style(theme, theme.error);
        let wrapped = wrap_soft_words(problem, cols, cols);
        rows.extend(
            wrapped
                .into_iter()
                .take(DETAIL_ROWS)
                .map(|text| Row::text(text, problem_style)),
        );
    } else if let Some(row) = row {
        rows.push(Row::text(row.key.description(), style(theme, theme.muted)));
        if row.is_editable() && !state.pending_settings().can_step(row) {
            rows.push(Row::text(
                format!(
                    "Change your own value with `/settings {} <value>`",
                    row.key.name()
                ),
                style(theme, theme.text),
            ));
        } else if let Some(note) = &row.note {
            rows.push(Row::text(format!("* {note}"), style(theme, theme.warning)));
        } else {
            let shown = state.pending_settings().shown_value(row);
            let choices = row.key.choices();
            let meaning = choices.iter().find(|choice| choice.value == shown);
            rows.extend(meaning.map(|choice| {
                Row::text(
                    format!("{}: {}", choice.value, choice.description),
                    style(theme, theme.text),
                )
            }));
        }
    }
    rows.resize_with(DETAIL_ROWS, Row::default);
    rows
}
