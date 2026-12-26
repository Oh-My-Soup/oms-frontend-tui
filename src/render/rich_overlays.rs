//! Renderers for rich overlays: binding-aware `/hotkeys`, `/context` token breakdown +
//! subagent tree, visual branch graph (`Alt+B`), `/btw` side-panel, `/copy [code|cmd|link]`,
//! `/open` link browser, and the 6-scene interactive setup wizard.

use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

use super::{
    panel::{PanelContent, PanelRows, Row, inner_cols, row_color, style},
    session_picker::format_age,
};
use crate::{
    app::TuiAppState,
    keybindings::KeyActionId,
    overlay::{
        BranchGraphOverlay, BtwPanelOverlay, BtwStatus, ContextOverlay, ContextOverlayTab,
        CopyExtractorOverlay, HotkeysOverlay, LinkBrowserOverlay, SetupWizardScene,
        SetupWizardState,
    },
    status_bar::format_context_window,
    text_layout::{clip_to_cols, display_width, wrap_soft_words},
    theme::{OmsTheme, SymbolPreset},
    tsp::sanitize_single_line,
};

pub(super) fn render_hotkeys_overlay<'state>(
    theme: &OmsTheme,
    hotkeys: &'state HotkeysOverlay,
    width: usize,
) -> PanelContent<'state> {
    let visible = hotkeys.visible();
    let selected = hotkeys.selected_index();
    let cols = inner_cols(width);
    // On narrow terminals (e.g. 80 columns), omit redundant action IDs and right-side scope tags
    // so full descriptions remain readable instead of truncating after ~11 characters.
    let show_action_ids = cols >= 96;
    let mut body = Vec::with_capacity(visible.len().max(1));

    for (idx, row) in visible.iter().enumerate() {
        let is_sel = idx == selected;
        let marker = if is_sel {
            format!("{} ", theme.symbols().nav_cursor)
        } else {
            "  ".to_owned()
        };
        let key_style = style(
            theme,
            if row.has_conflict {
                theme.error
            } else if row.is_overridden {
                theme.success
            } else {
                theme.border_accent
            },
        );
        let mut left = Vec::with_capacity(6);
        left.push(Span::styled(marker, style(theme, theme.accent)));
        if show_action_ids {
            let action_label = row.action.map_or("(built-in)", KeyActionId::as_str);
            left.push(Span::styled(
                format!("{action_label:<26} "),
                Style::default()
                    .fg(row_color(theme, is_sel))
                    .add_modifier(Modifier::BOLD),
            ));
        }
        let clean_keys = sanitize_single_line(&row.keys_label);
        let key_col_width = if show_action_ids { 18 } else { 20 };
        left.push(Span::styled(
            format!("{clean_keys:<key_col_width$} "),
            if show_action_ids {
                key_style
            } else {
                key_style.add_modifier(Modifier::BOLD)
            },
        ));
        left.push(Span::styled(
            row.description,
            Style::default().fg(if show_action_ids {
                theme.muted.to_ratatui()
            } else {
                row_color(theme, is_sel)
            }),
        ));
        if row.is_overridden {
            left.push(Span::styled(" [custom]", style(theme, theme.success)));
        }
        if row.has_conflict {
            left.push(Span::styled(" [CONFLICT]", style(theme, theme.error)));
        }
        body.push(Row {
            left,
            right: show_action_ids.then(|| Span::styled(row.scope_label, style(theme, theme.dim))),
            is_selected: is_sel,
        });
    }
    if body.is_empty() {
        body.push(Row::text(
            "No keybindings match the filter.",
            style(theme, theme.muted),
        ));
    }

    let mut details = Vec::new();
    let conflicts = hotkeys.conflicts();
    if let Some(first) = conflicts.first() {
        let names = first
            .actions
            .iter()
            .map(|action| action.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        details.push(Row::text(
            format!(
                "Conflict ({} total): {} bound to {names}",
                conflicts.len(),
                sanitize_single_line(&first.chord.display_label())
            ),
            style(theme, theme.error).add_modifier(Modifier::BOLD),
        ));
    }

    let count = if conflicts.is_empty() {
        format!("{}/{}", visible.len(), hotkeys.total())
    } else {
        format!(
            "{}/{} · {} conflicts",
            visible.len(),
            hotkeys.total(),
            conflicts.len()
        )
    };
    PanelContent {
        title: "Keybindings (/hotkeys)",
        count,
        filter: hotkeys.filter(),
        body,
        selected: selected..selected + 1,
        entry_rows: 1,
        details,
        hints: "↑/↓ browse · type to filter · esc close",
    }
}

