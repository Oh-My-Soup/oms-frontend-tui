//! `PanelContent` renderers for Model Picker/Hub, Thinking Selector, `/tree`, `/rewind`,
//! `Ctrl+R` History Search, and `Alt+/` Transcript Search (`P0-21`, `P0-25`).

use oms_contracts::ModelRole;
use ratatui::{
    style::{Modifier, Style},
    text::Span,
};

use super::{
    panel::{PanelContent, Row, row_color, style},
    session_picker::format_age,
};
use crate::{
    app::TuiAppState,
    overlay::{
        HistorySearchOverlay, ModelPicker, RewindOverlay, ThinkingSelector,
        TranscriptSearchOverlay, TreeNodeRole, TreeOverlay,
    },
    status_bar::format_context_window,
    theme::{OmsTheme, SymbolPreset},
    tsp::sanitize_single_line,
};

pub(super) fn render_model_picker<'state>(
    theme: &OmsTheme,
    picker: &'state ModelPicker,
    _width: usize,
) -> PanelContent<'state> {
    let visible = picker.visible();
    let selected = picker.selected_index();
    let is_ascii = theme.symbol_preset == SymbolPreset::Ascii;

    let mut body = Vec::new();
    let mut selected_range = 0..1;
    let mut last_provider: Option<&str> = None;

    for (idx, entry) in visible.iter().enumerate() {
        let is_sel = idx == selected;
        if picker.filter().is_empty() && last_provider != Some(entry.provider.as_str()) {
            last_provider = Some(&entry.provider);
            let group_start = body.len();
            body.push(Row::text(
                format!(" {} ", entry.provider.to_uppercase()),
                style(theme, theme.border_accent).add_modifier(Modifier::BOLD),
            ));
            if is_sel {
                selected_range = group_start..group_start + 2;
            }
        }
        let row_idx = body.len();
        let marker = if is_sel {
            format!("{} ", theme.symbols().nav_cursor)
        } else {
            "  ".to_owned()
        };
        let mut left = vec![
            Span::styled(marker, style(theme, theme.accent)),
            Span::styled(
                entry.display_name.clone(),
                Style::default()
                    .fg(row_color(theme, is_sel))
                    .add_modifier(if entry.is_active {
                        Modifier::BOLD
                    } else {
                        Modifier::empty()
                    }),
            ),
        ];
        if entry.is_active {
            left.push(Span::styled(" · active", style(theme, theme.success)));
        }
        if !entry.assigned_roles.is_empty() {
            let roles = entry
                .assigned_roles
                .iter()
                .map(ModelRole::as_str)
                .collect::<Vec<_>>()
                .join(",");
            left.push(Span::styled(
                format!(" [{roles}]"),
                style(theme, theme.border_accent),
            ));
        }

        let mut badges = Vec::new();
        if entry.supports_thinking {
            badges.push(if is_ascii { "[T]" } else { "💭" }.to_owned());
        }
        if entry.supports_vision {
            badges.push(if is_ascii { "[V]" } else { "👁" }.to_owned());
        }
        if entry.context_window > 0 {
            badges.push(format_context_window(entry.context_window));
        }
        if let Some(price) = entry.pricing_badge() {
            badges.push(price);
        }
        let right = (!badges.is_empty())
            .then(|| Span::styled(badges.join(" · "), style(theme, theme.muted)));

        body.push(Row {
            left,
            right,
            is_selected: is_sel,
        });
        if is_sel && selected_range.end != row_idx + 1 {
            selected_range = row_idx..row_idx + 1;
        }
    }

    if body.is_empty() {
        body.push(Row::text(
            "No models match the filter.",
            style(theme, theme.muted),
        ));
    }

    let mode_tag = if picker.is_persistent() {
        "persistent (Alt+M)"
    } else {
        "session-only (Alt+P)"
    };
    let role_tag = picker
        .target_role()
        .map_or_else(String::new, |role| format!(" · role: {}", role.as_str()));
    let count = format!(
        "{}/{} · {mode_tag}{role_tag}",
        visible.len(),
        picker.total()
    );

    let mut details = Vec::new();
    if let Some(sel) = picker.selected() {
        details.push(Row::text(
            format!("ID: {} · Provider: {}", sel.model_id, sel.provider),
            style(theme, theme.muted),
        ));
    }

    PanelContent {
        title: "Model Hub",
        count,
        filter: picker.filter(),
        body,
        selected: selected_range,
        entry_rows: 1,
        details,
        hints: "↑/↓ choose · enter select · tab temp/persist · f2 role · esc close",
    }
}

