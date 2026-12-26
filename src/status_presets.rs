//! Customizable [`StatusBarPreset`] and composable [`StatusSegmentRegistry`] covering
//! git branch/dirty, model/effort, token/cost, context %, service tier, daemon/mesh status,
//! Vim mode, and active subagent/job counters.

use ratatui::{
    style::{Modifier, Style},
    text::Span,
};
use serde::{Deserialize, Serialize};
use unicode_width::UnicodeWidthStr;

use crate::{
    status_bar::{
        RenderedStatus, StatusAttachment, StatusBarInput, format_context_window,
        format_workspace_cwd, render_context_gauge_spans, render_top_rule_chip,
    },
    text_layout::{clip_to_cols, display_width},
    theme::OmsTheme,
    tsp::sanitize_single_line,
};

/// Built-in status bar layout preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum StatusBarPreset {
    /// Standard `oh-my-soup` powerline layout (Brand, Approval, Model/Effort, CWD, Git + Gauge).
    #[default]
    Default,
    /// Tight single-line layout showing Brand, Approval, Model/Effort, and Context %.
    Compact,
    /// Full telemetry bar adding Vim mode, Token/Cost, Context %, Service Tier, and Daemon/Mesh.
    Detailed,
    /// Distraction-free bar showing only Brand, Approval, and Model/Effort.
    Minimal,
    /// Custom user-specified ordered segment list from [`StatusSegmentRegistry`].
    Custom,
}

impl StatusBarPreset {
    pub const ALL: [Self; 5] = [
        Self::Default,
        Self::Compact,
        Self::Detailed,
        Self::Minimal,
        Self::Custom,
    ];

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "default" => Some(Self::Default),
            "compact" => Some(Self::Compact),
            "detailed" | "full" => Some(Self::Detailed),
            "minimal" => Some(Self::Minimal),
            "custom" => Some(Self::Custom),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Compact => "compact",
            Self::Detailed => "detailed",
            Self::Minimal => "minimal",
            Self::Custom => "custom",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::Default => "Standard powerline with model, workspace, git and context gauge",
            Self::Compact => "Compact model and context percentage bar",
            Self::Detailed => "Detailed telemetry with cost, tier, daemon/mesh and Vim mode",
            Self::Minimal => "Minimal brand and model indicator",
            Self::Custom => "Custom segment order from StatusSegmentRegistry",
        }
    }
}

/// Individual renderable status bar segment identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StatusSegmentId {
    Brand,
    Approval,
    VimMode,
    ModelEffort,
    Cwd,
    GitBranch,
    TokensCost,
    ContextPercent,
    ServiceTier,
    DaemonMesh,
    Subagents,
    Jobs,
    Throughput,
}

impl StatusSegmentId {
    pub const ALL: [Self; 13] = [
        Self::Brand,
        Self::Approval,
        Self::VimMode,
        Self::ModelEffort,
        Self::Cwd,
        Self::GitBranch,
        Self::TokensCost,
        Self::ContextPercent,
        Self::ServiceTier,
        Self::DaemonMesh,
        Self::Subagents,
        Self::Jobs,
        Self::Throughput,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Brand => "brand",
            Self::Approval => "approval",
            Self::VimMode => "vim-mode",
            Self::ModelEffort => "model-effort",
            Self::Cwd => "cwd",
            Self::GitBranch => "git-branch",
            Self::TokensCost => "tokens-cost",
            Self::ContextPercent => "context-percent",
            Self::ServiceTier => "service-tier",
            Self::DaemonMesh => "daemon-mesh",
            Self::Subagents => "subagents",
            Self::Jobs => "jobs",
            Self::Throughput => "throughput",
        }
    }
}

/// Additional live telemetry metadata rendered by status bar segments.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StatusSegmentMetadata {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub session_cost_usd: Option<f64>,
    pub service_tier: Option<String>,
    pub daemon_status: Option<String>,
    pub mesh_peers: usize,
    pub vim_badge: Option<String>,
    pub active_subagents: usize,
    pub active_jobs: usize,
    pub tok_per_sec: Option<f64>,
}

/// Registry defining which status bar segments appear for each [`StatusBarPreset`] and allowing
/// dynamic enable/disable/reordering for [`StatusBarPreset::Custom`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusSegmentRegistry {
    custom_segments: Vec<StatusSegmentId>,
    disabled_segments: Vec<StatusSegmentId>,
}