pub(super) fn render_context_overlay<'state>(
    theme: &OmsTheme,
    ctx: &'state ContextOverlay,
    width: usize,
) -> PanelContent<'state> {
    let selected = ctx.selected_index();
    let mut body = Vec::new();
    let is_ascii = theme.symbol_preset == SymbolPreset::Ascii;

    // Occupancy meter bar at top of body
    let pct = ctx.occupancy_percent();
    let bar_cols = inner_cols(width).saturating_sub(24).clamp(10, 40);
    let filled = (usize::from(pct) * bar_cols) / 100;
    let empty = bar_cols.saturating_sub(filled);
    let (fill_ch, empty_ch) = if is_ascii { ("#", "-") } else { ("█", "░") };
    body.push(Row {
        left: vec![
            Span::styled("  Context ", style(theme, theme.muted)),
            Span::styled(fill_ch.repeat(filled), style(theme, theme.accent)),
            Span::styled(empty_ch.repeat(empty), style(theme, theme.dim)),
            Span::styled(
                format!(
                    " {pct}% ({}/{})",
                    format_context_window(ctx.used_tokens()),
                    format_context_window(ctx.window_tokens())
                ),
                style(theme, theme.text),
            ),
        ],
        right: None,
        is_selected: false,
    });

    let mut selected_range = 1..2;
    if let Some(cat) = ctx.drilled_category() {
        body.push(Row::text(
            format!("  Category: {} ({} tokens)", cat.label, cat.tokens),
            style(theme, theme.accent).add_modifier(Modifier::BOLD),
        ));
        for (idx, preview) in cat.previews.iter().enumerate() {
            let is_sel = idx == selected;
            let row_pos = body.len();
            let marker = if is_sel {
                format!("{} ", theme.symbols().nav_cursor)
            } else {
                "  ".to_owned()
            };
            body.push(Row {
                left: vec![
                    Span::styled(marker, style(theme, theme.accent)),
                    Span::styled(
                        preview.clone(),
                        Style::default().fg(row_color(theme, is_sel)),
                    ),
                ],
                right: None,
                is_selected: is_sel,
            });
            if is_sel {
                selected_range = row_pos..row_pos + 1;
            }
        }
    } else if ctx.active_tab() == ContextOverlayTab::Breakdown {
        let categories = ctx.visible_categories();
        for (idx, cat) in categories.iter().enumerate() {
            let is_sel = idx == selected;
            let row_pos = body.len();
            let marker = if is_sel {
                format!("{} ", theme.symbols().nav_cursor)
            } else {
                "  ".to_owned()
            };
            let share = if ctx.window_tokens() > 0 {
                cat.tokens.saturating_mul(100) / ctx.window_tokens()
            } else {
                0
            };
            body.push(Row {
                left: vec![
                    Span::styled(marker, style(theme, theme.accent)),
                    Span::styled(
                        format!("{:<22} ", cat.label),
                        Style::default().fg(row_color(theme, is_sel)),
                    ),
                    Span::styled(
                        format!("{} entries", cat.entry_count),
                        style(theme, theme.dim),
                    ),
                ],
                right: Some(Span::styled(
                    format!("{} ({share}%)", format_context_window(cat.tokens)),
                    style(theme, theme.muted),
                )),
                is_selected: is_sel,
            });
            if is_sel {
                selected_range = row_pos..row_pos + 1;
            }
        }
    } else {
        let subagents = ctx.visible_subagents();
        for (idx, node) in subagents.iter().enumerate() {
            let is_sel = idx == selected;
            let row_pos = body.len();
            let marker = if is_sel {
                format!("{} ", theme.symbols().nav_cursor)
            } else {
                "  ".to_owned()
            };
            let indent = "  ".repeat(node.depth);
            let branch = if node.depth == 0 {
                ""
            } else if is_ascii {
                "|- "
            } else {
                "├─ "
            };
            body.push(Row {
                left: vec![
                    Span::styled(marker, style(theme, theme.accent)),
                    Span::styled(format!("{indent}{branch}"), style(theme, theme.dim)),
                    Span::styled(
                        format!("{} ({}) ", node.role, node.model),
                        Style::default().fg(row_color(theme, is_sel)),
                    ),
                    Span::styled(
                        format!("[{}]", node.status),
                        style(theme, theme.border_accent),
                    ),
                ],
                right: Some(Span::styled(
                    format!(
                        "{}/{}",
                        format_context_window(node.tokens_used),
                        format_context_window(node.context_window)
                    ),
                    style(theme, theme.muted),
                )),
                is_selected: is_sel,
            });
            if is_sel {
                selected_range = row_pos..row_pos + 1;
            }
        }
        if subagents.is_empty() {
            body.push(Row::text(
                "No subagents active in this session.",
                style(theme, theme.muted),
            ));
        }
    }

    PanelContent {
        title: "Context Inspector (/context)",
        count: format!("{} · {pct}%", ctx.active_tab().label()),
        filter: ctx.filter(),
        body,
        selected: selected_range,
        entry_rows: 1,
        details: Vec::new(),
        hints: "tab breakdown/subagents · ↑/↓ select · enter inspect · esc back/close",
    }
}

