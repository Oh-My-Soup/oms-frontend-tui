//! Pure-Rust magic-keyword prose detection and HSL gradient composer highlighting
//! (`ui/composer/magic-keywords.ts`, `session/magic-keywords.ts`).

use ratatui::{
    style::{Modifier, Style},
    text::Span,
};

use super::prose_mask::mask_non_prose;
use crate::{
    theme::RgbColor,
    tsp::{sanitize_single_line, sanitize_terminal_text},
};

/// Maximum configured magic keywords retained by a [`MagicKeywordHighlighter`] (`CS-37`).
pub const MAX_MAGIC_KEYWORDS: usize = 64;

/// Maximum keyword matches emitted for a single draft scan (`CS-37`).
pub const MAX_MAGIC_KEYWORD_MATCHES: usize = 256;

/// Animation sweep period across a magic keyword in milliseconds (`magic-keywords.ts`).
pub const MAGIC_KEYWORD_PERIOD_MS: u64 = 1_800;

/// Gradient saturation used when painting magic keyword letters (90%).
const MAGIC_KEYWORD_SATURATION: f64 = 0.90;

/// Built-in magic keyword identifiers in canonical order.
pub const BUILTIN_MAGIC_KEYWORD_WORDS: &[&str] = &[
    "ultrathink",
    "chillax",
    "orchestrate",
    "workflowz",
    "jevify",
];

/// Configuration for one glowing standalone prose magic keyword.
#[derive(Debug, Clone, PartialEq)]
pub struct MagicKeywordSpec {
    pub id: String,
    pub word: String,
    /// HSL hue sweep `(from_deg, to_deg)`; `to_deg` may exceed 360 to wrap through red.
    pub hue_range: (f64, f64),
    /// HSL lightness sweep `(from_ratio, to_ratio)` in `[0.0, 1.0]`.
    pub lightness_range: (f64, f64),
    pub enabled: bool,
}

impl MagicKeywordSpec {
    /// Construct an enabled magic keyword specification.
    pub fn new(
        id: impl Into<String>,
        word: impl Into<String>,
        hue_range: (f64, f64),
        lightness_range: (f64, f64),
    ) -> Self {
        Self {
            id: sanitize_single_line(&id.into()),
            word: sanitize_single_line(&word.into()),
            hue_range,
            lightness_range,
            enabled: true,
        }
    }

    /// Compute the RGB color for character `char_index` out of `char_count` at animation `sweep_offset`.
    #[expect(
        clippy::cast_precision_loss,
        reason = "keyword lengths are small word counts well below 2^52"
    )]
    pub fn color_at(&self, char_index: usize, char_count: usize, sweep_offset: f64) -> RgbColor {
        let total = char_count.max(1) as f64;
        let offset = (char_index as f64 / total + sweep_offset.rem_euclid(1.0)).rem_euclid(1.0);
        let hue =
            (self.hue_range.0 + offset * (self.hue_range.1 - self.hue_range.0)).rem_euclid(360.0);
        let lightness = (self.lightness_range.0
            + offset * (self.lightness_range.1 - self.lightness_range.0))
            .clamp(0.0, 1.0);
        RgbColor::from_hsl(hue, MAGIC_KEYWORD_SATURATION, lightness)
    }
}

/// One detected standalone prose match of a magic keyword.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MagicKeywordMatch {
    pub keyword_id: String,
    pub word: String,
    pub byte_start: usize,
    pub byte_end: usize,
}

/// Pure-Rust magic-keyword detector and per-character HSL gradient highlighter.
///
/// Only matches standalone case-sensitive words standing in prose — never inside fenced code
/// blocks, inline backtick spans, HTML/XML sections, identifiers, paths, `foo::word`, `word.ext`,
/// or `word()` function calls.
#[derive(Debug, Clone, PartialEq)]
pub struct MagicKeywordHighlighter {
    enabled: bool,
    keywords: Vec<MagicKeywordSpec>,
}

impl Default for MagicKeywordHighlighter {
    fn default() -> Self {
        Self::new()
    }
}

