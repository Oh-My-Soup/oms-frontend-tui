//! ASCII / Unicode box-and-arrow fallback renderer for ` ```mermaid ` diagram fences.

use std::collections::BTreeMap;

use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

use crate::{
    text_layout::{clip_to_cols, display_width},
    theme::{OmsTheme, SymbolPreset},
};

#[derive(Debug, Clone, PartialEq, Eq)]
struct FlowEdge {
    from_id: String,
    to_id: String,
    label: Option<String>,
}

/// Render a ` ```mermaid ` diagram block into clean ASCII/Unicode box-and-arrow art fitted to `width`.
pub(super) fn render_mermaid_diagram(
    theme: &OmsTheme,
    source_lines: &[String],
    inset: &str,
    width: usize,
) -> Vec<Line<'static>> {
    let sym = theme.symbols();
    let box_g = sym.box_round;
    let is_ascii = theme.symbol_preset == SymbolPreset::Ascii;
    let term_bg = theme.terminal_bg.to_ratatui();
    let border_style = Style::default()
        .fg(theme.md_code_block_border.to_ratatui())
        .bg(term_bg);
    let node_style = Style::default()
        .fg(theme.text.to_ratatui())
        .bg(term_bg)
        .add_modifier(Modifier::BOLD);
    let arrow_style = Style::default().fg(theme.accent.to_ratatui()).bg(term_bg);
    let label_style = Style::default().fg(theme.muted.to_ratatui()).bg(term_bg);

    let header = source_lines
        .first()
        .map_or("", String::as_str)
        .trim()
        .to_ascii_lowercase();
    let available = width.saturating_sub(inset.len()).max(8);

    // 1. Sequence diagram (`A->>B: msg` / `A->B: msg`)
    if header.starts_with("sequencediagram") {
        let mut out = vec![Line::from(Span::styled(
            format!(
                "{inset}{}{} mermaid sequence",
                box_g.top_left, box_g.horizontal
            ),
            border_style,
        ))];
        for raw in source_lines.iter().skip(1) {
            let trimmed = raw.trim();
            if trimmed.is_empty() || trimmed.starts_with("%%") {
                continue;
            }
            if let Some((left_side, msg)) = trimmed.split_once(':') {
                let arrow_token = if left_side.contains("-->>") {
                    "-->>"
                } else if left_side.contains("->>") {
                    "->>"
                } else if left_side.contains("-->") {
                    "-->"
                } else if left_side.contains("->") {
                    "->"
                } else {
                    ""
                };
                if !arrow_token.is_empty() {
                    if let Some((from, to)) = left_side.split_once(arrow_token) {
                        let arrow = if is_ascii { "-->" } else { "──▶" };
                        let row =
                            format!("[{}] {arrow} [{}] : {}", from.trim(), to.trim(), msg.trim());
                        out.push(Line::from(vec![
                            Span::styled(format!("{inset}  "), border_style),
                            Span::styled(clip_to_cols(&row, available), arrow_style),
                        ]));
                        continue;
                    }
                }
            }
            out.push(Line::from(Span::styled(
                format!("{inset}  {}", clip_to_cols(trimmed, available)),
                label_style,
            )));
        }
        return out;
    }

    // 2. Flowchart / Graph (`graph TD|LR`, `flowchart TD|LR`)
    let (nodes, edges) = parse_flowchart(source_lines);
    if !edges.is_empty() {
        let prefer_lr = header.contains(" lr") || header.contains(" rl");
        if prefer_lr {
            if let Some(lr_lines) = try_render_lr_chain(
                &nodes,
                &edges,
                inset,
                available,
                box_g,
                is_ascii,
                border_style,
                node_style,
                arrow_style,
            ) {
                return lr_lines;
            }
        }
        return render_td_boxes(
            &nodes,
            &edges,
            inset,
            available,
            box_g,
            is_ascii,
            border_style,
            node_style,
            arrow_style,
            label_style,
        );
    }

    // 3. Generic clean ASCII-boxed Mermaid fallback
    let inner = available.saturating_sub(4).max(1);
    let mut out = vec![Line::from(Span::styled(
        format!(
            "{inset}{}{} mermaid {}",
            box_g.top_left,
            box_g.horizontal,
            box_g.horizontal.repeat(inner.saturating_sub(9))
        ),
        border_style,
    ))];
    for line in source_lines {
        let clipped = clip_to_cols(line, inner);
        out.push(Line::from(vec![
            Span::styled(format!("{inset}{} ", box_g.vertical), border_style),
            Span::styled(clipped, label_style),
        ]));
    }
    out.push(Line::from(Span::styled(
        format!(
            "{inset}{}{}",
            box_g.bottom_left,
            box_g.horizontal.repeat(inner.min(20))
        ),
        border_style,
    )));
    out
}