pub(super) fn render_branch_graph_overlay<'state>(
    theme: &OmsTheme,
    state: &'state TuiAppState,
    graph: &'state BranchGraphOverlay,
) -> PanelContent<'state> {
    let visible = graph.visible();
    let selected = graph.selected_index();
    let is_ascii = theme.symbol_preset == SymbolPreset::Ascii;
    let mut body = Vec::with_capacity(visible.len().max(1));

    for (idx, row) in visible.iter().enumerate() {
        let is_sel = idx == selected;
        let marker = if is_sel {
            format!("{} ", theme.symbols().nav_cursor)
        } else {
            "  ".to_owned()
        };
        let rail = if is_ascii {
            &row.ascii_rail
        } else {
            &row.unicode_rail
        };
        let mut left = vec![
            Span::styled(marker, style(theme, theme.accent)),
            Span::styled(
                rail.clone(),
                style(
                    theme,
                    if row.node.is_current {
                        theme.success
                    } else {
                        theme.border_accent
                    },
                ),
            ),
            Span::styled(
                format!(" {} ", row.node.label),
                Style::default()
                    .fg(row_color(theme, is_sel))
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(row.node.tip_summary.clone(), style(theme, theme.muted)),
        ];
        if row.node.is_current {
            left.push(Span::styled(" · active", style(theme, theme.success)));
        }
        let age = format_age(state.chrome.now_ms.saturating_sub(row.node.timestamp_ms));
        body.push(Row {
            left,
            right: Some(Span::styled(
                format!(
                    "b{} · {} msgs · {age}",
                    row.node.branch_id.as_u64(),
                    row.node.entry_count
                ),
                style(theme, theme.dim),
            )),
            is_selected: is_sel,
        });
    }
    if body.is_empty() {
        body.push(Row::text(
            "No branches match the filter.",
            style(theme, theme.muted),
        ));
    }

    PanelContent {
        title: "Branch Graph (Alt+B)",
        count: format!("{}/{}", visible.len(), graph.total()),
        filter: graph.filter(),
        body,
        selected: selected..selected + 1,
        entry_rows: 1,
        details: Vec::new(),
        hints: "↑/↓ choose branch · enter switch · type to filter · esc close",
    }
}

