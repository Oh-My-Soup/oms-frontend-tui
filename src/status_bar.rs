//! Signature Powerline Top-Border Status Bar & Embedded Context Gauge
//! (`packages/coding-agent/src/ui/styles/status/top.ts`).

use std::path::is_separator;

use ratatui::{
    style::{Modifier, Style},
    text::Span,
};
use unicode_width::UnicodeWidthStr;

use crate::{
    settings::ApprovalIndicator,
    text_layout::{clip_to_cols, display_width},
    theme::{OmsTheme, RgbColor, SymbolTable, ThinkingEffort},
    tsp::sanitize_terminal_text,
};

/// Where a composer shape attaches its status bar (`shapes.ts` + `top.ts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusAttachment {
    /// Embedded in the `box` top border (`╭── <status + gauge> ──╮`).
    TopBorder,
    /// Flush full-width status band above `band` (`<cap><status + gauge>`).
    TopBand,
    /// Compact status chip docked near the right end of `claude` / `rule` top horizontal rule.
    TopRuleChip,
    /// Full status bar + gauge placed underneath `pi` / `borderless` / `field` / `rail`.
    BottomFull,
    /// Left status group alone placed underneath `claude` / `rule`.
    BottomLeft,
}

/// Inputs driving the top/bottom status bar & context gauge.
#[derive(Debug, Clone)]
pub struct StatusBarInput<'a> {
    pub model_label: &'a str,
    pub thinking_effort: ThinkingEffort,
    pub cwd_display: &'a str,
    pub home_dir: Option<&'a str>,
    pub git_branch: Option<&'a str>,
    pub git_dirty: bool,
    pub context_used_tokens: u64,
    pub context_window_tokens: u64,
    pub turn_running: bool,
    pub awaiting_approval: bool,
    /// How permission requests are answered.
    pub approval: ApprovalIndicator,
    pub elapsed_secs: u64,
    pub now_ms: u64,
    pub unused_gauge_color: RgbColor,
}

/// Rendered status bar spans paired with their exact terminal column width.
#[derive(Debug, Clone)]
pub struct RenderedStatus {
    pub spans: Vec<Span<'static>>,
    pub width: usize,
}

/// Format a token count with `K` / `M` / `B` suffixes matching upstream `formatNumber` (`packages/utils/src/format.ts`).
///
/// Examples: `0` -> `"0"`, `1500` -> `"1.5K"`, `131072` -> `"131K"`, `200000` -> `"200K"`, `1000000` -> `"1M"`.
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "display rounding of a non-negative token count; precision loss above 2^52 is invisible here"
)]
pub fn format_context_window(tokens: u64) -> String {
    if tokens < 1_000 {
        return tokens.to_string();
    }
    if tokens < 10_000 {
        return format!("{}K", trim_one_decimal(tokens as f64 / 1_000.0));
    }
    if tokens < 999_500 {
        return format!("{}K", (tokens as f64 / 1_000.0).round() as u64);
    }
    if tokens < 10_000_000 {
        return format!("{}M", trim_one_decimal(tokens as f64 / 1_000_000.0));
    }
    if tokens < 999_500_000 {
        return format!("{}M", (tokens as f64 / 1_000_000.0).round() as u64);
    }
    format!("{}B", trim_one_decimal(tokens as f64 / 1_000_000_000.0))
}

fn trim_one_decimal(value: f64) -> String {
    let formatted = format!("{value:.1}");
    formatted
        .strip_suffix(".0")
        .map(str::to_owned)
        .unwrap_or(formatted)
}

/// The environment variable with the home directory.
const HOME_VARIABLE: &str = if cfg!(windows) { "USERPROFILE" } else { "HOME" };

/// Whether `path` is in a directory for temporary files.
fn is_scratch_path(path: &str) -> bool {
    // On macOS `/tmp` and `/var` are links into `/private`.
    let path = path.strip_prefix("/private").unwrap_or(path);
    let is_inside = |dir: &str| {
        path.strip_prefix(dir.trim_end_matches(is_separator))
            .is_some_and(|below| below.is_empty() || below.starts_with(is_separator))
    };
    // There every user also has a directory of their own, as on Windows.
    is_inside("/tmp")
        || ((cfg!(windows) || cfg!(target_os = "macos"))
            && std::env::temp_dir().to_str().is_some_and(is_inside))
}