fn parse_flowchart(lines: &[String]) -> (BTreeMap<String, String>, Vec<FlowEdge>) {
    let mut nodes: BTreeMap<String, String> = BTreeMap::new();
    let mut edges: Vec<FlowEdge> = Vec::new();

    for raw in lines {
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed.starts_with("%%")
            || trimmed.to_ascii_lowercase().starts_with("graph ")
            || trimmed.to_ascii_lowercase().starts_with("flowchart ")
        {
            continue;
        }
        parse_flow_line(trimmed, &mut nodes, &mut edges);
    }
    (nodes, edges)
}

/// Add what one line declares: a node with its label, or a chain such as `A --> B --> C`.
fn parse_flow_line(line: &str, nodes: &mut BTreeMap<String, String>, edges: &mut Vec<FlowEdge>) {
    let (first, mut rest) = split_at_connector(line);
    let (mut from_id, first_label) = parse_node_spec(first);
    if rest.is_some() || first_label.is_some() {
        add_node(nodes, &from_id, first_label);
    }
    while let Some(after) = rest {
        let (edge_label, target) = parse_edge_label(after.trim());
        let (spec, next) = split_at_connector(target);
        rest = next;
        let (to_id, to_label) = parse_node_spec(spec);
        add_node(nodes, &to_id, to_label);
        if !from_id.is_empty() && !to_id.is_empty() {
            edges.push(FlowEdge {
                from_id,
                to_id: to_id.clone(),
                label: edge_label,
            });
        }
        from_id = to_id;
    }
}

/// The text in front of the first connector, and the text behind it if there is one.
fn split_at_connector(text: &str) -> (&str, Option<&str>) {
    ["-->", "-.->", "==>", "---"]
        .into_iter()
        .filter_map(|connector| text.split_once(connector))
        .min_by_key(|(before, _)| before.len())
        .map_or((text, None), |(before, after)| (before, Some(after)))
}

/// A node without a label shows its ID, until a label is found.
fn add_node(nodes: &mut BTreeMap<String, String>, id: &str, label: Option<String>) {
    if id.is_empty() {
        return;
    }
    if let Some(label) = label {
        nodes.insert(id.to_owned(), label);
    } else {
        nodes.entry(id.to_owned()).or_insert_with(|| id.to_owned());
    }
}

fn parse_edge_label(rest: &str) -> (Option<String>, &str) {
    if let Some(after_bar) = rest.strip_prefix('|') {
        if let Some((lbl, tail)) = after_bar.split_once('|') {
            return (Some(lbl.trim().to_owned()), tail);
        }
    }
    (None, rest)
}

fn parse_node_spec(spec: &str) -> (String, Option<String>) {
    let clean = spec.trim().trim_end_matches(';');
    for (open, close) in [('[', ']'), ('(', ')'), ('{', '}')] {
        if let Some(open_pos) = clean.find(open) {
            if let Some(close_pos) = clean.rfind(close) {
                if close_pos > open_pos {
                    let id = clean.get(..open_pos).unwrap_or("").trim().to_owned();
                    let inner = clean
                        .get(open_pos + 1..close_pos)
                        .unwrap_or("")
                        .trim()
                        .trim_matches('"')
                        .to_owned();
                    return (id, (!inner.is_empty()).then_some(inner));
                }
            }
        }
    }
    (clean.to_owned(), None)
}

#[expect(
    clippy::too_many_arguments,
    reason = "internal helper taking theme styles and box glyphs"
)]
fn try_render_lr_chain(
    nodes: &BTreeMap<String, String>,
    edges: &[FlowEdge],
    inset: &str,
    available: usize,
    box_g: crate::theme::BoxGlyphs,
    is_ascii: bool,
    border_style: Style,
    node_style: Style,
    arrow_style: Style,
) -> Option<Vec<Line<'static>>> {
    // Only use horizontal LR layout for a simple chain without edge labels that fits in `available`.
    if edges.iter().any(|edge| edge.label.is_some()) {
        return None;
    }
    let mut chain = Vec::new();
    let first = edges.first()?;
    chain.push(first.from_id.as_str());
    for edge in edges {
        if chain.last().copied() != Some(edge.from_id.as_str()) {
            return None;
        }
        chain.push(edge.to_id.as_str());
    }
    let labels: Vec<&str> = chain
        .iter()
        .map(|id| nodes.get(*id).map_or(*id, String::as_str))
        .collect();
    let arrow = if is_ascii { " --> " } else { " ──▶ " };
    let arrow_w = display_width(arrow);
    let total_w: usize = labels
        .iter()
        .map(|lbl| display_width(lbl) + 4)
        .sum::<usize>()
        + arrow_w.saturating_mul(labels.len().saturating_sub(1));
    if total_w > available {
        return None;
    }

    let mut top = vec![Span::raw(inset.to_owned())];
    let mut mid = vec![Span::raw(inset.to_owned())];
    let mut bot = vec![Span::raw(inset.to_owned())];
    let spacer = " ".repeat(arrow_w);
    for (idx, lbl) in labels.iter().enumerate() {
        let box_inner = display_width(lbl) + 2;
        if idx > 0 {
            top.push(Span::styled(spacer.clone(), border_style));
            mid.push(Span::styled(arrow.to_owned(), arrow_style));
            bot.push(Span::styled(spacer.clone(), border_style));
        }
        top.push(Span::styled(
            format!(
                "{}{}{}",
                box_g.top_left,
                box_g.horizontal.repeat(box_inner),
                box_g.top_right
            ),
            border_style,
        ));
        mid.push(Span::styled(format!("{} ", box_g.vertical), border_style));
        mid.push(Span::styled((*lbl).to_owned(), node_style));
        mid.push(Span::styled(format!(" {}", box_g.vertical), border_style));
        bot.push(Span::styled(
            format!(
                "{}{}{}",
                box_g.bottom_left,
                box_g.horizontal.repeat(box_inner),
                box_g.bottom_right
            ),
            border_style,
        ));
    }
    Some(vec![Line::from(top), Line::from(mid), Line::from(bot)])
}

