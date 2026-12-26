//! Sanitized, byte-bounded version update notice banner (`modes/interactive/update-notice.tsx`).

use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};
use unicode_width::UnicodeWidthStr;

use crate::{
    theme::OmsTheme,
    tsp::{is_unicode_bidi_control, sanitize_single_line},
};

/// Maximum UTF-8 bytes retained for a version string inside [`UpdateNoticeBanner`] (`CS-37`).
pub const MAX_UPDATE_VERSION_BYTES: usize = 64;

/// Maximum UTF-8 bytes retained for the suggested update command (`CS-37`).
pub const MAX_UPDATE_COMMAND_BYTES: usize = 128;

/// Maximum UTF-8 bytes retained for the optional release summary (`CS-37`).
pub const MAX_UPDATE_SUMMARY_BYTES: usize = 256;

/// Default CLI command displayed inside the update notice banner.
pub const DEFAULT_UPDATE_COMMAND: &str = "oms update";

/// Sanitized, bounded "new version available" banner rendered in the transcript or welcome area.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateNoticeBanner {
    current_version: Option<String>,
    latest_version: String,
    update_command: String,
    summary: Option<String>,
}

impl UpdateNoticeBanner {
    /// Construct an update notice banner for `latest_version`, sanitizing terminal escape sequences
    /// and enforcing strict byte caps (`CS-37`, `CS-55`).
    pub fn new(latest_version: &str) -> Self {
        Self {
            current_version: None,
            latest_version: sanitize_banner_field(latest_version, MAX_UPDATE_VERSION_BYTES),
            update_command: DEFAULT_UPDATE_COMMAND.to_owned(),
            summary: None,
        }
    }

    /// Attach the currently installed version so identical versions suppress the banner.
    pub fn with_current_version(mut self, current_version: &str) -> Self {
        let clean = sanitize_banner_field(current_version, MAX_UPDATE_VERSION_BYTES);
        self.current_version = (!clean.is_empty()).then_some(clean);
        self
    }

    /// Override the displayed upgrade command (sanitized and bounded).
    pub fn with_update_command(mut self, command: &str) -> Self {
        let clean = sanitize_banner_field(command, MAX_UPDATE_COMMAND_BYTES);
        self.update_command = if clean.is_empty() {
            DEFAULT_UPDATE_COMMAND.to_owned()
        } else {
            clean
        };
        self
    }

    /// Attach an optional one-line release summary (sanitized and bounded).
    pub fn with_summary(mut self, summary: &str) -> Self {
        let clean = sanitize_banner_field(summary, MAX_UPDATE_SUMMARY_BYTES);
        self.summary = (!clean.is_empty()).then_some(clean);
        self
    }

    /// Sanitized target version string.
    pub fn latest_version(&self) -> &str {
        &self.latest_version
    }

    /// Sanitized current version string, if provided.
    pub fn current_version(&self) -> Option<&str> {
        self.current_version.as_deref()
    }

    /// Sanitized update command string.
    pub fn update_command(&self) -> &str {
        &self.update_command
    }

    /// Optional sanitized one-line release summary.
    pub fn summary(&self) -> Option<&str> {
        self.summary.as_deref()
    }

    /// Whether the notice should be rendered (non-empty latest version differing from current).
    pub fn is_actionable(&self) -> bool {
        if self.latest_version.is_empty() {
            return false;
        }
        match &self.current_version {
            Some(current) => normalize_version(current) != normalize_version(&self.latest_version),
            None => true,
        }
    }

    /// Render the update notice banner bounded by `width` columns using warning horizontal rules.
    pub fn render_lines(&self, theme: &OmsTheme, width: usize) -> Vec<Line<'static>> {
        if !self.is_actionable() || width < 12 {
            return Vec::new();
        }

        let rule_glyph = theme.symbols().box_round.horizontal;
        let rule_style = Style::default().fg(theme.warning.to_ratatui());
        let title_style = Style::default()
            .fg(theme.warning.to_ratatui())
            .add_modifier(Modifier::BOLD);
        let muted_style = Style::default().fg(theme.muted.to_ratatui());
        let accent_style = Style::default().fg(theme.accent.to_ratatui());

        let rule = Line::from(Span::styled(rule_glyph.repeat(width), rule_style));
        let inner_width = width.saturating_sub(2);
        let version_display = format_version_tag(&self.latest_version);

        let mut lines = Vec::with_capacity(5);
        lines.push(rule.clone());
        lines.push(Line::from(vec![
            Span::raw(" "),
            Span::styled(
                truncate_to_columns("Update Available", inner_width),
                title_style,
            ),
        ]));

        let prefix = match &self.current_version {
            Some(current) => format!(
                "New version {version_display} is available (current {}). Run: ",
                format_version_tag(current)
            ),
            None => format!("New version {version_display} is available. Run: "),
        };
        let prefix_cols = UnicodeWidthStr::width(prefix.as_str());
        let cmd_room = inner_width.saturating_sub(prefix_cols);
        if cmd_room >= 4 {
            let cmd_fit = truncate_to_columns(&self.update_command, cmd_room);
            lines.push(Line::from(vec![
                Span::raw(" "),
                Span::styled(prefix, muted_style),
                Span::styled(cmd_fit, accent_style),
            ]));
        } else {
            lines.push(Line::from(vec![
                Span::raw(" "),
                Span::styled(truncate_to_columns(&prefix, inner_width), muted_style),
            ]));
            lines.push(Line::from(vec![
                Span::raw(" "),
                Span::styled(
                    truncate_to_columns(&self.update_command, inner_width),
                    accent_style,
                ),
            ]));
        }

        if let Some(summary) = &self.summary {
            lines.push(Line::from(vec![
                Span::raw(" "),
                Span::styled(truncate_to_columns(summary, inner_width), muted_style),
            ]));
        }

        lines.push(rule);
        lines
    }
}

fn sanitize_banner_field(raw: &str, max_bytes: usize) -> String {
    let cleaned = sanitize_single_line(raw);
    let filtered: String = cleaned
        .chars()
        .filter(|&ch| !ch.is_control() && !is_unicode_bidi_control(ch))
        .collect();
    truncate_utf8(filtered.trim(), max_bytes)
}

fn normalize_version(version: &str) -> &str {
    version.trim().trim_start_matches(['v', 'V'])
}

fn format_version_tag(version: &str) -> String {
    let bare = normalize_version(version);
    format!("v{bare}")
}

fn truncate_utf8(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end = end.saturating_sub(1);
    }
    text.get(..end).unwrap_or("").to_owned()
}

fn truncate_to_columns(text: &str, max_cols: usize) -> String {
    if max_cols == 0 {
        return String::new();
    }
    if UnicodeWidthStr::width(text) <= max_cols {
        return text.to_owned();
    }
    let mut out = String::new();
    let mut cols = 0usize;
    let budget = max_cols.saturating_sub(1);
    for ch in text.chars() {
        let mut buf = [0_u8; 4];
        let width = UnicodeWidthStr::width(ch.encode_utf8(&mut buf));
        if cols.saturating_add(width) > budget {
            break;
        }
        out.push(ch);
        cols = cols.saturating_add(width);
    }
    if max_cols >= 2 {
        out.push('…');
    }
    out
}