/// Format a workspace directory into `(folder_or_trash_icon, short_display_path)`,
/// substituting `~` for the home directory and `🗑 /tmp` when inside the directory for temporary
/// files, just like upstream `oh-my-soup`.
pub fn format_workspace_cwd(
    cwd: &str,
    home_dir: Option<&str>,
    symbols: &SymbolTable,
) -> (&'static str, String) {
    let clean_cwd = sanitize_terminal_text(cwd).replace(['\n', '\t'], " ");
    let trimmed = clean_cwd.trim();
    if is_scratch_path(trimmed) {
        return (symbols.scratch_folder, trimmed.to_owned());
    }

    let env_home = std::env::var(HOME_VARIABLE).ok();
    let home = home_dir
        .filter(|dir| !dir.is_empty())
        .or(env_home.as_deref())
        .map(|dir| sanitize_terminal_text(dir).replace(['\n', '\t'], " "))
        .map(|dir| dir.trim_end_matches(is_separator).to_owned());

    let short = if let Some(prefix) = home.as_deref() {
        if !prefix.is_empty() && trimmed == prefix {
            "~".to_owned()
        } else if let Some(below) = trimmed
            .strip_prefix(prefix)
            .filter(|below| !prefix.is_empty() && below.starts_with(is_separator))
        {
            format!("~{below}")
        } else {
            trimmed.to_owned()
        }
    } else {
        trimmed.to_owned()
    };

    (
        symbols.folder,
        if short.is_empty() {
            "~".to_owned()
        } else {
            short
        },
    )
}

/// Render the status bar & embedded context gauge for `attachment` within `max_width` columns.
pub fn render_status_bar(
    theme: &OmsTheme,
    input: &StatusBarInput<'_>,
    attachment: StatusAttachment,
    max_width: usize,
) -> RenderedStatus {
    if max_width == 0 {
        return RenderedStatus {
            spans: Vec::new(),
            width: 0,
        };
    }

    let sym = theme.symbols();
    let bg = theme.status_line_bg.to_ratatui();
    let term_bg = theme.terminal_bg.to_ratatui();

    if attachment == StatusAttachment::TopRuleChip {
        return render_top_rule_chip(theme, input, max_width);
    }

    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut used_width = 0usize;

    // Optional flush-left soft cap on `band` shape (`sep.powerlineCapLeft`, e.g. Nerd ``).
    if attachment == StatusAttachment::TopBand && !sym.powerline_cap_left.is_empty() {
        let cap_w = UnicodeWidthStr::width(sym.powerline_cap_left);
        if cap_w < max_width {
            spans.push(Span::styled(
                sym.powerline_cap_left.to_owned(),
                Style::default().fg(bg).bg(term_bg),
            ));
            used_width += cap_w;
        }
    }

    let triangle = sym.powerline_left;
    let triangle_w = UnicodeWidthStr::width(triangle);

    // Reserve minimum room for the embedded gauge when `attachment` carries one.
    let has_gauge = matches!(
        attachment,
        StatusAttachment::TopBorder | StatusAttachment::TopBand | StatusAttachment::BottomFull
    );
    let min_gauge = if has_gauge && input.context_window_tokens > 0 {
        let win_lbl = format_context_window(input.context_window_tokens);
        (win_lbl.len() + 6).min(max_width / 3)
    } else {
        0
    };
    let left_budget = max_width.saturating_sub(used_width + triangle_w + min_gauge);

    let (left_spans, left_w) = build_left_group_spans(theme, input, left_budget);
    spans.extend(left_spans);
    used_width += left_w;

    if left_w > 0 && used_width + triangle_w <= max_width {
        spans.push(Span::styled(
            triangle.to_owned(),
            Style::default().fg(bg).bg(term_bg),
        ));
        used_width += triangle_w;
    }

    if has_gauge && used_width < max_width {
        let gauge_width = max_width - used_width;
        let gauge_spans = render_context_gauge_spans(
            theme,
            input.context_used_tokens,
            input.context_window_tokens,
            input.unused_gauge_color,
            gauge_width,
        );
        spans.extend(gauge_spans);
        used_width += gauge_width;
    }

    RenderedStatus {
        spans,
        width: used_width,
    }
}

fn render_top_rule_chip(
    theme: &OmsTheme,
    input: &StatusBarInput<'_>,
    max_width: usize,
) -> RenderedStatus {
    let bg = theme.status_line_bg.to_ratatui();
    let win = format_context_window(input.context_window_tokens.max(1));
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "rounded display percentage of two non-negative token counts"
    )]
    let chip_text = if input.context_used_tokens > 0 && input.context_window_tokens > 0 {
        let pct = ((input.context_used_tokens as f64 / input.context_window_tokens as f64) * 100.0)
            .round() as u64;
        format!(" {pct}% · {win} ")
    } else {
        format!(" {win} ")
    };
    let w = UnicodeWidthStr::width(chip_text.as_str());
    if w > max_width {
        return RenderedStatus {
            spans: Vec::new(),
            width: 0,
        };
    }
    RenderedStatus {
        spans: vec![Span::styled(
            chip_text,
            Style::default()
                .fg(theme.status_line_context.to_ratatui())
                .bg(bg),
        )],
        width: w,
    }
}