#[expect(
    clippy::too_many_arguments,
    reason = "internal helper taking theme styles and box glyphs"
)]
fn render_td_boxes(
    nodes: &BTreeMap<String, String>,
    edges: &[FlowEdge],
    inset: &str,
    available: usize,
    box_g: crate::theme::BoxGlyphs,
    is_ascii: bool,
    border_style: Style,
    node_style: Style,
    arrow_style: Style,
    label_style: Style,
) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    let max_label = available.saturating_sub(6).max(4);
    let draw_box = |text: &str, out: &mut Vec<Line<'static>>| {
        let clipped = clip_to_cols(text, max_label);
        let box_inner = display_width(&clipped) + 2;
        out.push(Line::from(Span::styled(
            format!(
                "{inset}{}{}{}",
                box_g.top_left,
                box_g.horizontal.repeat(box_inner),
                box_g.top_right
            ),
            border_style,
        )));
        out.push(Line::from(vec![
            Span::styled(format!("{inset}{} ", box_g.vertical), border_style),
            Span::styled(clipped, node_style),
            Span::styled(format!(" {}", box_g.vertical), border_style),
        ]));
        out.push(Line::from(Span::styled(
            format!(
                "{inset}{}{}{}",
                box_g.bottom_left,
                box_g.horizontal.repeat(box_inner),
                box_g.bottom_right
            ),
            border_style,
        )));
    };

    let down_arrow = if is_ascii { "v" } else { "▼" };
    let stem = if is_ascii { "|" } else { "│" };
    let mut last_drawn: Option<&str> = None;

    for edge in edges {
        let from_lbl = nodes
            .get(&edge.from_id)
            .map_or(edge.from_id.as_str(), String::as_str);
        let to_lbl = nodes
            .get(&edge.to_id)
            .map_or(edge.to_id.as_str(), String::as_str);
        if last_drawn != Some(edge.from_id.as_str()) {
            draw_box(from_lbl, &mut out);
        }
        if let Some(edge_lbl) = &edge.label {
            out.push(Line::from(vec![
                Span::styled(format!("{inset}   {stem} "), arrow_style),
                Span::styled(clip_to_cols(edge_lbl, max_label), label_style),
            ]));
        }
        out.push(Line::from(Span::styled(
            format!("{inset}   {down_arrow}"),
            arrow_style,
        )));
        draw_box(to_lbl, &mut out);
        last_drawn = Some(edge.to_id.as_str());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_flowchart_lr_and_td_into_box_arrows() {
        let theme = OmsTheme::dark();
        let lr = vec![
            "flowchart LR".to_owned(),
            "A[Client] --> B[Kernel]".to_owned(),
            "B --> C[Tool]".to_owned(),
        ];
        let rendered_lr = render_mermaid_diagram(&theme, &lr, "  ", 80);
        let text_lr: String = rendered_lr
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text_lr.contains("Client"), "{text_lr}");
        assert!(text_lr.contains("──▶"), "{text_lr}");
        assert!(text_lr.contains("Tool"), "{text_lr}");
    }

    #[test]
    fn a_flowchart_keeps_all_nodes_of_a_chain_and_their_labels() {
        for source in [
            "flowchart LR\nA[Client] --> B[Kernel] -.-> C[Tool]",
            "flowchart LR\nA[Client]\nB[Kernel]\nA --> B --> C\nC[Tool]",
        ] {
            let lines: Vec<String> = source.lines().map(str::to_owned).collect();
            let rendered = render_mermaid_diagram(&OmsTheme::dark(), &lines, "  ", 80);
            assert_eq!(rendered.len(), 3, "{rendered:?}");
            assert_eq!(
                rendered[1].to_string().trim(),
                "│ Client │ ──▶ │ Kernel │ ──▶ │ Tool │"
            );
        }
    }
}
