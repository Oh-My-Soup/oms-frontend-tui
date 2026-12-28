//! Authentic 24×20 Half-Block Pixel Soup Bowl + `oms` Wordmark + Diagonal Intro Sweep + Tips
//! (`packages/coding-agent/src/ui/welcome/pixel-logo.ts`, `logo.ts`, `styles/welcome/welcome.ts`, `tips.txt`).

mod tips_filter;
mod update_notice;

use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};
use unicode_width::UnicodeWidthStr;

pub use self::{
    tips_filter::{
        FeatureAwareTipsFilter, TAGGED_WELCOME_TIPS, TaggedWelcomeTip, WelcomeTipFeature,
    },
    update_notice::{
        DEFAULT_UPDATE_COMMAND, MAX_UPDATE_COMMAND_BYTES, MAX_UPDATE_SUMMARY_BYTES,
        MAX_UPDATE_VERSION_BYTES, UpdateNoticeBanner,
    },
};
use crate::{
    theme::{OmsTheme, RgbColor},
    tsp::sanitize_terminal_text,
};

/// Width of the soup-bowl pixel logo in pixels (and terminal columns at scale 1).
pub const SOUP_LOGO_WIDTH: usize = 24;

/// Height of the soup-bowl pixel logo in terminal text rows at scale 1 (2 vertical pixels per cell).
pub const SOUP_LOGO_ROWS: usize = 10;

/// Columns of the `oms` half-block wordmark.
pub const WORDMARK_WIDTH: usize = 14;

/// Horizontal gap (in spaces) between the 24-col bowl and the `oms` wordmark.
pub const LOCKUP_GAP: usize = 4;

/// Lockup row index holding the dimmed `v<version>` string (`floor((10 - 3 - 1) / 2) + 3 = 6`).
pub const VERSION_ROW: usize = 6;

/// Duration of the diagonal shine intro sweep in milliseconds (`logo.ts`).
pub const INTRO_MS: u64 = 3_000;

/// Number of times the white highlight crosses the bowl during the intro (`logo.ts`).
pub const INTRO_SHINE_PASSES: f64 = 3.0;

/// Half-width of the diagonal shine band in normalized `t` units (`pixel-logo.ts`).
pub const SHINE_HALF_WIDTH: f64 = 0.18;

/// Maximum wrap width of the welcome tip line (`welcome.ts`).
pub const TIP_MEASURE: usize = 72;

/// Minimum terminal width required to show the welcome tip (`welcome.ts`).
pub const TIP_MIN_COLUMNS: usize = 50;

/// Period of one rainbow hue rotation on the `NEW!` tip tag (`welcome.ts`).
pub const NEW_GLOW_MS: u64 = 1_500;

/// Exact 20-row × 24-col palette-indexed pixel art grid from `pixel-logo.ts`.
pub const SOUP_LOGO_GRID: [&str; 20] = [
    "..........BDBB..........",
    ".......BBBBBBDBBB.......",
    "......BBBBBBBBBBBB......",
    ".....BDBBOOBBOBBOBD.....",
    "....BBBBOBBOBOBBOBBD....",
    "...BBBBBOBBOBOOOOBBBB...",
    "...BBBBBOBBOBOBBOBBBB...",
    "...DBBBBBOOBBOBBOBBBB...",
    "..BBBDDBBBBBBBBBBBBBDB..",
    "..BBBDBDBBBBDBBBBBDDBB..",
    "..BBDBBBBBBBBBBBBBBBDB..",
    "..BDBBBMBBBMBYBBBYBBBB..",
    "...RBBBMMBMMBBYBYBBBR...",
    "...RDBBMBMBMBBBYBBBBR...",
    "...RRBBMBBBMBBBYBBBRR...",
    "....RBBMBBBMBBBYBBBR....",
    ".....RBBBBBBBBBBBBR.....",
    "......RRBBBDDBBBRR......",
    ".......RRRRRRRRRR.......",
    "..........RRRR..........",
];

/// Half-block `oms` wordmark rows (`logo.ts`).
pub const WORDMARK: [&str; 3] = ["▄▀▀▄ █▀▄▀▄ ▄▀▀", "▀▄▄▀ █ █ █ ▄▄▀", ""];

