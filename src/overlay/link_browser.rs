//! `/open` (`Alt+O`) interactive link browser overlay extracting safe URLs and Markdown
//! links from the transcript (`LinkBrowserOverlay`).

use super::{SelectionStep, filter::FilterInput};
use crate::{
    app::TranscriptEntry,
    render::parse_markdown_link,
    tsp::{is_unicode_bidi_control, sanitize_single_line},
};

/// Maximum links indexed by [`LinkBrowserOverlay`] (`CS-37`).
pub const MAX_LINK_BROWSER_ITEMS: usize = 256;

/// One safe link extracted from the session transcript.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedLink {
    pub index: usize,
    pub tag: String,
    pub label: String,
    pub url: String,
    pub scheme: String,
    pub entry_index: usize,
}

/// Interactive `/open` link browser overlay.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LinkBrowserOverlay {
    links: Vec<ExtractedLink>,
    filter: FilterInput,
    selected: usize,
}

impl LinkBrowserOverlay {
    /// Extract all safe links from `transcript` (newest first, deduplicated by URL).
    pub fn from_transcript(transcript: &[TranscriptEntry]) -> Self {
        let mut links = Vec::new();
        let mut seen = Vec::new();

        for (entry_index, entry) in transcript.iter().enumerate().rev() {
            let text = match entry {
                TranscriptEntry::Assistant { text, .. } | TranscriptEntry::User { text } => {
                    text.as_str()
                }
                TranscriptEntry::Notice { message, .. } => message.as_str(),
                TranscriptEntry::Tool(_) => continue,
            };
            for (label, url) in extract_safe_links(text) {
                if links.len() >= MAX_LINK_BROWSER_ITEMS {
                    break;
                }
                if seen.iter().any(|existing| existing == &url) {
                    continue;
                }
                seen.push(url.clone());
                let scheme = url
                    .split_once(':')
                    .map_or_else(String::new, |(lhs, _)| lhs.to_ascii_lowercase());
                let index = links.len() + 1;
                let tag = index_to_tag(links.len());
                let display_label = if label.trim().is_empty() {
                    sanitize_single_line(&url)
                } else {
                    sanitize_single_line(&label)
                };
                links.push(ExtractedLink {
                    index,
                    tag,
                    label: display_label,
                    url,
                    scheme,
                    entry_index,
                });
            }
        }

        Self {
            links,
            filter: FilterInput::default(),
            selected: 0,
        }
    }

    pub fn filter(&self) -> &FilterInput {
        &self.filter
    }

    pub(crate) fn edit_filter(&mut self, edit: impl FnOnce(&mut FilterInput)) {
        edit(&mut self.filter);
        self.selected = 0;
    }

    pub fn total(&self) -> usize {
        self.links.len()
    }

    pub fn is_empty(&self) -> bool {
        self.links.is_empty()
    }

    pub fn visible(&self) -> Vec<&ExtractedLink> {
        self.links
            .iter()
            .filter(|link| {
                self.filter.matches([
                    link.tag.as_str(),
                    link.label.as_str(),
                    link.url.as_str(),
                    link.scheme.as_str(),
                ])
            })
            .collect()
    }

    pub fn selected_index(&self) -> usize {
        let len = self.visible().len();
        self.selected.min(len.saturating_sub(1))
    }

    pub fn selected(&self) -> Option<&ExtractedLink> {
        self.visible().into_iter().nth(self.selected_index())
    }

    /// Look up a link by its short tag hint (e.g. `"a"`, `"b"`, or 1-based number `"1"`).
    pub fn find_by_tag(&self, tag: &str) -> Option<&ExtractedLink> {
        let trimmed = tag.trim();
        self.links.iter().find(|link| {
            link.tag.eq_ignore_ascii_case(trimmed) || link.index.to_string() == trimmed
        })
    }

    pub(crate) fn move_selection(&mut self, step: SelectionStep) {
        self.selected = step.apply(self.selected, self.visible().len());
    }
}