pub(super) fn render_copy_extractor_overlay<'state>(
    theme: &OmsTheme,
    extractor: &'state CopyExtractorOverlay,
) -> PanelContent<'state> {
    let visible = extractor.visible();
    let selected = extractor.selected_index();
    let mut body = Vec::with_capacity(visible.len().max(1));

    for (idx, item) in visible.iter().enumerate() {
        let is_sel = idx == selected;
        let marker = if is_sel {
            format!("{} ", theme.symbols().nav_cursor)
        } else {
            "  ".to_owned()
        };
        let lang = item
            .language
            .as_deref()
            .map(sanitize_single_line)
            .filter(|language| !language.is_empty())
            .map_or_else(String::new, |language| format!(":{language}"));
        body.push(Row {
            left: vec![
                Span::styled(marker, style(theme, theme.accent)),
                Span::styled(
                    format!("[{}{lang}] ", item.kind.label()),
                    style(theme, theme.border_accent),
                ),
                Span::styled(
                    item.label.clone(),
                    Style::default().fg(row_color(theme, is_sel)),
                ),
            ],
            right: Some(Span::styled(
                format!("{} lines", item.content.lines().count().max(1)),
                style(theme, theme.dim),
            )),
            is_selected: is_sel,
        });
    }
    if body.is_empty() {
        body.push(Row::text(
            "No copyable blocks match the active filter.",
            style(theme, theme.muted),
        ));
    }

    PanelContent {
        title: "Copy Extractor (/copy)",
        count: format!(
            "{} · {}/{}",
            extractor.kind_filter().label(),
            visible.len(),
            extractor.total()
        ),
        filter: extractor.filter(),
        body,
        selected: selected..selected + 1,
        entry_rows: 1,
        details: Vec::new(),
        hints: "↑/↓ pick · tab all/code/cmd/link · enter copy · esc close",
    }
}

pub(super) fn render_link_browser_overlay<'state>(
    theme: &OmsTheme,
    browser: &'state LinkBrowserOverlay,
) -> PanelContent<'state> {
    let visible = browser.visible();
    let selected = browser.selected_index();
    let mut body = Vec::with_capacity(visible.len().max(1));

    for (idx, link) in visible.iter().enumerate() {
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
                    format!("[{}] ", link.tag),
                    style(theme, theme.accent).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    link.label.clone(),
                    Style::default().fg(row_color(theme, is_sel)),
                ),
            ],
            right: Some(Span::styled(link.url.clone(), style(theme, theme.md_link))),
            is_selected: is_sel,
        });
    }
    if body.is_empty() {
        body.push(Row::text(
            "No safe links found in this transcript.",
            style(theme, theme.muted),
        ));
    }

    PanelContent {
        title: "Link Browser (/open)",
        count: format!("{}/{}", visible.len(), browser.total()),
        filter: browser.filter(),
        body,
        selected: selected..selected + 1,
        entry_rows: 1,
        details: Vec::new(),
        hints: "↑/↓ choose · enter show address · type tag/filter · esc close",
    }
}