/// Embedded tips directly from `packages/coding-agent/src/ui/welcome/tips.txt`.
pub const WELCOME_TIPS: &[&str] = &[
    "Tired of typing \"keep going\"? Just send a '.'",
    "Type `#` anywhere in your prompt for quick actions — copy the line or the whole prompt, undo, jump the cursor",
    "Type `/` at the start of your prompt to browse every command",
    "Start your prompt with `!` to run it as bash — `!!` runs it without adding the output to context",
    "Start your prompt with `$ ` to run Python — `$$ ` runs it without adding the output to context",
    "You can /btw to ask a side question",
    "Use /tan to fork the current conversation into a background agent",
    "With default keybindings, {key:ctrl+d} deletes the character under the cursor instead of quitting your draft — see /hotkeys for your exit key",
    "Find out which model you emotionally abuse the most with `oms stats`",
    "Try task isolation to create CoW worktrees",
    "Need a cheap nested model call? Use `completion(x...)`. Have a big batch of tasks? Ask clanker to use it!",
    "Spaghetti code? Try complaining with /omfg",
    "Did you know? Each kitty/tmux/cmux/zellij/wezterm split keeps its own session — `oms -c` resumes the right one",
    "Drop the word `ultrathink` in your message for harder multi-step reasoning — watch it glow rainbow as you type",
    "Agent overthinking? Say `chillax` — on models with per-message effort, thinking drops to the lowest level, even mid-turn — watch it glow as you type",
    "Say `orchestrate` in your message to drive a multi-phase task with parallel subagents — watch it glow as you type",
    "Say `workflowz` in your message to drive the task with parallel subagents in eval — watch it glow as you type",
    "Bulk data to classify or triage? Say `jevify` in your message — the eval kernel's `judge()` processes the batch and you read only what it flags — watch it glow as you type",
    "Log in to several accounts of the same provider — `/login` again — and oms load-balances across them automatically",
    "Run `oms auth-broker serve` once and every machine pulls live tokens over the wire — refresh keys never leave the host; `oms auth-gateway` fronts it as a drop-in proxy any OpenAI-compatible client can hit",
    "Press {key:alt+p} (or /switch) to switch provider, and {key:ctrl+p} to cycle role models smol -> slow -> etc",
    "Press {key:ctrl+r} to search your prompt history and reuse a past message",
    "`/force read` pins the next turn to one specific tool when the model keeps reaching for the wrong one",
    "`/copy code` grabs the last code block to your clipboard — `/copy cmd` grabs the last shell/python command",
    "`/shake` rips heavy tool results out of context to reclaim tokens without a full /compact — `/shake images` drops just images",
    "Pair up live: `/collab` shares your session through an end-to-end encrypted relay link — a teammate runs `/join <link>` to watch tool calls stream and prompt the agent from their own oms",
    "Press {key:left} twice or {tap:left} to drill into a running or finished agent and inspect its tool calls and transcript",
    "Hit a Codex rate limit? `/usage reset` spends a saved reset credit to immediately restore your quota",
    "No native tool_calling? Inference provider botches parsing them? `PI_DIALECT=glm|kimi|anthropic…` rolls it locally for them!",
    "Turn on `/advisor` to attach a second model that reviews every turn and quietly injects advice",
    "Try starting your prompt with a ->, and writing a list (1. Do X, 2. Do Y)",
    "Press {key:shift+tab} to cycle through reasoning effort levels",
    "oms can reconfigure and extend itself — ask any questions you have!",
    "Lint/type errors piling up? `oms cleanse` (or /cleanse right here) hunts project diagnostics and fixes them with parallel subagents — {key:escape} cancels",
    "[NO-TERN] Psst, oms has a natural habitat 🐦 tern (https://scl.so/tern)",
];

/// Diagonal white highlight band configuration (`ShineConfig` in `pixel-logo.ts`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShineConfig {
    pub strength: f64,
    pub pos: f64,
}

/// Compute the diagonal shine band for intro `progress` in `[0.0, 1.0)` (`introLogo` in `logo.ts`).
/// At `progress >= 1.0`, returns `None` (the resting soup bowl).
pub fn intro_shine_at(progress: f64) -> Option<ShineConfig> {
    if progress >= 1.0 {
        return None;
    }
    let clamped = progress.max(0.0);
    let eased = 1.0 - (1.0 - clamped).powi(3);
    let pos = (clamped * INTRO_SHINE_PASSES).rem_euclid(1.0);
    let strength = (1.0 - eased).powf(1.5);
    if strength <= 0.0 {
        None
    } else {
        Some(ShineConfig { strength, pos })
    }
}