impl MagicKeywordHighlighter {
    /// Construct a highlighter populated with all 5 built-in magic keywords enabled.
    pub fn new() -> Self {
        Self {
            enabled: true,
            keywords: vec![
                MagicKeywordSpec::new("ultrathink", "ultrathink", (0.0, 330.0), (0.62, 0.62)),
                MagicKeywordSpec::new("chillax", "chillax", (180.0, 235.0), (0.62, 0.45)),
                MagicKeywordSpec::new("orchestrate", "orchestrate", (150.0, 280.0), (0.62, 0.62)),
                MagicKeywordSpec::new("workflow", "workflowz", (30.0, 150.0), (0.62, 0.62)),
                MagicKeywordSpec::new("jevify", "jevify", (300.0, 420.0), (0.62, 0.62)),
            ],
        }
    }

    /// Construct a highlighter with a custom bounded keyword list (`CS-37`, `CS-55`).
    pub fn with_keywords(specs: Vec<MagicKeywordSpec>) -> Self {
        let mut clean = Vec::with_capacity(specs.len().min(MAX_MAGIC_KEYWORDS));
        for mut spec in specs {
            if clean.len() >= MAX_MAGIC_KEYWORDS {
                break;
            }
            spec.id = sanitize_single_line(&spec.id);
            spec.word = sanitize_single_line(&spec.word);
            if !spec.id.is_empty() && !spec.word.is_empty() {
                clean.push(spec);
            }
        }
        Self {
            enabled: true,
            keywords: clean,
        }
    }

    /// Whether global magic-keyword highlighting is enabled.
    pub const fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Toggle global magic-keyword highlighting.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    /// Toggle a single keyword by `id` or `word`. Returns `true` if found.
    pub fn set_keyword_enabled(&mut self, id_or_word: &str, enabled: bool) -> bool {
        let mut updated = false;
        for spec in &mut self.keywords {
            if spec.id == id_or_word || spec.word == id_or_word {
                spec.enabled = enabled;
                updated = true;
            }
        }
        updated
    }

    /// Registered keyword specifications.
    pub fn keywords(&self) -> &[MagicKeywordSpec] {
        &self.keywords
    }

    /// Whether `word` matches any registered magic keyword (used by spelling to avoid flagging them).
    pub fn is_magic_keyword(&self, word: &str) -> bool {
        self.keywords.iter().any(|spec| spec.word == word)
    }

    /// Whether `text` contains `word` as standalone prose (respecting code/markup masking).
    pub fn contains_in_prose(&self, text: &str, word: &str) -> bool {
        if word.is_empty() || !text.contains(word) {
            return false;
        }
        let masked = mask_non_prose(text);
        !find_prose_occurrences(&masked, word, 1).is_empty()
    }

    /// Detect all enabled standalone magic keyword occurrences in `text`, ordered by `byte_start`.
    pub fn detect(&self, text: &str) -> Vec<MagicKeywordMatch> {
        if !self.enabled || text.is_empty() {
            return Vec::new();
        }
        let active: Vec<&MagicKeywordSpec> = self
            .keywords
            .iter()
            .filter(|spec| spec.enabled && !spec.word.is_empty() && text.contains(&spec.word))
            .collect();
        if active.is_empty() {
            return Vec::new();
        }

        let masked = mask_non_prose(text);
        let mut matches = Vec::new();
        for spec in active {
            let remaining = MAX_MAGIC_KEYWORD_MATCHES.saturating_sub(matches.len());
            if remaining == 0 {
                break;
            }
            for (byte_start, byte_end) in find_prose_occurrences(&masked, &spec.word, remaining) {
                matches.push(MagicKeywordMatch {
                    keyword_id: spec.id.clone(),
                    word: spec.word.clone(),
                    byte_start,
                    byte_end,
                });
            }
        }

        matches.sort_by_key(|entry| (entry.byte_start, entry.byte_end));
        dedup_overlapping_matches(&mut matches);
        matches
    }