pub(super) fn render_btw_panel_overlay(
    theme: &OmsTheme,
    btw: &BtwPanelOverlay,
    now_ms: u64,
    width: usize,
    max_height: usize,
) -> PanelRows {
    if width < 16 || max_height < 4 {
        return PanelRows {
            lines: Vec::new(),
            cursor: None,
        };
    }
    let sym = theme.symbols();
    let box_g = sym.box_round;
    let border = style(theme, theme.btw_mode);
    let inner = width.saturating_sub(4).max(1);

    let status_badge = match btw.status() {
        BtwStatus::Streaming => format!("{} streaming", sym.spinner_at(now_ms)),
        BtwStatus::Complete => {
            if btw.is_copied() {
                format!("{} copied", sym.status_success)
            } else if btw.is_injected() {
                format!("{} injected", sym.status_success)
            } else {
                format!("{} complete", sym.status_success)
            }
        }
        BtwStatus::Aborted => format!("{} cancelled", sym.status_warning),
        BtwStatus::Error => format!("{} error", sym.status_error),
    };

    let left_cap = format!("{}{}", box_g.top_left, box_g.horizontal);
    let right_cap = format!("{}{}", box_g.horizontal, box_g.top_right);
    let caps_w = display_width(&left_cap) + display_width(&right_cap);
    let avail = width.saturating_sub(caps_w);
    let badge_raw = format!(" {status_badge} ");
    let badge_text = clip_to_cols(&badge_raw, avail);
    let badge_w = display_width(&badge_text);
    let head_title = format!(" /btw {} ", btw.question());
    let head_clipped = clip_to_cols(&head_title, avail.saturating_sub(badge_w));
    let head_w = display_width(&head_clipped);
    let fill = avail.saturating_sub(head_w + badge_w);
    let mut lines = vec![Line::from(vec![
        Span::styled(left_cap, border),
        Span::styled(
            head_clipped,
            style(theme, theme.btw_mode).add_modifier(Modifier::BOLD),
        ),
        Span::styled(box_g.horizontal.repeat(fill), border),
        Span::styled(badge_text, style(theme, theme.muted)),
        Span::styled(right_cap, border),
    ])];

    let body_budget = max_height.saturating_sub(3).max(1);
    let mut body_rows = Vec::new();
    if let Some(err) = btw.error() {
        for wrapped in wrap_soft_words(err, inner, inner) {
            body_rows.push((wrapped, style(theme, theme.error)));
        }
    } else if btw.answer().trim().is_empty() {
        body_rows.push((
            if btw.status() == BtwStatus::Streaming {
                "Waiting for side answer…".to_owned()
            } else {
                "No side answer text yet.".to_owned()
            },
            style(theme, theme.dim),
        ));
    } else {
        for raw_line in btw.answer().lines() {
            for wrapped in wrap_soft_words(raw_line, inner, inner) {
                body_rows.push((wrapped, style(theme, theme.text)));
            }
        }
    }

    let max_scroll = body_rows.len().saturating_sub(body_budget);
    let skip = btw.scroll().min(max_scroll);
    for (text, row_style) in body_rows.into_iter().skip(skip).take(body_budget) {
        let clipped = clip_to_cols(&text, inner);
        let pad = " ".repeat(inner.saturating_sub(display_width(&clipped)));
        lines.push(Line::from(vec![
            Span::styled(format!("{} ", box_g.vertical), border),
            Span::styled(format!("{clipped}{pad}"), row_style),
            Span::styled(format!(" {}", box_g.vertical), border),
        ]));
    }

    let hints = clip_to_cols(
        "c copy · i/alt+i inject steer · b branch to chat · ↑/↓ scroll · esc close",
        inner,
    );
    let pad = " ".repeat(inner.saturating_sub(display_width(&hints)));
    lines.push(Line::from(vec![
        Span::styled(format!("{} ", box_g.vertical), border),
        Span::styled(format!("{hints}{pad}"), style(theme, theme.dim)),
        Span::styled(format!(" {}", box_g.vertical), border),
    ]));
    lines.push(Line::from(Span::styled(
        format!(
            "{}{}{}",
            box_g.bottom_left,
            box_g.horizontal.repeat(width.saturating_sub(2)),
            box_g.bottom_right
        ),
        border,
    )));
    PanelRows {
        lines,
        cursor: None,
    }
}