fn shine_intensity(diagonal: f64, shine: Option<ShineConfig>) -> f64 {
    match shine {
        None => 0.0,
        Some(band) if band.strength <= 0.0 => 0.0,
        Some(band) => {
            (1.0 - ((diagonal - band.pos).abs() / SHINE_HALF_WIDTH)).max(0.0) * band.strength
        }
    }
}

fn palette_color(theme: &OmsTheme, symbol: u8) -> Option<RgbColor> {
    match symbol {
        b'B' => Some(theme.logo.bowl),
        b'D' => Some(theme.logo.speckle),
        b'R' => Some(theme.logo.rim),
        b'O' => Some(theme.logo.oh),
        b'M' => Some(theme.logo.my),
        b'Y' => Some(theme.logo.my_alt),
        _ => None,
    }
}

/// Render the 20×24 soup-bowl pixel grid into 10 `ratatui::text::Line`s (each 24 cells wide)
/// using half-block glyphs (`▀` / `▄` / `' '`) and optional diagonal highlight sweep.
#[expect(
    clippy::cast_precision_loss,
    reason = "grid coordinates and their span are below 50, exact in f64"
)]
pub fn render_soup_bowl_lines(theme: &OmsTheme, shine: Option<ShineConfig>) -> Vec<Line<'static>> {
    let pixel_rows = SOUP_LOGO_GRID.len();
    let span = (SOUP_LOGO_WIDTH + pixel_rows - 1) as f64;

    let color_at = |x: usize, y: usize| -> Option<RgbColor> {
        let sym = *SOUP_LOGO_GRID.get(y)?.as_bytes().get(x)?;
        let base = palette_color(theme, sym)?;
        let diagonal = (x as f64 + (pixel_rows - 1 - y) as f64) / span;
        let intensity = shine_intensity(diagonal, shine);
        if intensity > 0.0 {
            Some(base.toward_white(intensity))
        } else {
            Some(base)
        }
    };

    let mut rows = Vec::with_capacity(SOUP_LOGO_ROWS);
    for cell_y in 0..SOUP_LOGO_ROWS {
        let mut spans = Vec::with_capacity(SOUP_LOGO_WIDTH);
        for x in 0..SOUP_LOGO_WIDTH {
            let top = color_at(x, cell_y * 2);
            let bottom = color_at(x, cell_y * 2 + 1);
            let span = match (top, bottom) {
                (Some(upper), Some(lower)) => Span::styled(
                    "\u{2580}",
                    Style::default()
                        .fg(upper.to_ratatui())
                        .bg(lower.to_ratatui()),
                ),
                (Some(upper), None) => {
                    Span::styled("\u{2580}", Style::default().fg(upper.to_ratatui()))
                }
                (None, Some(lower)) => {
                    Span::styled("\u{2584}", Style::default().fg(lower.to_ratatui()))
                }
                (None, None) => Span::raw(" "),
            };
            spans.push(span);
        }
        rows.push(Line::from(spans));
    }
    rows
}

/// Parameters controlling the rendered Welcome Card (`paintWelcome` in `styles/welcome/welcome.ts`).
#[derive(Debug, Clone)]
pub struct WelcomeCardSpec<'a> {
    pub version: &'a str,
    pub tip_index: usize,
    pub custom_tip: Option<&'a str>,
    pub intro_started_at_ms: Option<u64>,
    pub now_ms: u64,
}