impl Default for StatusSegmentRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl StatusSegmentRegistry {
    /// Construct a registry with default custom segment order.
    pub fn new() -> Self {
        Self {
            custom_segments: vec![
                StatusSegmentId::Brand,
                StatusSegmentId::Approval,
                StatusSegmentId::VimMode,
                StatusSegmentId::ModelEffort,
                StatusSegmentId::Cwd,
                StatusSegmentId::GitBranch,
                StatusSegmentId::TokensCost,
                StatusSegmentId::ContextPercent,
                StatusSegmentId::ServiceTier,
                StatusSegmentId::DaemonMesh,
            ],
            disabled_segments: Vec::new(),
        }
    }

    /// Replace the ordered segment list used by [`StatusBarPreset::Custom`].
    ///
    /// **Security Note (`R16`)**: [`StatusSegmentId::Approval`] is mandatory and is automatically
    /// preserved if omitted by the caller so unattended/custom approval badges can never be hidden.
    pub fn set_custom_segments(&mut self, mut segments: Vec<StatusSegmentId>) {
        ensure_approval_segment(&mut segments);
        self.custom_segments = segments;
    }

    /// Enable a segment if previously disabled.
    pub fn enable(&mut self, segment: StatusSegmentId) {
        self.disabled_segments.retain(|&item| item != segment);
    }

    /// Disable a segment across presets (`Approval` can never be hidden for safety).
    pub fn disable(&mut self, segment: StatusSegmentId) {
        if segment == StatusSegmentId::Approval {
            return;
        }
        if !self.disabled_segments.contains(&segment) {
            self.disabled_segments.push(segment);
        }
    }

    /// Active ordered segments for `preset`, honoring disabled flags.
    pub fn segments_for_preset(&self, preset: StatusBarPreset) -> Vec<StatusSegmentId> {
        let base: Vec<StatusSegmentId> = match preset {
            StatusBarPreset::Default => vec![
                StatusSegmentId::Brand,
                StatusSegmentId::Approval,
                StatusSegmentId::VimMode,
                StatusSegmentId::ModelEffort,
                StatusSegmentId::Cwd,
                StatusSegmentId::GitBranch,
            ],
            StatusBarPreset::Compact => vec![
                StatusSegmentId::Brand,
                StatusSegmentId::Approval,
                StatusSegmentId::VimMode,
                StatusSegmentId::ModelEffort,
                StatusSegmentId::ContextPercent,
            ],
            StatusBarPreset::Detailed => vec![
                StatusSegmentId::Brand,
                StatusSegmentId::Approval,
                StatusSegmentId::VimMode,
                StatusSegmentId::ModelEffort,
                StatusSegmentId::Cwd,
                StatusSegmentId::GitBranch,
                StatusSegmentId::TokensCost,
                StatusSegmentId::ContextPercent,
                StatusSegmentId::ServiceTier,
                StatusSegmentId::DaemonMesh,
                StatusSegmentId::Subagents,
                StatusSegmentId::Jobs,
                StatusSegmentId::Throughput,
            ],
            StatusBarPreset::Minimal => vec![
                StatusSegmentId::Brand,
                StatusSegmentId::Approval,
                StatusSegmentId::ModelEffort,
            ],
            StatusBarPreset::Custom => self.custom_segments.clone(),
        };
        let mut active: Vec<StatusSegmentId> = base
            .into_iter()
            .filter(|seg| {
                *seg == StatusSegmentId::Approval || !self.disabled_segments.contains(seg)
            })
            .collect();
        ensure_approval_segment(&mut active);
        active
    }