pub(super) fn render_thinking_selector<'state>(
    theme: &OmsTheme,
    selector: &'state ThinkingSelector,
) -> PanelContent<'state> {
    let visible = selector.visible();
    let selected = selector.selected_index();
    let mut body = Vec::with_capacity(visible.len());

    for (idx, (effort, desc)) in visible.iter().enumerate() {
        let is_sel = idx == selected;
        let marker = if is_sel {
            format!("{} ", theme.symbols().nav_cursor)
        } else {
            "  ".to_owned()
        };
        let pie = theme.symbols().effort_pie(*effort);
        let effort_color = theme.thinking_color(*effort);
        let mut left = vec![
            Span::styled(marker, style(theme, theme.accent)),
            Span::styled(format!("{pie} "), style(theme, effort_color)),
            Span::styled(
                format!("{:<8}", effort.as_str()),
                Style::default()
                    .fg(row_color(theme, is_sel))
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!(" {desc}"), style(theme, theme.muted)),
        ];
        if *effort == selector.current() {
            left.push(Span::styled(" · active", style(theme, theme.success)));
        }
        body.push(Row {
            left,
            right: None,
            is_selected: is_sel,
        });
    }
    if body.is_empty() {
        body.push(Row::text(
            "No effort level matches the filter.",
            style(theme, theme.muted),
        ));
    }
    PanelContent {
        title: "Thinking Effort",
        count: selector.current().as_str().to_owned(),
        filter: selector.filter(),
        body,
        selected: selected..selected + 1,
        entry_rows: 1,
        details: Vec::new(),
        hints: "↑/↓ choose · enter apply · esc close",
    }
}

pub(super) fn render_tree_overlay<'state>(
    theme: &OmsTheme,
    state: &'state TuiAppState,
    tree: &'state TreeOverlay,
) -> PanelContent<'state> {
    let visible = tree.visible();
    let selected = tree.selected_index();
    let is_ascii = theme.symbol_preset == SymbolPreset::Ascii;
    let mut body = Vec::with_capacity(visible.len().max(1));

    for (idx, node) in visible.iter().enumerate() {
        let is_sel = idx == selected;
        let marker = if is_sel {
            format!("{} ", theme.symbols().nav_cursor)
        } else {
            "  ".to_owned()
        };
        let indent = "  ".repeat(node.depth.min(8));
        let branch_glyph = if node.depth == 0 {
            ""
        } else if is_ascii {
            "|- "
        } else {
            "├─ "
        };
        let role_tag = match node.role {
            TreeNodeRole::User => "you",
            TreeNodeRole::Assistant => "asst",
            TreeNodeRole::Tool => "tool",
            TreeNodeRole::BranchPoint => "branch",
        };
        let mut left = vec![
            Span::styled(marker, style(theme, theme.accent)),
            Span::styled(format!("{indent}{branch_glyph}"), style(theme, theme.dim)),
            Span::styled(
                format!("#{} [{role_tag}] ", node.entry_id),
                style(theme, theme.muted),
            ),
            Span::styled(
                node.summary.clone(),
                Style::default().fg(row_color(theme, is_sel)),
            ),
        ];
        if let Some(lbl) = &node.label {
            left.push(Span::styled(
                format!(" 🏷 {lbl}"),
                style(theme, theme.accent),
            ));
        }
        if node.is_current {
            left.push(Span::styled(" · head", style(theme, theme.success)));
        }
        let age = format_age(state.chrome.now_ms.saturating_sub(node.timestamp_ms));
        body.push(Row {
            left,
            right: Some(Span::styled(
                format!("b{} · {age}", node.branch_id.as_u64()),
                style(theme, theme.muted),
            )),
            is_selected: is_sel,
        });
    }
    if body.is_empty() {
        body.push(Row::text(
            "No tree nodes match the active filter.",
            style(theme, theme.muted),
        ));
    }

    let mut details = Vec::new();
    if let Some(draft_label) = tree.editing_label() {
        details.push(Row::text(
            format!("Label: {draft_label}_  (enter save · esc cancel)"),
            style(theme, theme.accent).add_modifier(Modifier::BOLD),
        ));
    }

    PanelContent {
        title: "Conversation Tree",
        count: format!(
            "{} · {}/{}",
            tree.mode().as_str(),
            visible.len(),
            tree.total()
        ),
        filter: tree.filter(),
        body,
        selected: selected..selected + 1,
        entry_rows: 1,
        details,
        hints: "↑/↓ move · enter jump · tab filter · ctrl+l label · esc close",
    }
}