/// Render the full centered Welcome Card (10-row soup bowl + `oms` wordmark + dimmed version + blank row + centered italic tip).
#[expect(
    clippy::cast_precision_loss,
    reason = "millisecond counts only drive animation ratios, where f64 rounding is invisible"
)]
pub fn render_welcome_card(
    theme: &OmsTheme,
    width: usize,
    spec: &WelcomeCardSpec<'_>,
) -> Vec<Line<'static>> {
    let room = width.saturating_sub(2);
    if room < 4 {
        return Vec::new();
    }

    let elapsed = match spec.intro_started_at_ms {
        Some(start) => spec.now_ms.saturating_sub(start),
        None => INTRO_MS,
    };
    let progress = elapsed as f64 / INTRO_MS as f64;
    let bowl_lines = render_soup_bowl_lines(theme, intro_shine_at(progress));

    let clean_ver_raw = sanitize_terminal_text(spec.version).replace(['\n', '\t'], " ");
    let clean_ver = clean_ver_raw.trim().trim_start_matches('v');
    let version_text = format!("v{clean_ver}");
    let version_width = UnicodeWidthStr::width(version_text.as_str());
    let lockup_width = SOUP_LOGO_WIDTH + LOCKUP_GAP + WORDMARK_WIDTH.max(version_width);
    let has_lockup = room >= lockup_width;

    let mut out = Vec::new();

    if has_lockup {
        let indent = " ".repeat(width.saturating_sub(lockup_width) / 2);
        let gap = " ".repeat(LOCKUP_GAP);
        // `beside` has 4 rows (`WORDMARK[0..3]` + `version_text`); offset = floor((10 - 4) / 2) = 3.
        let offset = (SOUP_LOGO_ROWS - (WORDMARK.len() + 1)) / 2;
        let wordmark_style = Style::default()
            .fg(theme.text.to_ratatui())
            .add_modifier(Modifier::BOLD);
        let version_style = Style::default().fg(theme.dim.to_ratatui());

        for (idx, bowl_line) in bowl_lines.into_iter().enumerate() {
            let mut spans = Vec::with_capacity(SOUP_LOGO_WIDTH + 4);
            if !indent.is_empty() {
                spans.push(Span::raw(indent.clone()));
            }
            spans.extend(bowl_line.spans);
            spans.push(Span::raw(gap.clone()));
            if idx >= offset {
                let rel = idx - offset;
                if let Some(&row) = WORDMARK.get(rel) {
                    if !row.is_empty() {
                        spans.push(Span::styled(row.to_owned(), wordmark_style));
                    }
                } else if idx == VERSION_ROW {
                    spans.push(Span::styled(version_text.clone(), version_style));
                }
            }
            out.push(Line::from(spans));
        }
    } else if room >= SOUP_LOGO_WIDTH {
        let indent = " ".repeat(width.saturating_sub(SOUP_LOGO_WIDTH) / 2);
        for bowl_line in bowl_lines {
            let mut spans = Vec::with_capacity(SOUP_LOGO_WIDTH + 1);
            if !indent.is_empty() {
                spans.push(Span::raw(indent.clone()));
            }
            spans.extend(bowl_line.spans);
            out.push(Line::from(spans));
        }
    } else {
        return Vec::new();
    }

    if width >= TIP_MIN_COLUMNS {
        #[expect(
            clippy::indexing_slicing,
            reason = "the index is taken modulo the length of the non-empty WELCOME_TIPS"
        )]
        let raw_tip = match spec.custom_tip {
            Some(tip) => sanitize_terminal_text(tip),
            None => WELCOME_TIPS[spec.tip_index % WELCOME_TIPS.len()].to_owned(),
        };
        let phase = if spec.intro_started_at_ms.is_some() {
            (spec.now_ms as f64 / NEW_GLOW_MS as f64).rem_euclid(1.0)
        } else {
            0.0
        };
        let tip_lines =
            render_centered_tip_lines(theme, &raw_tip, width, room.min(TIP_MEASURE), phase);
        if !tip_lines.is_empty() {
            out.push(Line::from(""));
            out.extend(tip_lines);
        }
    }

    out
}

/// Render the centered Welcome Card while selecting tips strictly through `tips_filter` so
/// disabled or uncompiled features are never advertised.
pub fn render_welcome_card_with_filter(
    theme: &OmsTheme,
    width: usize,
    spec: &WelcomeCardSpec<'_>,
    tips_filter: &FeatureAwareTipsFilter,
) -> Vec<Line<'static>> {
    let filtered_tip = spec
        .custom_tip
        .or_else(|| tips_filter.select_tip(spec.tip_index));
    let effective_spec = WelcomeCardSpec {
        version: spec.version,
        tip_index: spec.tip_index,
        custom_tip: filtered_tip,
        intro_started_at_ms: spec.intro_started_at_ms,
        now_ms: spec.now_ms,
    };
    render_welcome_card(theme, width, &effective_spec)
}

/// Format rainbow bold `NEW!` spans at hue phase `phase` (`newTag` in `welcome.ts`).
#[expect(
    clippy::cast_precision_loss,
    reason = "the tag index and length are at most 4, exact in f64"
)]
pub fn rainbow_new_badge_spans(phase: f64) -> Vec<Span<'static>> {
    const TAG: [char; 4] = ['N', 'E', 'W', '!'];
    TAG.iter()
        .enumerate()
        .map(|(index, ch)| {
            let hue =
                ((index as f64 / TAG.len() as f64 + phase.rem_euclid(1.0)).rem_euclid(1.0)) * 360.0;
            let rgb = RgbColor::from_hsl(hue, 0.95, 0.60);
            Span::styled(
                ch.to_string(),
                Style::default()
                    .fg(rgb.to_ratatui())
                    .add_modifier(Modifier::BOLD),
            )
        })
        .collect()
}