    /// Render a single segment into styled spans and display width, returning `None` if empty/inactive.
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "display formatting of non-negative token counts and percentages"
    )]
    pub fn render_segment(
        &self,
        segment: StatusSegmentId,
        theme: &OmsTheme,
        input: &StatusBarInput<'_>,
        meta: &StatusSegmentMetadata,
    ) -> Option<(Vec<Span<'static>>, usize)> {
        let sym = theme.symbols();
        let bg = theme.status_line_bg.to_ratatui();
        let text_style = Style::default().fg(theme.text.to_ratatui()).bg(bg);

        match segment {
            StatusSegmentId::Brand => {
                if input.awaiting_approval {
                    let elapsed = format!(" {}s", input.elapsed_secs);
                    let width = 1 + display_width(&elapsed);
                    Some((
                        vec![
                            Span::styled(
                                "?".to_owned(),
                                Style::default()
                                    .fg(theme.warning.to_ratatui())
                                    .bg(bg)
                                    .add_modifier(Modifier::BOLD),
                            ),
                            Span::styled(elapsed, text_style),
                        ],
                        width,
                    ))
                } else if input.turn_running {
                    let spin = sym.spinner_at(input.now_ms);
                    let elapsed = format!(" {}s", input.elapsed_secs);
                    let width = UnicodeWidthStr::width(spin) + display_width(&elapsed);
                    Some((
                        vec![
                            Span::styled(
                                spin.to_owned(),
                                Style::default().fg(theme.accent.to_ratatui()).bg(bg),
                            ),
                            Span::styled(elapsed, text_style),
                        ],
                        width,
                    ))
                } else {
                    Some((
                        vec![Span::styled(sym.oms.to_owned(), text_style)],
                        UnicodeWidthStr::width(sym.oms),
                    ))
                }
            }
            StatusSegmentId::Approval => {
                let label = input.approval.label()?;
                let color = if input.approval.is_unattended() {
                    theme.error
                } else {
                    theme.warning
                };
                let text = format!(" {label} ");
                let width = display_width(&text);
                Some((
                    vec![Span::styled(
                        text,
                        Style::default()
                            .fg(theme.terminal_bg.to_ratatui())
                            .bg(color.to_ratatui())
                            .add_modifier(Modifier::BOLD),
                    )],
                    width,
                ))
            }
            StatusSegmentId::VimMode => {
                let badge = meta.vim_badge.as_deref().map(sanitize_single_line)?;
                if badge.is_empty() {
                    return None;
                }
                let text = format!("[{badge}]");
                let width = display_width(&text);
                Some((
                    vec![Span::styled(
                        text,
                        Style::default()
                            .fg(theme.accent.to_ratatui())
                            .bg(bg)
                            .add_modifier(Modifier::BOLD),
                    )],
                    width,
                ))
            }
            StatusSegmentId::ModelEffort => {
                let pie = sym.effort_pie(input.thinking_effort);
                let clean = sanitize_single_line(input.model_label);
                let text = format!("{pie} {}", clean.trim());
                let width = display_width(&text);
                Some((
                    vec![Span::styled(
                        text,
                        Style::default()
                            .fg(theme.status_line_model.to_ratatui())
                            .bg(bg),
                    )],
                    width,
                ))
            }
            StatusSegmentId::Cwd => {
                let (icon, short_cwd) =
                    format_workspace_cwd(input.cwd_display, input.home_dir, sym);
                let text = format!("{icon} {short_cwd}");
                let width = display_width(&text);
                Some((
                    vec![Span::styled(
                        text,
                        Style::default()
                            .fg(theme.status_line_path.to_ratatui())
                            .bg(bg),
                    )],
                    width,
                ))
            }
            StatusSegmentId::GitBranch => {
                let branch = input
                    .git_branch
                    .map(sanitize_single_line)
                    .filter(|name| !name.is_empty())?;
                let dirty_mark = if input.git_dirty { "*" } else { "" };
                let text = format!("{} {branch}{dirty_mark}", sym.git);
                let width = display_width(&text);
                let color = if input.git_dirty {
                    theme.status_line_git_dirty
                } else {
                    theme.status_line_git_clean
                };
                Some((
                    vec![Span::styled(
                        text,
                        Style::default().fg(color.to_ratatui()).bg(bg),
                    )],
                    width,
                ))
            }
            StatusSegmentId::TokensCost => {
                let total_toks = meta.input_tokens.saturating_add(meta.output_tokens);
                let valid_cost = meta
                    .session_cost_usd
                    .filter(|val| val.is_finite() && *val >= 0.0);
                if total_toks == 0 && valid_cost.is_none() {
                    return None;
                }
                let mut parts = Vec::new();
                if total_toks > 0 {
                    parts.push(format!("{} tok", format_context_window(total_toks)));
                }
                if let Some(cost) = valid_cost {
                    parts.push(format!("${cost:.4}"));
                }
                let text = parts.join(" · ");
                let width = display_width(&text);
                Some((
                    vec![Span::styled(
                        text,
                        Style::default()
                            .fg(theme.status_line_spend.to_ratatui())
                            .bg(bg),
                    )],
                    width,
                ))
            }
            StatusSegmentId::ContextPercent => {
                if input.context_window_tokens == 0 {
                    return None;
                }
                let pct = ((input.context_used_tokens as f64 / input.context_window_tokens as f64)
                    * 100.0)
                    .round() as u64;
                let win = format_context_window(input.context_window_tokens);
                let text = format!("ctx {pct}%/{win}");
                let width = display_width(&text);
                let color = if pct >= 85 {
                    theme.error
                } else if pct >= 65 {
                    theme.warning
                } else {
                    theme.status_line_context
                };
                Some((
                    vec![Span::styled(
                        text,
                        Style::default().fg(color.to_ratatui()).bg(bg),
                    )],
                    width,
                ))
            }
            StatusSegmentId::ServiceTier => {
                let tier = meta
                    .service_tier
                    .as_deref()
                    .map(sanitize_single_line)
                    .filter(|val| !val.is_empty())?;
                let text = format!("tier:{tier}");
                let width = display_width(&text);
                Some((
                    vec![Span::styled(
                        text,
                        Style::default().fg(theme.border_accent.to_ratatui()).bg(bg),
                    )],
                    width,
                ))
            }
            StatusSegmentId::DaemonMesh => {
                let daemon = meta
                    .daemon_status
                    .as_deref()
                    .map(sanitize_single_line)
                    .filter(|val| !val.is_empty());
                if daemon.is_none() && meta.mesh_peers == 0 {
                    return None;
                }
                let mut parts = Vec::new();
                if let Some(status) = daemon {
                    parts.push(format!("daemon:{status}"));
                }
                if meta.mesh_peers > 0 {
                    parts.push(format!("mesh:{}", meta.mesh_peers));
                }
                let text = parts.join(" ");
                let width = display_width(&text);
                Some((
                    vec![Span::styled(
                        text,
                        Style::default().fg(theme.success.to_ratatui()).bg(bg),
                    )],
                    width,
                ))
            }
            StatusSegmentId::Subagents => {
                if meta.active_subagents == 0 {
                    return None;
                }
                let text = format!("agents:{}", meta.active_subagents);
                let width = display_width(&text);
                Some((
                    vec![Span::styled(
                        text,
                        Style::default().fg(theme.accent.to_ratatui()).bg(bg),
                    )],
                    width,
                ))
            }
            StatusSegmentId::Jobs => {
                if meta.active_jobs == 0 {
                    return None;
                }
                let text = format!("jobs:{}", meta.active_jobs);
                let width = display_width(&text);
                Some((
                    vec![Span::styled(
                        text,
                        Style::default().fg(theme.warning.to_ratatui()).bg(bg),
                    )],
                    width,
                ))
            }
            StatusSegmentId::Throughput => {
                let rate = meta
                    .tok_per_sec
                    .filter(|val| val.is_finite() && *val >= 0.1)?;
                let text = format!("{}{rate:.1}/s", sym.throughput);
                let width = display_width(&text);
                Some((
                    vec![Span::styled(
                        text,
                        Style::default().fg(theme.muted.to_ratatui()).bg(bg),
                    )],
                    width,
                ))
            }
        }
    }
}

