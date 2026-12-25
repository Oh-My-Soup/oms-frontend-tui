//! `/copy [code|cmd|link]` extractor overlay extracting fenced code blocks, shell commands,
//! and safe links from the session transcript (`CopyExtractorOverlay`).

use super::{SelectionStep, filter::FilterInput};
use crate::{app::TranscriptEntry, tsp::sanitize_single_line};

/// Maximum extracted copy targets held by [`CopyExtractorOverlay`] (`CS-37`).
pub const MAX_COPY_ITEMS: usize = 256;

/// Target filter category for `/copy [code|cmd|link]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CopyExtractKind {
    #[default]
    All,
    Code,
    Command,
    Link,
}

impl CopyExtractKind {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "all" | "picker" => Some(Self::All),
            "code" | "blocks" => Some(Self::Code),
            "cmd" | "command" | "commands" | "shell" => Some(Self::Command),
            "link" | "links" | "url" | "urls" => Some(Self::Link),
            _ => None,
        }
    }

    pub const fn cycle_next(self) -> Self {
        match self {
            Self::All => Self::Code,
            Self::Code => Self::Command,
            Self::Command => Self::Link,
            Self::Link => Self::All,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Code => "code",
            Self::Command => "cmd",
            Self::Link => "link",
        }
    }
}

/// One extractable copy item (fenced code block, shell command, or URL).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedCopyItem {
    pub kind: CopyExtractKind,
    pub label: String,
    pub language: Option<String>,
    pub content: String,
    pub entry_index: usize,
}

/// Interactive `/copy [code|cmd|link]` extractor overlay.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CopyExtractorOverlay {
    items: Vec<ExtractedCopyItem>,
    kind_filter: CopyExtractKind,
    filter: FilterInput,
    selected: usize,
}

impl CopyExtractorOverlay {
    /// Extract code blocks, shell commands, and links from `transcript` (newest first).
    pub fn from_transcript(transcript: &[TranscriptEntry], initial_kind: CopyExtractKind) -> Self {
        let mut items = Vec::new();
        for (entry_index, entry) in transcript.iter().enumerate().rev() {
            if items.len() >= MAX_COPY_ITEMS {
                break;
            }
            match entry {
                TranscriptEntry::Assistant { text, .. } => {
                    extract_fenced_blocks(text, entry_index, &mut items);
                    extract_links_from_text(text, entry_index, &mut items);
                }
                TranscriptEntry::Tool(tool) => {
                    let name_low = tool.tool_name.to_ascii_lowercase();
                    if matches!(
                        name_low.as_str(),
                        "shell" | "bash" | "exec" | "run_command" | "ssh"
                    ) {
                        if let Some(cmd) = extract_shell_command(tool) {
                            push_bounded(
                                &mut items,
                                ExtractedCopyItem {
                                    kind: CopyExtractKind::Command,
                                    label: sanitize_single_line(&cmd),
                                    language: Some("sh".to_owned()),
                                    content: cmd,
                                    entry_index,
                                },
                            );
                        }
                    }
                }
                TranscriptEntry::User { text } => {
                    extract_links_from_text(text, entry_index, &mut items);
                }
                TranscriptEntry::Notice { .. } => {}
            }
        }
        Self {
            items,
            kind_filter: initial_kind,
            filter: FilterInput::default(),
            selected: 0,
        }
    }

    pub const fn kind_filter(&self) -> CopyExtractKind {
        self.kind_filter
    }

    pub fn cycle_kind_filter(&mut self) {
        self.kind_filter = self.kind_filter.cycle_next();
        self.selected = 0;
    }

    pub fn set_kind_filter(&mut self, kind: CopyExtractKind) {
        self.kind_filter = kind;
        self.selected = 0;
    }

    pub fn filter(&self) -> &FilterInput {
        &self.filter
    }

    pub(crate) fn edit_filter(&mut self, edit: impl FnOnce(&mut FilterInput)) {
        edit(&mut self.filter);
        self.selected = 0;
    }

    pub fn total(&self) -> usize {
        self.items.len()
    }

    pub fn visible(&self) -> Vec<&ExtractedCopyItem> {
        self.items
            .iter()
            .filter(|item| {
                let kind_ok =
                    self.kind_filter == CopyExtractKind::All || item.kind == self.kind_filter;
                kind_ok
                    && self.filter.matches([
                        item.kind.label(),
                        item.label.as_str(),
                        item.language.as_deref().unwrap_or(""),
                        item.content.as_str(),
                    ])
            })
            .collect()
    }

    pub fn selected_index(&self) -> usize {
        let len = self.visible().len();
        self.selected.min(len.saturating_sub(1))
    }

    pub fn selected(&self) -> Option<&ExtractedCopyItem> {
        self.visible().into_iter().nth(self.selected_index())
    }

    pub(crate) fn move_selection(&mut self, step: SelectionStep) {
        self.selected = step.apply(self.selected, self.visible().len());
    }
}

fn push_bounded(items: &mut Vec<ExtractedCopyItem>, item: ExtractedCopyItem) {
    if items.len() < MAX_COPY_ITEMS {
        items.push(item);
    }
}

fn extract_shell_command(tool: &crate::app::ToolExecutionView) -> Option<String> {
    for line in &tool.details_lines {
        if let Some((lhs, rhs)) = line.split_once(':') {
            let key = lhs.trim();
            if key.eq_ignore_ascii_case("command") || key.eq_ignore_ascii_case("cmd") {
                let cmd = rhs.trim().trim_matches('"');
                if !cmd.is_empty() {
                    return Some(cmd.to_owned());
                }
            }
        }
    }
    tool.terminal_summary
        .as_deref()
        .map(str::trim)
        .filter(|val| !val.is_empty() && *val != "completed" && *val != "failed")
        .map(str::to_owned)
}

fn extract_fenced_blocks(text: &str, entry_index: usize, out: &mut Vec<ExtractedCopyItem>) {
    let mut in_fence = false;
    let mut lang = String::new();
    let mut buf = Vec::new();

    for line in text.lines() {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix("```") {
            if in_fence {
                in_fence = false;
                let content = buf.join("\n");
                if !content.trim().is_empty() {
                    let is_shell = matches!(
                        lang.to_ascii_lowercase().as_str(),
                        "sh" | "bash" | "zsh" | "shell" | "console"
                    );
                    let kind = if is_shell {
                        CopyExtractKind::Command
                    } else {
                        CopyExtractKind::Code
                    };
                    let first_line = content
                        .lines()
                        .find(|row| !row.trim().is_empty())
                        .unwrap_or("");
                    push_bounded(
                        out,
                        ExtractedCopyItem {
                            kind,
                            label: sanitize_single_line(first_line),
                            language: (!lang.is_empty()).then(|| lang.clone()),
                            content,
                            entry_index,
                        },
                    );
                }
                buf.clear();
                lang.clear();
            } else {
                in_fence = true;
                let sanitized_rest = sanitize_single_line(rest);
                sanitized_rest
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .clone_into(&mut lang);
                buf.clear();
            }
        } else if in_fence {
            buf.push(line);
        }
    }
}

fn extract_links_from_text(text: &str, entry_index: usize, out: &mut Vec<ExtractedCopyItem>) {
    for (label, url) in super::link_browser::extract_safe_links(text) {
        push_bounded(
            out,
            ExtractedCopyItem {
                kind: CopyExtractKind::Link,
                label: if label.is_empty() {
                    sanitize_single_line(&url)
                } else {
                    sanitize_single_line(&label)
                },
                language: None,
                content: url,
                entry_index,
            },
        );
    }
}