fn build_left_group_spans(
    theme: &OmsTheme,
    input: &StatusBarInput<'_>,
    budget: usize,
) -> (Vec<Span<'static>>, usize) {
    if budget < 4 {
        return (Vec::new(), 0);
    }

    let sym = theme.symbols();
    let bg = theme.status_line_bg.to_ratatui();
    let sep_str = format!(" {} ", sym.powerline_thin_left);
    let sep_w = UnicodeWidthStr::width(sep_str.as_str());
    let sep_style = Style::default()
        .fg(theme.status_line_sep.to_ratatui())
        .bg(bg);
    let pad_style = Style::default().fg(theme.text.to_ratatui()).bg(bg);

    // 1. Brand / active spinner / approval piece
    let (brand_spans, brand_w): (Vec<Span<'static>>, usize) = if input.awaiting_approval {
        let elapsed = format!(" {}s", input.elapsed_secs);
        let w = 1 + UnicodeWidthStr::width(elapsed.as_str());
        (
            vec![
                Span::styled(
                    "?".to_owned(),
                    Style::default()
                        .fg(theme.warning.to_ratatui())
                        .bg(bg)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(elapsed, pad_style),
            ],
            w,
        )
    } else if input.turn_running {
        let spin = sym.spinner_at(input.now_ms);
        let elapsed = format!(" {}s", input.elapsed_secs);
        let w = UnicodeWidthStr::width(spin) + UnicodeWidthStr::width(elapsed.as_str());
        (
            vec![
                Span::styled(
                    spin.to_owned(),
                    Style::default().fg(theme.accent.to_ratatui()).bg(bg),
                ),
                Span::styled(elapsed, pad_style),
            ],
            w,
        )
    } else {
        let w = UnicodeWidthStr::width(sym.oms);
        (vec![Span::styled(sym.oms.to_owned(), pad_style)], w)
    };

    // 2. How permission requests are answered, unless it is the default
    let badge = input.approval.label().map(|label| {
        let color = if input.approval.is_unattended() {
            theme.error
        } else {
            theme.warning
        };
        let style = Style::default()
            .fg(theme.terminal_bg.to_ratatui())
            .bg(color.to_ratatui())
            .add_modifier(Modifier::BOLD);
        (format!(" {label} "), style)
    });

    // 3. Effort pie + model piece
    let pie = sym.effort_pie(input.thinking_effort);
    let clean_model = sanitize_terminal_text(input.model_label).replace(['\n', '\t'], " ");
    let model_full = format!("{pie} {}", clean_model.trim());
    let model_w = display_width(&model_full);
    let model_style = Style::default()
        .fg(theme.status_line_model.to_ratatui())
        .bg(bg);

    // 4. Workspace + optional git piece
    let (cwd_icon, short_cwd) = format_workspace_cwd(input.cwd_display, input.home_dir, sym);
    let cwd_text = format!("{cwd_icon} {short_cwd}");
    let cwd_w = display_width(&cwd_text);
    let cwd_style = Style::default()
        .fg(theme.status_line_path.to_ratatui())
        .bg(bg);

    let git_piece = input
        .git_branch
        .map(|name| sanitize_terminal_text(name).replace(['\n', '\t'], " "))
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .map(|branch| {
            let txt = format!(" {} {branch}", sym.git);
            let w = display_width(&txt);
            let color = if input.git_dirty {
                theme.status_line_git_dirty
            } else {
                theme.status_line_git_clean
            };
            (txt, w, Style::default().fg(color.to_ratatui()).bg(bg))
        });

    // Assemble pieces that fit within `budget` (outer leading/trailing spaces take 2 cols).
    let mut out = Vec::new();
    let mut total = 2 + brand_w;
    if let Some((text, style)) = &badge {
        // Nobody may overlook the badge, so everything else has to give way to it.
        if total + 1 + display_width(text) > budget {
            let clipped = clip_to_cols(text, budget);
            let clipped_w = display_width(&clipped);
            return (vec![Span::styled(clipped, *style)], clipped_w);
        }
    }
    if total > budget {
        return (Vec::new(), 0);
    }

    out.push(Span::styled(" ".to_owned(), pad_style));
    out.extend(brand_spans);
    if let Some((text, style)) = badge {
        total += 1 + display_width(&text);
        out.push(Span::styled(" ".to_owned(), pad_style));
        out.push(Span::styled(text, style));
    }

    if total + sep_w + model_w <= budget {
        out.push(Span::styled(sep_str.clone(), sep_style));
        out.push(Span::styled(model_full, model_style));
        total += sep_w + model_w;

        if total + sep_w + cwd_w <= budget {
            out.push(Span::styled(sep_str, sep_style));
            out.push(Span::styled(cwd_text, cwd_style));
            total += sep_w + cwd_w;

            if let Some((git_txt, gw, git_style)) = git_piece {
                if total + gw <= budget {
                    out.push(Span::styled(git_txt, git_style));
                    total += gw;
                }
            }
        }
    } else if total + sep_w + 6 <= budget {
        // Truncate model label to fit narrow width
        let avail = budget - total - sep_w;
        let truncated = clip_to_cols(&model_full, avail);
        let tw = display_width(&truncated);
        if tw > 0 {
            out.push(Span::styled(sep_str, sep_style));
            out.push(Span::styled(truncated, model_style));
            total += sep_w + tw;
        }
    }

    out.push(Span::styled(" ".to_owned(), pad_style));
    (out, total)
}

/// Render the embedded context gauge (`──────╎─────┃───────131K─`) of exact `width` cells (`top.ts`).
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "non-negative gauge math; cell positions are fractions of the terminal width"
)]
pub fn render_context_gauge_spans(
    theme: &OmsTheme,
    used_tokens: u64,
    window_tokens: u64,
    unused_border_color: RgbColor,
    width: usize,
) -> Vec<Span<'static>> {
    if width == 0 {
        return Vec::new();
    }

    let sym = theme.symbols();
    let term_bg = theme.terminal_bg.to_ratatui();
    let lit_style = Style::default()
        .fg(theme.border_accent.to_ratatui())
        .bg(term_bg);
    let unused_style = Style::default()
        .fg(unused_border_color.to_ratatui())
        .bg(term_bg);
    let dimmed_rgb = theme.border_accent.dim_hsv(0.7, 0.75);
    let dimmed_style = Style::default().fg(dimmed_rgb.to_ratatui()).bg(term_bg);
    let muted_style = Style::default().fg(theme.muted.to_ratatui()).bg(term_bg);
    let error_style = Style::default().fg(theme.error.to_ratatui()).bg(term_bg);

    let rule_ch = sym.box_round.horizontal.chars().next().unwrap_or('─');
    if window_tokens == 0 {
        return vec![Span::styled(rule_ch.to_string().repeat(width), lit_style)];
    }

    let pct = (used_tokens as f64 / window_tokens as f64) * 100.0;
    let clamped = pct.clamp(0.0, 100.0);
    let overflow = pct > 100.0;

    let window_label = format_context_window(window_tokens);
    let percent_label = if used_tokens > 0 {
        let shown = if overflow { pct } else { clamped };
        if shown > 0.0 && shown < 1.0 {
            format!("{shown:.1}%")
        } else {
            format!("{}%", shown.round() as u64)
        }
    } else {
        String::new()
    };

    let min_embedded_width = (if percent_label.is_empty() {
        0
    } else {
        percent_label.len() + 2
    }) + window_label.len()
        + 2;

    let mut percent_start: Option<usize> = None;
    let mut window_start: Option<usize> = None;
    let mut scale = width;

    if width >= min_embedded_width {
        if overflow && !percent_label.is_empty() {
            let p_start = width - percent_label.len();
            let w_start = p_start.saturating_sub(1 + window_label.len());
            percent_start = Some(p_start);
            window_start = Some(w_start);
            scale = w_start;
        } else {
            let w_start = width - window_label.len() - 1;
            window_start = Some(w_start);
            scale = w_start;
        }
    }

    // At least 1 lit cell so a fresh session still shows its accent (`top.ts` line 120).
    let used = if scale == 0 {
        0
    } else {
        (((clamped / 100.0) * scale as f64).round() as usize)
            .max(1)
            .min(scale)
    };

    let mut speculation_at: Option<usize> = None;
    let mut compaction_at: Option<usize> = None;
    if width >= 8 && scale >= 4 {
        let comp = ((0.80 * scale as f64).round() as usize).min(scale - 1);
        let spec = ((0.65 * scale as f64).round() as usize).min(scale - 1);
        compaction_at = Some(comp);
        if spec != comp {
            speculation_at = Some(spec);
        }
    }

    if !percent_label.is_empty() && percent_start.is_none() && scale > percent_label.len() + 1 {
        let last = scale - percent_label.len() - 1;
        let preferred = used.max(1).min(last);
        let hits_mark = |start: usize| -> bool {
            let end = start + percent_label.len();
            [speculation_at, compaction_at]
                .into_iter()
                .flatten()
                .any(|mark| mark >= start && mark < end)
        };
        for dist in 0..=last {
            if let Some(before) = preferred.checked_sub(dist) {
                if before >= 1 && !hits_mark(before) {
                    percent_start = Some(before);
                    break;
                }
            }
            if dist > 0 {
                let after = preferred + dist;
                if after <= last && !hits_mark(after) {
                    percent_start = Some(after);
                    break;
                }
            }
        }
    }

    let p_chars: Vec<char> = percent_label.chars().collect();
    let w_chars: Vec<char> = window_label.chars().collect();
    let spec_sym = single_column_glyph(sym.context_speculation, '╎');
    let comp_sym = single_column_glyph(sym.context_compaction, '┃');

    let mut out: Vec<Span<'static>> = Vec::new();
    let mut current_text = String::new();
    let mut current_style: Option<Style> = None;

    for i in 0..width {
        #[expect(
            clippy::indexing_slicing,
            reason = "each index is filtered to lie within its label's length"
        )]
        let (ch_str, style) =
            if let Some(ps) = percent_start.filter(|&ps| i >= ps && i < ps + p_chars.len()) {
                (
                    p_chars[i - ps].to_string(),
                    if overflow { error_style } else { lit_style },
                )
            } else if compaction_at == Some(i) {
                (comp_sym.to_string(), dimmed_style)
            } else if speculation_at == Some(i) {
                (spec_sym.to_string(), muted_style)
            } else if let Some(ws) = window_start.filter(|&ws| i >= ws && i < ws + w_chars.len()) {
                (w_chars[i - ws].to_string(), dimmed_style)
            } else if i < used {
                (rule_ch.to_string(), lit_style)
            } else {
                (rule_ch.to_string(), unused_style)
            };

        if current_style == Some(style) {
            current_text.push_str(&ch_str);
        } else {
            if let Some(st) = current_style.take() {
                out.push(Span::styled(std::mem::take(&mut current_text), st));
            }
            current_text = ch_str;
            current_style = Some(style);
        }
    }

    if let Some(st) = current_style {
        out.push(Span::styled(current_text, st));
    }

    out
}