/// Render the status bar honoring `preset`, `registry`, and optional `meta`.
///
/// All presets (including [`StatusBarPreset::Default`]) flow through this single unified renderer
/// with explicit segment survival priority so safety badges (`Approval`), `Brand`, `VimMode`, and
/// `ModelEffort` always outlast lower-priority segments such as workspace folder (`Cwd`) and
/// `GitBranch` on narrow terminals (e.g. 60 columns).
pub fn render_status_bar_with_preset(
    theme: &OmsTheme,
    input: &StatusBarInput<'_>,
    attachment: StatusAttachment,
    max_width: usize,
    preset: StatusBarPreset,
    registry: &StatusSegmentRegistry,
    meta: &StatusSegmentMetadata,
) -> RenderedStatus {
    if max_width == 0 {
        return RenderedStatus {
            spans: Vec::new(),
            width: 0,
        };
    }
    if attachment == StatusAttachment::TopRuleChip {
        return render_top_rule_chip(theme, input, max_width);
    }

    let sym = theme.symbols();
    let bg = theme.status_line_bg.to_ratatui();
    let term_bg = theme.terminal_bg.to_ratatui();
    let pad_style = Style::default().fg(theme.text.to_ratatui()).bg(bg);
    let sep_str = format!(" {} ", sym.powerline_thin_left);
    let sep_w = UnicodeWidthStr::width(sep_str.as_str());
    let sep_style = Style::default()
        .fg(theme.status_line_sep.to_ratatui())
        .bg(bg);

    let mut pieces: Vec<(StatusSegmentId, Vec<Span<'static>>, usize)> = Vec::new();
    for seg_id in registry.segments_for_preset(preset) {
        if let Some((seg_spans, piece_width)) = registry.render_segment(seg_id, theme, input, meta)
        {
            if piece_width > 0 {
                pieces.push((seg_id, seg_spans, piece_width));
            }
        }
    }
    let approval_pos = pieces
        .iter()
        .position(|(seg_id, _, _)| *seg_id == StatusSegmentId::Approval);
    let approval_w = approval_pos.and_then(|idx| pieces.get(idx).map(|entry| entry.2));

    let mut spans = Vec::new();
    let mut used = 0usize;

    if attachment == StatusAttachment::TopBand && !sym.powerline_cap_left.is_empty() {
        let cap_w = UnicodeWidthStr::width(sym.powerline_cap_left);
        let leaves_room_for_approval = approval_w.is_none_or(|req| cap_w + req <= max_width);
        if cap_w < max_width && leaves_room_for_approval {
            spans.push(Span::styled(
                sym.powerline_cap_left.to_owned(),
                Style::default().fg(bg).bg(term_bg),
            ));
            used += cap_w;
        }
    }

    let triangle = sym.powerline_left;
    let triangle_w = UnicodeWidthStr::width(triangle);
    let has_gauge = matches!(
        attachment,
        StatusAttachment::TopBorder | StatusAttachment::TopBand | StatusAttachment::BottomFull
    );
    let min_gauge = if has_gauge && input.context_window_tokens > 0 {
        (format_context_window(input.context_window_tokens).len() + 6).min(max_width / 4)
    } else {
        0
    };
    let mut left_budget = max_width.saturating_sub(used + triangle_w + min_gauge);
    // R16 safety guarantee: an active Approval badge must never be hidden or clipped when the
    // bar itself has room for it — gauge and trailing chrome yield to the badge first.
    if let Some(req_approval_w) = approval_w {
        if left_budget < req_approval_w {
            let without_gauge = max_width.saturating_sub(used + triangle_w);
            left_budget = if without_gauge >= req_approval_w {
                without_gauge
            } else {
                max_width.saturating_sub(used)
            };
        }
    }

    let mut handled_approval_only = false;
    if let Some(appr_idx) = approval_pos {
        if let Some((_, appr_spans, req_w)) = pieces.get(appr_idx) {
            if *req_w + 2 > left_budget {
                // Only room for the Approval badge itself (clipped only if max_width < badge width).
                let avail = max_width.saturating_sub(used);
                let text: String = appr_spans.iter().map(|sp| sp.content.as_ref()).collect();
                let clipped = clip_to_cols(&text, avail);
                let clipped_w = display_width(&clipped);
                if clipped_w > 0 {
                    let badge_style = appr_spans.first().map_or(pad_style, |sp| sp.style);
                    spans.push(Span::styled(clipped, badge_style));
                    used += clipped_w;
                }
                handled_approval_only = true;
            }
        }
    }

    if !handled_approval_only && left_budget >= 4 && !pieces.is_empty() {
        let mut chosen = Vec::new();
        if let Some(appr_idx) = approval_pos {
            chosen.push(appr_idx);
        }

        // Order candidate segments by survival priority (Approval > Brand > VimMode > ModelEffort >
        // ContextPercent > Cwd > GitBranch > telemetry) while preserving preset display order in
        // `chosen`.
        let mut candidates: Vec<usize> = (0..pieces.len())
            .filter(|&idx| Some(idx) != approval_pos)
            .collect();
        candidates.sort_by_key(|&idx| {
            let prio = pieces
                .get(idx)
                .map_or(u8::MAX, |(seg_id, _, _)| segment_survival_priority(*seg_id));
            (prio, idx)
        });

        let mut model_omitted = false;
        for idx in candidates {
            let Some((seg_id, _, _)) = pieces.get(idx) else {
                continue;
            };
            let seg_id = *seg_id;
            if model_omitted && matches!(seg_id, StatusSegmentId::Cwd | StatusSegmentId::GitBranch)
            {
                continue;
            }
            let mut trial = chosen.clone();
            let insert_at = trial.partition_point(|&existing| existing < idx);
            trial.insert(insert_at, idx);
            if left_group_width(&pieces, &trial, sep_w) <= left_budget {
                chosen = trial;
                continue;
            }
            if seg_id == StatusSegmentId::ModelEffort {
                let current_w = left_group_width(&pieces, &chosen, sep_w);
                let overhead = if chosen.is_empty() { 2 } else { sep_w };
                let avail = left_budget.saturating_sub(current_w.saturating_add(overhead));
                if avail >= 6 {
                    if let Some((_, seg_spans, piece_w)) = pieces.get_mut(idx) {
                        let full: String = seg_spans.iter().map(|sp| sp.content.as_ref()).collect();
                        let truncated = clip_to_cols(&full, avail);
                        let trunc_w = display_width(&truncated);
                        if trunc_w > 0 {
                            let model_style = seg_spans.first().map_or(pad_style, |sp| sp.style);
                            *seg_spans = vec![Span::styled(truncated, model_style)];
                            *piece_w = trunc_w;
                            let insert_at = chosen.partition_point(|&existing| existing < idx);
                            chosen.insert(insert_at, idx);
                            continue;
                        }
                    }
                }
                model_omitted = true;
            }
        }

        if !chosen.is_empty() {
            let (left_spans, left_w) =
                assemble_left_group(&pieces, &chosen, pad_style, &sep_str, sep_w, sep_style);
            spans.extend(left_spans);
            used += left_w;
        }
    }

    if used > 0 && used + triangle_w <= max_width {
        spans.push(Span::styled(
            triangle.to_owned(),
            Style::default().fg(bg).bg(term_bg),
        ));
        used += triangle_w;
    }

    if has_gauge && used < max_width {
        let gauge_w = max_width - used;
        spans.extend(render_context_gauge_spans(
            theme,
            input.context_used_tokens,
            input.context_window_tokens,
            input.unused_gauge_color,
            gauge_w,
        ));
        used += gauge_w;
    }

    RenderedStatus { spans, width: used }
}

/// Lower number = higher priority when status bar width is tight (`ModelEffort` outlasts `Cwd`).
const fn segment_survival_priority(segment: StatusSegmentId) -> u8 {
    match segment {
        StatusSegmentId::Approval => 0,
        StatusSegmentId::Brand => 1,
        StatusSegmentId::VimMode => 2,
        StatusSegmentId::ModelEffort => 3,
        StatusSegmentId::ContextPercent => 4,
        StatusSegmentId::Cwd => 5,
        StatusSegmentId::GitBranch => 6,
        StatusSegmentId::TokensCost => 7,
        StatusSegmentId::ServiceTier => 8,
        StatusSegmentId::DaemonMesh => 9,
        StatusSegmentId::Subagents => 10,
        StatusSegmentId::Jobs => 11,
        StatusSegmentId::Throughput => 12,
    }
}

fn ensure_approval_segment(segments: &mut Vec<StatusSegmentId>) {
    if segments.contains(&StatusSegmentId::Approval) {
        return;
    }
    let insert_pos = usize::from(segments.first() == Some(&StatusSegmentId::Brand));
    segments.insert(insert_pos, StatusSegmentId::Approval);
}

fn left_group_width(
    pieces: &[(StatusSegmentId, Vec<Span<'static>>, usize)],
    chosen: &[usize],
    sep_w: usize,
) -> usize {
    if chosen.is_empty() {
        return 0;
    }
    let mut total = 2usize; // outer leading + trailing pad spaces
    for (pos, &idx) in chosen.iter().enumerate() {
        let Some((seg_id, _, piece_width)) = pieces.get(idx) else {
            continue;
        };
        if pos > 0 {
            total += if *seg_id == StatusSegmentId::Approval {
                1
            } else {
                sep_w
            };
        }
        total += *piece_width;
    }
    total
}

fn assemble_left_group(
    pieces: &[(StatusSegmentId, Vec<Span<'static>>, usize)],
    chosen: &[usize],
    pad_style: Style,
    sep_str: &str,
    sep_w: usize,
    sep_style: Style,
) -> (Vec<Span<'static>>, usize) {
    let mut left_spans = vec![Span::styled(" ".to_owned(), pad_style)];
    let mut left_w = 1usize;
    for (pos, &idx) in chosen.iter().enumerate() {
        let Some((seg_id, seg_spans, piece_width)) = pieces.get(idx) else {
            continue;
        };
        if pos > 0 {
            if *seg_id == StatusSegmentId::Approval {
                left_spans.push(Span::styled(" ".to_owned(), pad_style));
                left_w += 1;
            } else {
                left_spans.push(Span::styled(sep_str.to_owned(), sep_style));
                left_w += sep_w;
            }
        }
        left_spans.extend(seg_spans.iter().cloned());
        left_w += *piece_width;
    }
    left_spans.push(Span::styled(" ".to_owned(), pad_style));
    left_w += 1;
    (left_spans, left_w)
}