    /// Highlight a single composer line into styled `ratatui::text::Span`s, sanitizing untrusted
    /// text via `oms_sdk::sanitize_terminal_text` (`CS-55`) before rendering.
    ///
    /// When `animate` is `false` (reduced/no motion), the gradient stays stationary at `sweep_offset = 0.0`.
    pub fn highlight_line(
        &self,
        raw_text: &str,
        base_style: Style,
        sweep_offset: f64,
        animate: bool,
    ) -> Vec<Span<'static>> {
        let clean = sanitize_terminal_text(raw_text);
        let matches = self.detect(&clean);
        if matches.is_empty() {
            return if clean.is_empty() {
                Vec::new()
            } else {
                vec![Span::styled(clean, base_style)]
            };
        }

        let effective_offset = if animate { sweep_offset } else { 0.0 };
        let mut spans = Vec::new();
        let mut cursor = 0usize;

        for hit in matches {
            if hit.byte_start < cursor || hit.byte_end > clean.len() {
                continue;
            }
            if hit.byte_start > cursor {
                if let Some(plain) = clean.get(cursor..hit.byte_start) {
                    spans.push(Span::styled(plain.to_owned(), base_style));
                }
            }
            let Some(segment) = clean.get(hit.byte_start..hit.byte_end) else {
                continue;
            };
            if let Some(spec) = self.keywords.iter().find(|spec| spec.id == hit.keyword_id) {
                let char_count = segment.chars().count();
                for (char_idx, ch) in segment.chars().enumerate() {
                    let color = spec.color_at(char_idx, char_count, effective_offset);
                    spans.push(Span::styled(
                        ch.to_string(),
                        base_style
                            .fg(color.to_ratatui())
                            .add_modifier(Modifier::BOLD),
                    ));
                }
            } else {
                spans.push(Span::styled(segment.to_owned(), base_style));
            }
            cursor = hit.byte_end;
        }

        if cursor < clean.len() {
            if let Some(tail) = clean.get(cursor..) {
                spans.push(Span::styled(tail.to_owned(), base_style));
            }
        }
        spans
    }
}

fn find_prose_occurrences(masked: &str, word: &str, limit: usize) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    let mut offset = 0usize;
    while found.len() < limit {
        let Some(slice) = masked.get(offset..) else {
            break;
        };
        let Some(rel) = slice.find(word) else {
            break;
        };
        let start = offset.saturating_add(rel);
        let end = start.saturating_add(word.len());
        if has_valid_prose_boundaries(masked, start, end) {
            found.push((start, end));
        }
        offset = start.saturating_add(word.chars().next().map_or(1, char::len_utf8));
    }
    found
}

fn has_valid_prose_boundaries(masked: &str, start: usize, end: usize) -> bool {
    let before = masked.get(..start).unwrap_or("");
    let after = masked.get(end..).unwrap_or("");

    if before.ends_with("::") {
        return false;
    }
    if let Some(prev_ch) = before.chars().next_back() {
        if prev_ch.is_alphanumeric() || matches!(prev_ch, '_' | '.' | '/' | '\\' | '-') {
            return false;
        }
    }

    let mut after_chars = after.chars();
    if let Some(next_ch) = after_chars.next() {
        if next_ch.is_alphanumeric() || matches!(next_ch, '_' | '/' | '\\' | '-' | '(') {
            return false;
        }
        if next_ch == '.' {
            if let Some(after_dot) = after_chars.next() {
                if after_dot.is_alphanumeric() || matches!(after_dot, '_' | '-') {
                    return false;
                }
            }
        }
    }
    true
}

fn dedup_overlapping_matches(matches: &mut Vec<MagicKeywordMatch>) {
    let mut kept: Vec<MagicKeywordMatch> = Vec::with_capacity(matches.len());
    for entry in matches.drain(..) {
        if let Some(last) = kept.last() {
            if entry.byte_start < last.byte_end {
                continue;
            }
        }
        kept.push(entry);
    }
    *matches = kept;
}