fn single_column_glyph(sym: &str, fallback: char) -> char {
    let mut chars = sym.chars();
    match (chars.next(), chars.next()) {
        (Some(glyph), None) if UnicodeWidthStr::width(sym) == 1 => glyph,
        _ => fallback,
    }
}

#[cfg(test)]
mod tests {
    use std::path::{MAIN_SEPARATOR_STR, Path};

    use super::*;
    use crate::theme::UNICODE_SYMBOLS;

    #[test]
    fn the_home_directory_is_shortened_with_the_separators_of_the_system() {
        let short = |cwd: &Path, home: &Path| {
            format_workspace_cwd(
                cwd.to_str().unwrap(),
                Some(home.to_str().unwrap()),
                &UNICODE_SYMBOLS,
            )
            .1
        };
        let home = Path::new(MAIN_SEPARATOR_STR).join("users").join("ada");
        let project = home.join("code").join("oms");
        let expected = ["~", "code", "oms"].join(MAIN_SEPARATOR_STR);
        assert_eq!(short(&project, &home), expected);
        assert_eq!(short(&home, &home), "~");
        let other = home.with_file_name("ada2");
        assert_eq!(short(&other, &home), other.to_str().unwrap());
    }

    #[test]
    fn directories_for_temporary_files_have_their_own_icon() {
        let icon = |cwd: &str| format_workspace_cwd(cwd, None, &UNICODE_SYMBOLS).0;
        for scratch in ["/tmp", "/tmp/x", "/private/tmp/x"] {
            assert_eq!(icon(scratch), UNICODE_SYMBOLS.scratch_folder, "{scratch}");
        }
        assert_eq!(icon("/tmpfiles"), UNICODE_SYMBOLS.folder);
        #[cfg(any(windows, target_os = "macos"))]
        {
            let own = std::env::temp_dir().join("project");
            assert_eq!(icon(own.to_str().unwrap()), UNICODE_SYMBOLS.scratch_folder);
        }
    }
}