pub(super) fn render_rewind_overlay<'state>(
    theme: &OmsTheme,
    state: &'state TuiAppState,
    rewind: &'state RewindOverlay,
) -> PanelContent<'state> {
    let visible = rewind.visible();
    let selected = rewind.selected_index();
    let mut body = Vec::with_capacity(visible.len().max(1));

    for (idx, entry) in visible.iter().enumerate() {
        let is_sel = idx == selected;
        let marker = if is_sel {
            format!("{} ", theme.symbols().nav_cursor)
        } else {
            "  ".to_owned()
        };
        let mut left = vec![
            Span::styled(marker, style(theme, theme.accent)),
            Span::styled(format!("#{} ", entry.entry_id), style(theme, theme.muted)),
            Span::styled(
                entry.headline(),
                Style::default().fg(row_color(theme, is_sel)),
            ),
        ];
        if !entry.attachments.is_empty() {
            left.push(Span::styled(
                format!(" [{} attachments]", entry.attachments.len()),
                style(theme, theme.border_accent),
            ));
        }
        let age = format_age(state.chrome.now_ms.saturating_sub(entry.timestamp_ms));
        body.push(Row {
            left,
            right: Some(Span::styled(age, style(theme, theme.muted))),
            is_selected: is_sel,
        });
    }
    if body.is_empty() {
        body.push(Row::text(
            "No earlier prompts available to rewind.",
            style(theme, theme.muted),
        ));
    }

    PanelContent {
        title: "Rewind to Prompt",
        count: format!("{}/{}", visible.len(), rewind.total()),
        filter: rewind.filter(),
        body,
        selected: selected..selected + 1,
        entry_rows: 1,
        details: Vec::new(),
        hints: "↑/↓ choose · enter restore prompt & attachments · esc close",
    }
}

pub(super) fn render_history_search<'state>(
    theme: &OmsTheme,
    history: &'state HistorySearchOverlay,
) -> PanelContent<'state> {
    let visible = history.visible();
    let selected = history.selected_index();
    let mut body = Vec::with_capacity(visible.len().max(1));

    for (idx, item) in visible.iter().enumerate() {
        let is_sel = idx == selected;
        let marker = if is_sel {
            format!("{} ", theme.symbols().nav_cursor)
        } else {
            "  ".to_owned()
        };
        body.push(Row {
            left: vec![
                Span::styled(marker, style(theme, theme.accent)),
                Span::styled(
                    sanitize_single_line(item),
                    Style::default().fg(row_color(theme, is_sel)),
                ),
            ],
            right: None,
            is_selected: is_sel,
        });
    }
    if body.is_empty() {
        body.push(Row::text(
            "No matching prompt history entries.",
            style(theme, theme.muted),
        ));
    }
    PanelContent {
        title: "Prompt History (Ctrl+R)",
        count: format!("{}/{}", visible.len(), history.total()),
        filter: history.filter(),
        body,
        selected: selected..selected + 1,
        entry_rows: 1,
        details: Vec::new(),
        hints: "↑/↓ or ctrl+r next · enter insert into composer · esc cancel",
    }
}

pub(super) fn render_transcript_search<'state>(
    theme: &OmsTheme,
    search: &'state TranscriptSearchOverlay,
) -> PanelContent<'state> {
    let visible = search.visible();
    let selected = search.selected_index();
    let mut body = Vec::with_capacity(visible.len().max(1));

    for (idx, hit) in visible.iter().enumerate() {
        let is_sel = idx == selected;
        let marker = if is_sel {
            format!("{} ", theme.symbols().nav_cursor)
        } else {
            "  ".to_owned()
        };
        body.push(Row {
            left: vec![
                Span::styled(marker, style(theme, theme.accent)),
                Span::styled(
                    format!("[{}] ", hit.role_label),
                    style(theme, theme.border_accent),
                ),
                Span::styled(
                    hit.preview.clone(),
                    Style::default().fg(row_color(theme, is_sel)),
                ),
            ],
            right: Some(Span::styled(
                format!("#{}", hit.entry_index + 1),
                style(theme, theme.muted),
            )),
            is_selected: is_sel,
        });
    }
    if body.is_empty() {
        body.push(Row::text(
            "No matching transcript entries.",
            style(theme, theme.muted),
        ));
    }
    let match_label = search.match_counter_label();
    let count = if match_label.is_empty() {
        format!("{}/{}", visible.len(), search.total())
    } else {
        format!("{match_label} · {}/{}", visible.len(), search.total())
    };
    PanelContent {
        title: "Search Transcript (Alt+/)",
        count,
        filter: search.filter(),
        body,
        selected: selected..selected + 1,
        entry_rows: 1,
        details: Vec::new(),
        hints: "↑/↓ choose · ctrl+g/n next · ctrl+p prev · enter jump · esc restore",
    }
}