/// Extract safe Markdown `[label](url)` and bare `https://` / `http://` / `file://` / `local://`
/// links from `text`, rejecting control chars and unsafe schemes (`javascript:`, `data:`, etc.).
pub(crate) fn extract_safe_links(text: &str) -> Vec<(String, String)> {
    let mut results = Vec::new();
    let mut covered_ranges: Vec<(usize, usize)> = Vec::new();
    let mut scan = 0usize;

    // 1. Markdown `[label](url)` links (reuses `parse_markdown_link` for balanced parens and
    //    rejecting `[` / `]` inside labels per `CS-85`).
    while let Some(rel_open) = text.get(scan..).and_then(|rest| rest.find('[')) {
        let open_bracket = scan.saturating_add(rel_open);
        if let Some(rest) = text.get(open_bracket..) {
            if let Some((label, raw_url, consumed)) = parse_markdown_link(rest) {
                let end = open_bracket.saturating_add(consumed);
                covered_ranges.push((open_bracket, end));
                let url = raw_url.trim();
                if is_safe_link_url(url) {
                    results.push((label.to_owned(), url.to_owned()));
                }
                scan = end;
                continue;
            }
        }
        scan = open_bracket.saturating_add(1);
    }

    // 2. Bare URLs outside captured Markdown link spans (preserving balanced trailing `)` such as
    //    Wikipedia URLs).
    let mut offset = 0usize;
    for raw_token in text.split_whitespace() {
        let Some(rel) = text.get(offset..).and_then(|rest| rest.find(raw_token)) else {
            break;
        };
        let tok_start = offset.saturating_add(rel);
        let tok_end = tok_start.saturating_add(raw_token.len());
        offset = tok_end;
        if covered_ranges
            .iter()
            .any(|&(start, end)| tok_start < end && tok_end > start)
        {
            continue;
        }
        let stripped = trim_bare_url_token(raw_token);
        if is_safe_link_url(stripped) && !results.iter().any(|(_, existing)| existing == stripped) {
            results.push((String::new(), stripped.to_owned()));
        }
    }

    results
}

/// Strip surrounding wrapper punctuation from a bare URL token while keeping balanced parentheses
/// that belong to the URL itself (e.g. `https://en.wikipedia.org/wiki/Rust_(programming_language)`).
fn trim_bare_url_token(token: &str) -> &str {
    let mut out = token.trim_start_matches(['(', '[', '<', '"', '\'', ',', ';']);
    loop {
        let trimmed = out.trim_end_matches([']', '>', ',', '.', ';', '"', '\'']);
        out = trimmed;
        if let Some(without_paren) = out.strip_suffix(')') {
            let opens = out.chars().filter(|&ch| ch == '(').count();
            let closes = out.chars().filter(|&ch| ch == ')').count();
            if closes > opens {
                out = without_paren;
                continue;
            }
        }
        break;
    }
    out
}

fn is_safe_link_url(url: &str) -> bool {
    if url.is_empty() || url.len() > 2_048 {
        return false;
    }
    if url
        .chars()
        .any(|ch| ch.is_control() || ch.is_whitespace() || is_unicode_bidi_control(ch))
    {
        return false;
    }
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    if rest.is_empty() {
        return false;
    }
    matches!(
        scheme.to_ascii_lowercase().as_str(),
        "https" | "http" | "file" | "local" | "oms"
    )
}

fn index_to_tag(zero_idx: usize) -> String {
    let letters: &[u8; 26] = b"abcdefghijklmnopqrstuvwxyz";
    if zero_idx < 26 {
        let ch = letters.get(zero_idx).copied().unwrap_or(b'a') as char;
        ch.to_string()
    } else {
        let hi = letters
            .get((zero_idx / 26).saturating_sub(1) % 26)
            .copied()
            .unwrap_or(b'a') as char;
        let lo = letters.get(zero_idx % 26).copied().unwrap_or(b'a') as char;
        format!("{hi}{lo}")
    }
}