fn normalize_tip_text(raw: &str) -> (String, bool) {
    let trimmed = raw.trim();
    let (body, is_new) = if let Some(rest) = trimmed.strip_prefix("[NEW]") {
        (rest.trim_start(), true)
    } else if let Some(rest) = trimmed.strip_prefix("[NO-TERN]") {
        (rest.trim_start(), false)
    } else {
        (trimmed, false)
    };
    let expanded = body
        .replace("{key:ctrl+d}", "Ctrl+D")
        .replace("{key:alt+p}", "Alt+P")
        .replace("{key:ctrl+p}", "Ctrl+P")
        .replace("{key:ctrl+r}", "Ctrl+R")
        .replace("{key:shift+tab}", "Shift+Tab")
        .replace("{key:escape}", "Esc")
        .replace("{key:left}", "←")
        .replace("{tap:left}", "double-←");
    (expanded, is_new)
}

fn wrap_words(text: &str, max_cols: usize) -> Vec<String> {
    if max_cols == 0 {
        return Vec::new();
    }
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut current_w = 0usize;

    for word in text.split_whitespace() {
        let word_w = UnicodeWidthStr::width(word);
        if current.is_empty() {
            current.push_str(word);
            current_w = word_w;
        } else if current_w + 1 + word_w <= max_cols {
            current.push(' ');
            current.push_str(word);
            current_w += 1 + word_w;
        } else {
            lines.push(std::mem::replace(&mut current, word.to_owned()));
            current_w = word_w;
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines
}

fn render_centered_tip_lines(
    theme: &OmsTheme,
    raw_tip: &str,
    full_width: usize,
    measure: usize,
    phase: f64,
) -> Vec<Line<'static>> {
    const TIP_LABEL: &str = "Tip: ";
    if measure < TIP_LABEL.len() + 8 {
        return Vec::new();
    }
    let (body, is_new) = normalize_tip_text(raw_tip);
    if body.is_empty() {
        return Vec::new();
    }
    let combined = format!("{TIP_LABEL}{body}");
    let wrapped = wrap_words(&combined, measure);
    if wrapped.is_empty() {
        return Vec::new();
    }

    let label_style = Style::default()
        .fg(theme.custom_message_label.to_ratatui())
        .add_modifier(Modifier::ITALIC);
    let body_style = Style::default()
        .fg(theme.muted.to_ratatui())
        .add_modifier(Modifier::ITALIC);

    let mut out = Vec::with_capacity(wrapped.len() + 1);
    let last_idx = wrapped.len() - 1;

    for (idx, line) in wrapped.into_iter().enumerate() {
        let attach_new_inline =
            is_new && idx == last_idx && UnicodeWidthStr::width(line.as_str()) + 5 <= measure;
        let visible_len =
            UnicodeWidthStr::width(line.as_str()) + if attach_new_inline { 5 } else { 0 };
        let indent = " ".repeat(full_width.saturating_sub(visible_len) / 2);

        let mut spans = Vec::new();
        if !indent.is_empty() {
            spans.push(Span::raw(indent));
        }
        if let Some(rest) = line.strip_prefix(TIP_LABEL).filter(|_| idx == 0) {
            spans.push(Span::styled(TIP_LABEL.to_owned(), label_style));
            spans.push(Span::styled(rest.to_owned(), body_style));
        } else {
            spans.push(Span::styled(line, body_style));
        }
        if attach_new_inline {
            spans.push(Span::raw(" "));
            spans.extend(rainbow_new_badge_spans(phase));
        }
        out.push(Line::from(spans));

        if is_new && idx == last_idx && !attach_new_inline {
            let badge_indent = " ".repeat(full_width.saturating_sub(4) / 2);
            let mut badge_spans = Vec::with_capacity(5);
            if !badge_indent.is_empty() {
                badge_spans.push(Span::raw(badge_indent));
            }
            badge_spans.extend(rainbow_new_badge_spans(phase));
            out.push(Line::from(badge_spans));
        }
    }

    out
}