pub(super) fn render_setup_wizard_overlay(
    theme: &OmsTheme,
    wizard: &SetupWizardState,
    width: usize,
    max_height: usize,
) -> PanelRows {
    if width < 20 || max_height < 6 {
        return PanelRows {
            lines: Vec::new(),
            cursor: None,
        };
    }
    let sym = theme.symbols();
    let box_g = sym.box_round;
    let border = style(theme, theme.border_accent);
    let inner = width.saturating_sub(4).max(1);

    let title = format!(
        " Setup Wizard ({}/{}) · {} ",
        wizard.scene_index() + 1,
        wizard.total_scenes(),
        wizard.scene().title()
    );
    let left_cap = format!("{}{}", box_g.top_left, box_g.horizontal);
    let caps_w = display_width(&left_cap) + display_width(box_g.top_right);
    let avail = width.saturating_sub(caps_w);
    let clipped_title = clip_to_cols(&title, avail);
    let top_fill = avail.saturating_sub(display_width(&clipped_title));
    let mut lines = vec![Line::from(vec![
        Span::styled(left_cap, border),
        Span::styled(
            clipped_title,
            style(theme, theme.accent).add_modifier(Modifier::BOLD),
        ),
        Span::styled(box_g.horizontal.repeat(top_fill), border),
        Span::styled(box_g.top_right, border),
    ])];

    // Step indicator strip across all 6 scenes
    let steps: String = SetupWizardScene::ALL
        .iter()
        .map(|&scene| {
            let num = scene.index() + 1;
            if scene == wizard.scene() {
                format!("[{num}.{}]", scene.step_label())
            } else if scene.index() < wizard.scene_index() {
                format!("{num}.{}✓", scene.step_label())
            } else {
                format!("{num}.{}", scene.step_label())
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    let step_line = clip_to_cols(&steps, inner);
    let step_pad = " ".repeat(inner.saturating_sub(display_width(&step_line)));
    lines.push(Line::from(vec![
        Span::styled(format!("{} ", box_g.vertical), border),
        Span::styled(format!("{step_line}{step_pad}"), style(theme, theme.muted)),
        Span::styled(format!(" {}", box_g.vertical), border),
    ]));

    let rows = wizard.scene_rows();
    let body_budget = max_height.saturating_sub(4).max(1);
    for (idx, (label, value)) in rows.into_iter().take(body_budget).enumerate() {
        let is_sel = idx == wizard.focused_row();
        let marker = if is_sel { sym.nav_cursor } else { " " };
        let row_text = clip_to_cols(&format!("{marker} {label:<18} {value}"), inner);
        let pad = " ".repeat(inner.saturating_sub(display_width(&row_text)));
        let bg = if is_sel {
            theme.selected_bg.to_ratatui()
        } else {
            theme.terminal_bg.to_ratatui()
        };
        let fg = row_color(theme, is_sel);
        lines.push(Line::from(vec![
            Span::styled(format!("{} ", box_g.vertical), border),
            Span::styled(format!("{row_text}{pad}"), Style::default().fg(fg).bg(bg)),
            Span::styled(format!(" {}", box_g.vertical), border),
        ]));
    }

    let hint_text = if wizard.can_finish() {
        "enter apply & finish · ←/backspace back · esc cancel"
    } else {
        "↑/↓ focus · ←/→/space change · enter next step · backspace back · esc cancel"
    };
    let clipped_hint = clip_to_cols(hint_text, inner);
    let hint_pad = " ".repeat(inner.saturating_sub(display_width(&clipped_hint)));
    lines.push(Line::from(vec![
        Span::styled(format!("{} ", box_g.vertical), border),
        Span::styled(format!("{clipped_hint}{hint_pad}"), style(theme, theme.dim)),
        Span::styled(format!(" {}", box_g.vertical), border),
    ]));
    lines.push(Line::from(Span::styled(
        format!(
            "{}{}{}",
            box_g.bottom_left,
            box_g.horizontal.repeat(width.saturating_sub(2)),
            box_g.bottom_right
        ),
        border,
    )));
    PanelRows {
        lines,
        cursor: None,
    }
}
