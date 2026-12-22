//! Composer Frame Shapes (all 8 upstream `oh-my-soup` shapes), Dynamic Mode Border Coloring,
//! Multi-line Cursor-Aware `ComposerEditor`, and `/` Slash-Command Completion Popup
//! (`styles/composer/shapes.ts`, `modes/interactive/border-color.ts`, `styles/composer/popup.ts`).

use ratatui::{
    style::Style,
    text::{Line, Span},
};
use serde::{Deserialize, Serialize};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::{
    status_bar::{StatusAttachment, StatusBarInput, render_status_bar},
    theme::{OmsTheme, RgbColor, SymbolPreset, ThinkingEffort},
    tsp::sanitize_terminal_text,
};

/// All 8 built-in `oh-my-soup` composer shapes (`packages/coding-agent/src/ui/styles/composer/shapes.ts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ComposerShapeId {
    #[default]
    Box,
    Band,
    Claude,
    Pi,
    Borderless,
    Rule,
    Field,
    Rail,
}

impl ComposerShapeId {
    /// All 8 built-in shapes in canonical order.
    pub const ALL: [Self; 8] = [
        Self::Box,
        Self::Band,
        Self::Claude,
        Self::Pi,
        Self::Borderless,
        Self::Rule,
        Self::Field,
        Self::Rail,
    ];

    /// Parse a shape ID string (`box`, `band`, `claude`, `pi`, `borderless`, `rule`, `field`, `rail`).
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "box" => Some(Self::Box),
            "band" => Some(Self::Band),
            "claude" => Some(Self::Claude),
            "pi" => Some(Self::Pi),
            "borderless" => Some(Self::Borderless),
            "rule" => Some(Self::Rule),
            "field" => Some(Self::Field),
            "rail" => Some(Self::Rail),
            _ => None,
        }
    }

    /// Canonical lowercase shape identifier.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Box => "box",
            Self::Band => "band",
            Self::Claude => "claude",
            Self::Pi => "pi",
            Self::Borderless => "borderless",
            Self::Rule => "rule",
            Self::Field => "field",
            Self::Rail => "rail",
        }
    }

    /// Short description shown in the `/shape` completion popup (`shapes.ts`).
    pub const fn description(self) -> &'static str {
        match self {
            Self::Box => "Status line embedded in top border, compact 2-line prompt",
            Self::Band => "Flush soft-capped status band above a curved prompt, no frame",
            Self::Claude => "Full-width horizontal rules above and below, status line at bottom",
            Self::Pi => "Framed horizontal rules with status line at bottom",
            Self::Borderless => "Clean prompt glyph with status line at bottom, no box borders",
            Self::Rule => "Single top rule with status docked onto it and below",
            Self::Field => "Filled one-row field with accent end caps",
            Self::Rail => "Filled one-row field anchored by a single accent rail",
        }
    }
}

/// Detected draft mode prefix (`!`, `$`, `/btw`, or normal prompt).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposerInputMode {
    Normal,
    Bash,
    Python,
    Btw,
}

impl ComposerInputMode {
    /// Detect the active input mode from the composer's draft text (`border-color.ts`).
    pub fn detect(draft: &str) -> Self {
        if draft.starts_with('!') {
            Self::Bash
        } else if draft.starts_with('$') {
            Self::Python
        } else if draft == "/btw" || draft.starts_with("/btw ") {
            Self::Btw
        } else {
            Self::Normal
        }
    }
}

/// Dynamic composer border color matching `packages/coding-agent/src/modes/interactive/border-color.ts`.
pub fn composer_border_color(
    theme: &OmsTheme,
    draft: &str,
    thinking_effort: ThinkingEffort,
) -> RgbColor {
    match ComposerInputMode::detect(draft) {
        ComposerInputMode::Bash => theme.bash_mode,
        ComposerInputMode::Python => theme.python_mode,
        ComposerInputMode::Btw => theme.btw_mode,
        ComposerInputMode::Normal => theme.thinking_color(thinking_effort),
    }
}

/// Built-in slash command metadata displayed in the `/` completion popup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlashCommandSpec {
    pub command: &'static str,
    pub unicode_glyph: &'static str,
    pub ascii_glyph: &'static str,
    pub description: &'static str,
    pub takes_sub_arg: bool,
}

/// Canonical built-in `/` slash commands.
pub const BUILTIN_SLASH_COMMANDS: &[SlashCommandSpec] = &[
    SlashCommandSpec {
        command: "/model",
        unicode_glyph: "🎛",
        ascii_glyph: "[M]",
        description: "Switch model or reasoning effort",
        takes_sub_arg: false,
    },
    SlashCommandSpec {
        command: "/shape",
        unicode_glyph: "🎛",
        ascii_glyph: "[S]",
        description: "Switch composer shape (box, band, claude, pi, borderless, rule, field, rail)",
        takes_sub_arg: true,
    },
    SlashCommandSpec {
        command: "/theme",
        unicode_glyph: "🎨",
        ascii_glyph: "[T]",
        description: "Switch color theme (dark, light, alabaster, amethyst)",
        takes_sub_arg: true,
    },
    SlashCommandSpec {
        command: "/plan",
        unicode_glyph: "🗺",
        ascii_glyph: "[P]",
        description: "Toggle structured planning mode",
        takes_sub_arg: false,
    },
    SlashCommandSpec {
        command: "/goal",
        unicode_glyph: "🎯",
        ascii_glyph: "[G]",
        description: "Set or inspect the active session goal",
        takes_sub_arg: false,
    },
    SlashCommandSpec {
        command: "/compact",
        unicode_glyph: "🗜",
        ascii_glyph: "[C]",
        description: "Compact conversation context window",
        takes_sub_arg: false,
    },
    SlashCommandSpec {
        command: "/clear",
        unicode_glyph: "🧹",
        ascii_glyph: "[X]",
        description: "Clear transcript and restore welcome card",
        takes_sub_arg: false,
    },
    SlashCommandSpec {
        command: "/expand",
        unicode_glyph: "⤢",
        ascii_glyph: "[+]",
        description: "Toggle expanded thinking and tool output (Ctrl+O)",
        takes_sub_arg: false,
    },
    SlashCommandSpec {
        command: "/tools",
        unicode_glyph: "🛠",
        ascii_glyph: "[#]",
        description: "Inspect active tools and capabilities",
        takes_sub_arg: false,
    },
    SlashCommandSpec {
        command: "/provider",
        unicode_glyph: "☁",
        ascii_glyph: "[V]",
        description: "List or switch active LLM provider (9 supported)",
        takes_sub_arg: false,
    },
    SlashCommandSpec {
        command: "/mode",
        unicode_glyph: "⚙",
        ascii_glyph: "[O]",
        description: "Switch agent mode (normal, plan, explore)",
        takes_sub_arg: false,
    },
    SlashCommandSpec {
        command: "/memory",
        unicode_glyph: "🧠",
        ascii_glyph: "[E]",
        description: "Inspect or recall Mnemopi cognitive memory",
        takes_sub_arg: false,
    },
    SlashCommandSpec {
        command: "/beads",
        unicode_glyph: "📿",
        ascii_glyph: "[B]",
        description: "Inspect Verus-verified Beads task DAG & ready frontier",
        takes_sub_arg: false,
    },
    SlashCommandSpec {
        command: "/board",
        unicode_glyph: "📋",
        ascii_glyph: "[D]",
        description: "Inspect governed blackboard state and dibs turf",
        takes_sub_arg: false,
    },
    SlashCommandSpec {
        command: "/doctor",
        unicode_glyph: "🩺",
        ascii_glyph: "[!]",
        description: "Run Verus kernel, confinement, provider, and tool health check",
        takes_sub_arg: false,
    },
    SlashCommandSpec {
        command: "/session",
        unicode_glyph: "🆔",
        ascii_glyph: "[I]",
        description: "Show session, branch, and lease epoch info",
        takes_sub_arg: false,
    },
    SlashCommandSpec {
        command: "/status",
        unicode_glyph: "📊",
        ascii_glyph: "[%]",
        description: "Show runtime status and token throughput",
        takes_sub_arg: false,
    },
    SlashCommandSpec {
        command: "/btw",
        unicode_glyph: "✎",
        ascii_glyph: "[?]",
        description: "Ask a side question without adding to context",
        takes_sub_arg: false,
    },
    SlashCommandSpec {
        command: "/help",
        unicode_glyph: "❓",
        ascii_glyph: "[H]",
        description: "Show available slash commands and keybindings",
        takes_sub_arg: false,
    },
    SlashCommandSpec {
        command: "/quit",
        unicode_glyph: "⏻",
        ascii_glyph: "[Q]",
        description: "Exit interactive session",
        takes_sub_arg: false,
    },
];

/// A single filtered item inside the `/` slash-command completion popup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PopupEntry {
    pub label: String,
    pub completion: String,
    pub unicode_glyph: &'static str,
    pub ascii_glyph: &'static str,
    pub description: String,
    pub opens_sub_options: bool,
}

/// Multi-line cursor-aware composer editor state with prompt history & live `/` popup filtering.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ComposerEditor {
    text: String,
    cursor_byte: usize,
    history: Vec<String>,
    history_index: Option<usize>,
    saved_draft: Option<(String, usize)>,
    popup_selected: usize,
    popup_dismissed: bool,
}

impl ComposerEditor {
    /// Construct an empty composer editor.
    pub fn new() -> Self {
        Self::default()
    }

    /// Current UTF-8 draft text.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Whether the draft is empty.
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Current byte offset of the caret within `text()`.
    pub fn cursor_byte(&self) -> usize {
        self.clamped_grapheme_boundary(self.cursor_byte)
    }

    /// Currently highlighted index inside the slash-command popup.
    pub fn popup_selected(&self) -> usize {
        self.popup_selected
    }

    /// Submitted prompt history entries.
    pub fn history(&self) -> &[String] {
        &self.history
    }

    /// Whether any text, history, or popup interaction has occurred.
    pub fn has_activity(&self) -> bool {
        !self.text.is_empty() || !self.history.is_empty() || self.popup_selected > 0
    }

    /// Replace the entire draft text and move the cursor to the end.
    pub fn set_text(&mut self, next: impl Into<String>) {
        self.text = next.into();
        self.cursor_byte = self.text.len();
        self.popup_selected = 0;
        self.popup_dismissed = false;
        self.detach_history();
    }

    /// Clear the current draft text and close any active popup.
    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor_byte = 0;
        self.popup_selected = 0;
        self.popup_dismissed = false;
        self.detach_history();
    }

    /// Insert a single Unicode scalar at the cursor position.
    pub fn insert_char(&mut self, ch: char) {
        let idx = self.clamped_grapheme_boundary(self.cursor_byte);
        self.text.insert(idx, ch);
        self.cursor_byte = idx + ch.len_utf8();
        self.popup_selected = 0;
        self.popup_dismissed = false;
        self.detach_history();
    }

    /// Insert a UTF-8 string slice at the cursor position.
    pub fn insert_str(&mut self, fragment: &str) {
        let idx = self.clamped_grapheme_boundary(self.cursor_byte);
        self.text.insert_str(idx, fragment);
        self.cursor_byte = idx + fragment.len();
        self.popup_selected = 0;
        self.popup_dismissed = false;
        self.detach_history();
    }

    /// Insert a newline (`\n`) at the cursor position (`Shift+Enter` / `Alt+Enter` / `Ctrl+J`).
    pub fn insert_newline(&mut self) {
        self.insert_char('\n');
    }

    /// Delete the extended grapheme cluster immediately before the cursor (`Backspace` / `Ctrl+H`).
    #[expect(
        clippy::string_slice,
        reason = "idx from clamped_grapheme_boundary is a char boundary within text"
    )]
    pub fn backspace(&mut self) {
        let idx = self.clamped_grapheme_boundary(self.cursor_byte);
        if idx == 0 {
            return;
        }
        if let Some((prev_idx, _)) = self.text[..idx].grapheme_indices(true).next_back() {
            self.text.drain(prev_idx..idx);
            self.cursor_byte = prev_idx;
            self.popup_selected = 0;
            self.popup_dismissed = false;
            self.detach_history();
        }
    }

    /// Delete the extended grapheme cluster under the cursor (`Delete` / `Ctrl+D`).
    #[expect(
        clippy::string_slice,
        reason = "idx from clamped_grapheme_boundary is a char boundary within text"
    )]
    pub fn delete_char(&mut self) {
        let idx = self.clamped_grapheme_boundary(self.cursor_byte);
        if let Some((_, grapheme)) = self.text[idx..].grapheme_indices(true).next() {
            let end = idx + grapheme.len();
            self.text.drain(idx..end);
            self.cursor_byte = idx;
            self.popup_selected = 0;
            self.detach_history();
        }
    }

    /// Delete the preceding word (or newline) before the cursor using Unicode grapheme clusters
    /// (`Ctrl+W` / `Ctrl+Backspace` / `Alt+Backspace`).
    #[expect(
        clippy::string_slice,
        reason = "idx from clamped_grapheme_boundary is a char boundary within text"
    )]
    #[expect(
        clippy::indexing_slicing,
        reason = "pos starts at graphemes.len(), only decreases, and is checked > 0 before pos - 1"
    )]
    pub fn delete_word_backward(&mut self) {
        let idx = self.clamped_grapheme_boundary(self.cursor_byte);
        if idx == 0 {
            return;
        }
        let graphemes: Vec<(usize, &str)> = self.text[..idx].grapheme_indices(true).collect();
        let mut pos = graphemes.len();
        if pos > 0 && is_newline_grapheme(graphemes[pos - 1].1) {
            pos -= 1;
        } else {
            while pos > 0 && is_inline_whitespace(graphemes[pos - 1].1) {
                pos -= 1;
            }
            while pos > 0
                && !is_newline_grapheme(graphemes[pos - 1].1)
                && !is_inline_whitespace(graphemes[pos - 1].1)
            {
                pos -= 1;
            }
        }
        let start = graphemes.get(pos).map_or(idx, |(byte_off, _)| *byte_off);
        if start < idx {
            self.text.drain(start..idx);
            self.cursor_byte = start;
            self.popup_selected = 0;
            self.popup_dismissed = false;
            self.detach_history();
        }
    }

    /// Kill from the cursor to the end of the current line (or join with the next line if already
    /// positioned on a newline), matching readline `Ctrl+K`.
    #[expect(
        clippy::string_slice,
        reason = "idx from clamped_grapheme_boundary is a char boundary within text"
    )]
    pub fn kill_to_end(&mut self) {
        let idx = self.clamped_grapheme_boundary(self.cursor_byte);
        if idx >= self.text.len() {
            return;
        }
        let end = if self.text[idx..].starts_with('\n') {
            idx + 1
        } else {
            self.text[idx..]
                .find('\n')
                .map_or(self.text.len(), |rel| idx + rel)
        };
        if end > idx {
            self.text.drain(idx..end);
            self.cursor_byte = idx;
            self.popup_selected = 0;
            self.popup_dismissed = false;
            self.detach_history();
        }
    }

    /// Move the cursor left by one extended grapheme cluster.
    #[expect(
        clippy::string_slice,
        reason = "idx from clamped_grapheme_boundary is a char boundary within text"
    )]
    pub fn move_left(&mut self) {
        let idx = self.clamped_grapheme_boundary(self.cursor_byte);
        if idx == 0 {
            return;
        }
        if let Some((prev_idx, _)) = self.text[..idx].grapheme_indices(true).next_back() {
            self.cursor_byte = prev_idx;
        }
    }

    /// Move the cursor right by one extended grapheme cluster.
    #[expect(
        clippy::string_slice,
        reason = "idx from clamped_grapheme_boundary is a char boundary within text"
    )]
    pub fn move_right(&mut self) {
        let idx = self.clamped_grapheme_boundary(self.cursor_byte);
        if let Some((_, grapheme)) = self.text[idx..].grapheme_indices(true).next() {
            self.cursor_byte = idx + grapheme.len();
        }
    }

    /// Move the cursor to the start of the current line.
    #[expect(
        clippy::string_slice,
        reason = "idx from clamped_grapheme_boundary is a char boundary within text"
    )]
    pub fn move_home(&mut self) {
        let idx = self.clamped_grapheme_boundary(self.cursor_byte);
        let line_start = self.text[..idx]
            .rfind('\n')
            .map_or(0, |newline| newline + 1);
        self.cursor_byte = line_start;
    }

    /// Move the cursor to the end of the current line.
    #[expect(
        clippy::string_slice,
        reason = "idx from clamped_grapheme_boundary is a char boundary within text"
    )]
    pub fn move_end(&mut self) {
        let idx = self.clamped_grapheme_boundary(self.cursor_byte);
        let line_end = self.text[idx..]
            .find('\n')
            .map_or(self.text.len(), |rel| idx + rel);
        self.cursor_byte = line_end;
    }

    /// Navigate backward in submitted prompt history, preserving any unsent draft on first entry.
    pub fn history_prev(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let next_idx = match self.history_index {
            None => {
                self.saved_draft = Some((self.text.clone(), self.cursor_byte()));
                self.history.len() - 1
            }
            Some(0) => 0,
            Some(i) => i - 1,
        };
        self.history_index = Some(next_idx);
        #[expect(
            clippy::indexing_slicing,
            reason = "history is non-empty, never shrinks, and next_idx is at most len - 1"
        )]
        let recalled = &self.history[next_idx];
        self.text.clone_from(recalled);
        self.cursor_byte = self.text.len();
        self.popup_selected = 0;
        self.popup_dismissed = false;
    }

    /// Navigate forward in submitted prompt history, restoring the saved draft when walking
    /// past the newest history entry.
    pub fn history_next(&mut self) {
        let Some(curr) = self.history_index else {
            return;
        };
        if curr + 1 < self.history.len() {
            let next = curr + 1;
            self.history_index = Some(next);
            #[expect(
                clippy::indexing_slicing,
                reason = "next < history.len() is checked above"
            )]
            let recalled = &self.history[next];
            self.text.clone_from(recalled);
            self.cursor_byte = self.text.len();
        } else {
            self.history_index = None;
            if let Some((draft, cursor)) = self.saved_draft.take() {
                self.text = draft;
                self.cursor_byte = self.clamped_grapheme_boundary(cursor);
            } else {
                self.text.clear();
                self.cursor_byte = 0;
            }
        }
        self.popup_selected = 0;
        self.popup_dismissed = false;
    }

    /// Consume and clear the current draft, recording non-empty text in history.
    pub fn take_submission(&mut self) -> String {
        let submitted = self.text.clone();
        if !submitted.trim().is_empty() {
            self.history.push(submitted.clone());
        }
        self.clear();
        submitted
    }

    /// Dismiss the active `/` popup (`Esc`).
    pub fn dismiss_popup(&mut self) {
        self.popup_dismissed = true;
    }

    /// Compute all live-filtered `/` popup entries for the current draft.
    pub fn matching_popup_items(&self) -> Vec<PopupEntry> {
        if self.popup_dismissed || !self.text.starts_with('/') || self.text.contains('\n') {
            return Vec::new();
        }

        let lower = self.text.to_ascii_lowercase();

        if let Some(arg) = lower.strip_prefix("/theme ") {
            let arg_trim = arg.trim();
            let themes = [
                ("dark", "Default oh-my-soup dark palette (#18181e)"),
                ("light", "Clean high-contrast daylight palette (#f8f8f8)"),
                (
                    "alabaster",
                    "Warm chiseled alabaster paper palette (#fdfcfb)",
                ),
                ("amethyst", "Deep violet crystal cave palette (#140f18)"),
            ];
            return themes
                .into_iter()
                .filter(|(name, _)| name.starts_with(arg_trim))
                .map(|(name, desc)| PopupEntry {
                    label: format!("/theme {name}"),
                    completion: format!("/theme {name}"),
                    unicode_glyph: "🎨",
                    ascii_glyph: "[T]",
                    description: desc.to_owned(),
                    opens_sub_options: false,
                })
                .collect();
        }

        if let Some(arg) = lower.strip_prefix("/shape ") {
            let arg_trim = arg.trim();
            return ComposerShapeId::ALL
                .into_iter()
                .filter(|shape| shape.as_str().starts_with(arg_trim))
                .map(|shape| PopupEntry {
                    label: format!("/shape {}", shape.as_str()),
                    completion: format!("/shape {}", shape.as_str()),
                    unicode_glyph: "🎛",
                    ascii_glyph: "[S]",
                    description: shape.description().to_owned(),
                    opens_sub_options: false,
                })
                .collect();
        }

        if lower.contains(' ') {
            return Vec::new();
        }

        BUILTIN_SLASH_COMMANDS
            .iter()
            .filter(|spec| spec.command.starts_with(&lower))
            .map(|spec| PopupEntry {
                label: spec.command.to_owned(),
                completion: if spec.takes_sub_arg {
                    format!("{} ", spec.command)
                } else {
                    spec.command.to_owned()
                },
                unicode_glyph: spec.unicode_glyph,
                ascii_glyph: spec.ascii_glyph,
                description: spec.description.to_owned(),
                opens_sub_options: spec.takes_sub_arg,
            })
            .collect()
    }

    /// Whether the `/` slash-command completion popup is currently visible.
    pub fn is_slash_popup_open(&self) -> bool {
        !self.matching_popup_items().is_empty()
    }

    /// Move selection up in the `/` popup (`Up` arrow).
    pub fn popup_up(&mut self) {
        let len = self.matching_popup_items().len();
        if len == 0 {
            return;
        }
        let cur = self.popup_selected.min(len - 1);
        self.popup_selected = if cur == 0 { len - 1 } else { cur - 1 };
    }

    /// Move selection down in the `/` popup (`Down` arrow).
    pub fn popup_down(&mut self) {
        let len = self.matching_popup_items().len();
        if len == 0 {
            return;
        }
        let cur = self.popup_selected.min(len - 1);
        self.popup_selected = (cur + 1) % len;
    }

    /// Autocomplete the highlighted `/` popup entry into the editor (`Tab`).
    pub fn popup_tab_complete(&mut self) -> bool {
        let items = self.matching_popup_items();
        if items.is_empty() {
            return false;
        }
        #[expect(
            clippy::indexing_slicing,
            reason = "items is non-empty and the index is capped at len - 1"
        )]
        let entry = &items[self.popup_selected.min(items.len() - 1)];
        self.text.clone_from(&entry.completion);
        self.cursor_byte = self.text.len();
        self.popup_selected = 0;
        self.detach_history();
        true
    }

    /// Accept the highlighted `/` popup entry on `Enter`:
    /// - If the highlighted entry opens sub-options (`/theme` or `/shape` without an argument),
    ///   expands into `"/theme "` / `"/shape "` and returns `None` so the sub-option picker opens.
    /// - Otherwise returns `Some(resolved_command)` and clears the composer!
    pub fn popup_enter_accept(&mut self) -> Option<String> {
        let items = self.matching_popup_items();
        if items.is_empty() {
            return None;
        }
        #[expect(
            clippy::indexing_slicing,
            reason = "items is non-empty and the index is capped at len - 1"
        )]
        let entry = &items[self.popup_selected.min(items.len() - 1)];
        if entry.opens_sub_options {
            self.text.clone_from(&entry.completion);
            self.cursor_byte = self.text.len();
            self.popup_selected = 0;
            self.detach_history();
            None
        } else {
            let cmd = entry.completion.clone();
            self.history.push(cmd.clone());
            self.clear();
            Some(cmd)
        }
    }

    fn detach_history(&mut self) {
        self.history_index = None;
        self.saved_draft = None;
    }

    fn clamped_grapheme_boundary(&self, idx: usize) -> usize {
        let clamped = idx.min(self.text.len());
        if clamped == 0 || clamped == self.text.len() {
            return clamped;
        }
        let mut last = 0usize;
        for (start, _) in self.text.grapheme_indices(true) {
            if start > clamped {
                break;
            }
            last = start;
            if start == clamped {
                return start;
            }
        }
        last
    }
}

fn is_newline_grapheme(grapheme: &str) -> bool {
    grapheme == "\n" || grapheme == "\r\n" || grapheme == "\r"
}

fn is_inline_whitespace(grapheme: &str) -> bool {
    !is_newline_grapheme(grapheme) && grapheme.chars().all(char::is_whitespace)
}

fn grapheme_width(grapheme: &str) -> usize {
    UnicodeWidthStr::width(grapheme)
}

/// Rendered composer lines plus optional `(col, row)` caret offset relative to the composer area.
#[derive(Debug, Clone)]
pub struct RenderedComposer {
    pub lines: Vec<Line<'static>>,
    pub cursor_pos: Option<(u16, u16)>,
}

/// Render the active composer shape (`Box`, `Band`, `Claude`, `Pi`, `Borderless`, `Rule`, `Field`, `Rail`)
/// along with its attached status bar and wrapped multi-line draft without height clipping.
pub fn render_composer(
    theme: &OmsTheme,
    shape: ComposerShapeId,
    editor: &ComposerEditor,
    status_input: &StatusBarInput<'_>,
    width: usize,
) -> RenderedComposer {
    render_composer_in_height(theme, shape, editor, status_input, width, None)
}

/// Render the active composer shape constrained to an optional `max_height` viewport.
///
/// Separates fixed top chrome lines, a caret-tracking scrollable window of wrapped draft body
/// rows, and fixed bottom chrome lines so tall multi-line drafts ALWAYS keep top/bottom chrome
/// visible and scroll the draft viewport to keep the caret visible with an accurately translated
/// `cursor_pos`.
pub fn render_composer_in_height(
    theme: &OmsTheme,
    shape: ComposerShapeId,
    editor: &ComposerEditor,
    status_input: &StatusBarInput<'_>,
    width: usize,
    max_height: Option<usize>,
) -> RenderedComposer {
    if width < 6 || max_height == Some(0) {
        return RenderedComposer {
            lines: Vec::new(),
            cursor_pos: None,
        };
    }

    let sym = theme.symbols();
    let box_g = sym.box_round;
    let raw_text = editor.text();
    let clean_text = sanitize_terminal_text(raw_text);
    #[expect(
        clippy::string_slice,
        reason = "raw_cursor is walked back to a char boundary within raw_text before slicing"
    )]
    let clean_cursor_byte = if clean_text.len() == raw_text.len() {
        editor.cursor_byte()
    } else {
        let mut raw_cursor = editor.cursor_byte().min(raw_text.len());
        while raw_cursor > 0 && !raw_text.is_char_boundary(raw_cursor) {
            raw_cursor -= 1;
        }
        sanitize_terminal_text(&raw_text[..raw_cursor])
            .len()
            .min(clean_text.len())
    };

    let border_rgb = composer_border_color(theme, &clean_text, status_input.thinking_effort);
    let mut status_in = status_input.clone();
    status_in.unused_gauge_color = border_rgb;

    let term_bg = theme.terminal_bg.to_ratatui();
    let border_style = Style::default().fg(border_rgb.to_ratatui()).bg(term_bg);
    let accent_style = Style::default().fg(theme.accent.to_ratatui()).bg(term_bg);
    let text_style = Style::default().fg(theme.text.to_ratatui()).bg(term_bg);
    let filled_bg = theme.selected_bg.to_ratatui();
    let surface_style = Style::default().fg(theme.text.to_ratatui()).bg(filled_bg);

    // Determine content width inside each shape's horizontal chrome (`shapes.ts`).
    let (content_width, text_col_offset): (usize, usize) = match shape {
        ComposerShapeId::Box => (width.saturating_sub(6).max(1), 3),
        ComposerShapeId::Band => (width.saturating_sub(3).max(1), 3),
        ComposerShapeId::Claude | ComposerShapeId::Borderless | ComposerShapeId::Rule => {
            (width.saturating_sub(2).max(1), 2)
        }
        ComposerShapeId::Pi => (width.saturating_sub(2).max(1), 1),
        ComposerShapeId::Field | ComposerShapeId::Rail => (width.saturating_sub(4).max(1), 2),
    };

    let (wrapped_rows, caret_row, caret_col) =
        wrap_editor_lines_with_cursor(&clean_text, clean_cursor_byte, content_width);

    // 1. Fixed top chrome lines
    let mut top_lines: Vec<Line<'static>> = Vec::new();
    match shape {
        ComposerShapeId::Box => {
            let left_edge = format!("{}{}{}", box_g.top_left, box_g.horizontal, box_g.horizontal);
            let right_edge = format!(
                "{}{}{}",
                box_g.horizontal, box_g.horizontal, box_g.top_right
            );
            let fill = width.saturating_sub(6);
            let status = render_status_bar(theme, &status_in, StatusAttachment::TopBorder, fill);
            let rem = fill.saturating_sub(status.width);

            let mut top_spans = Vec::with_capacity(status.spans.len() + 3);
            top_spans.push(Span::styled(left_edge, border_style));
            top_spans.extend(status.spans);
            if rem > 0 {
                top_spans.push(Span::styled(box_g.horizontal.repeat(rem), border_style));
            }
            top_spans.push(Span::styled(right_edge, border_style));
            top_lines.push(Line::from(top_spans));
        }
        ComposerShapeId::Band => {
            let status = render_status_bar(theme, &status_in, StatusAttachment::TopBand, width);
            top_lines.push(Line::from(status.spans));
        }
        ComposerShapeId::Claude | ComposerShapeId::Rule => {
            top_lines.push(render_top_rule_with_chip(
                theme,
                &status_in,
                border_style,
                width,
            ));
        }
        ComposerShapeId::Pi => {
            top_lines.push(Line::from(Span::styled(
                box_g.horizontal.repeat(width),
                border_style,
            )));
        }
        ComposerShapeId::Borderless | ComposerShapeId::Field | ComposerShapeId::Rail => {}
    }

    // 2. Fixed bottom chrome lines
    let mut bottom_lines: Vec<Line<'static>> = Vec::new();
    match shape {
        ComposerShapeId::Box | ComposerShapeId::Band => {}
        ComposerShapeId::Claude => {
            bottom_lines.push(Line::from(Span::styled(
                box_g.horizontal.repeat(width),
                border_style,
            )));
            let bottom = render_status_bar(theme, &status_in, StatusAttachment::BottomLeft, width);
            bottom_lines.push(Line::from(bottom.spans));
        }
        ComposerShapeId::Pi => {
            bottom_lines.push(Line::from(Span::styled(
                box_g.horizontal.repeat(width),
                border_style,
            )));
            let bottom = render_status_bar(theme, &status_in, StatusAttachment::BottomFull, width);
            bottom_lines.push(Line::from(bottom.spans));
        }
        ComposerShapeId::Borderless => {
            let bottom = render_status_bar(theme, &status_in, StatusAttachment::BottomFull, width);
            bottom_lines.push(Line::from(bottom.spans));
        }
        ComposerShapeId::Rule => {
            bottom_lines.push(Line::from(Span::styled(" ".repeat(width), text_style)));
            let bottom = render_status_bar(theme, &status_in, StatusAttachment::BottomLeft, width);
            bottom_lines.push(Line::from(bottom.spans));
        }
        ComposerShapeId::Field | ComposerShapeId::Rail => {
            bottom_lines.push(Line::from(Span::styled(" ".repeat(width), text_style)));
            let bottom = render_status_bar(theme, &status_in, StatusAttachment::BottomFull, width);
            bottom_lines.push(Line::from(bottom.spans));
        }
    }

    // 3. Compute caret-tracking visible draft window inside available height budget
    let (kept_top, kept_bottom, body_budget) = match max_height {
        None => (top_lines, bottom_lines, wrapped_rows.len().max(1)),
        Some(limit) => {
            let full_chrome = top_lines.len() + bottom_lines.len();
            if limit > full_chrome {
                (top_lines, bottom_lines, limit - full_chrome)
            } else {
                // Always keep at least 1 body row so the caret stays visible, then allocate
                // remaining chrome budget to top chrome and bottom status bar.
                let chrome_budget = limit.saturating_sub(1);
                let keep_top_n = top_lines.len().min(chrome_budget);
                let keep_bottom_n = bottom_lines.len().min(chrome_budget - keep_top_n);
                let kept_top = top_lines.into_iter().take(keep_top_n).collect();
                let drop_bottom = bottom_lines.len().saturating_sub(keep_bottom_n);
                let kept_bottom = bottom_lines.into_iter().skip(drop_bottom).collect();
                (kept_top, kept_bottom, 1)
            }
        }
    };

    let total_wrapped = wrapped_rows.len();
    let visible_start = if total_wrapped <= body_budget || caret_row < body_budget {
        0
    } else {
        (caret_row + 1 - body_budget).min(total_wrapped - body_budget)
    };
    let visible_end = (visible_start + body_budget).min(total_wrapped);
    #[expect(
        clippy::indexing_slicing,
        reason = "visible_start <= visible_end <= wrapped_rows.len() by the min() bounds above"
    )]
    let visible_slice = &wrapped_rows[visible_start..visible_end];
    let visible_count = visible_slice.len();

    let first_text_row_index = kept_top.len();
    let mut lines: Vec<Line<'static>> =
        Vec::with_capacity(kept_top.len() + visible_count + kept_bottom.len());
    lines.extend(kept_top);

    // 4. Render visible content rows
    for (rel_idx, (row_str, row_w)) in visible_slice.iter().enumerate() {
        let abs_idx = visible_start + rel_idx;
        let is_first_prompt_row = abs_idx == 0;
        let is_last_visible = rel_idx + 1 == visible_count;
        let pad = " ".repeat(content_width.saturating_sub(*row_w));

        match shape {
            ComposerShapeId::Box => {
                if is_last_visible {
                    // `shapes.ts` lines 234-239: merged bottom border `╰─ <text><pad> ─╯`
                    let left = format!("{}{} ", box_g.bottom_left, box_g.horizontal);
                    let right = format!(" {}{}", box_g.horizontal, box_g.bottom_right);
                    lines.push(Line::from(vec![
                        Span::styled(left, border_style),
                        Span::styled(format!("{row_str}{pad}"), text_style),
                        Span::styled(right, border_style),
                    ]));
                } else {
                    let left = format!("{}  ", box_g.vertical);
                    let right = format!("  {}", box_g.vertical);
                    lines.push(Line::from(vec![
                        Span::styled(left, border_style),
                        Span::styled(format!("{row_str}{pad}"), text_style),
                        Span::styled(right, border_style),
                    ]));
                }
            }
            ComposerShapeId::Band => {
                let gutter = if is_first_prompt_row || rel_idx == 0 {
                    format!("{}{} ", box_g.bottom_left, box_g.horizontal)
                } else {
                    "   ".to_owned()
                };
                lines.push(Line::from(vec![
                    Span::styled(gutter, border_style),
                    Span::styled(format!("{row_str}{pad}"), text_style),
                ]));
            }
            ComposerShapeId::Claude | ComposerShapeId::Borderless | ComposerShapeId::Rule => {
                let gutter = if is_first_prompt_row || rel_idx == 0 {
                    format!("{} ", sym.nav_cursor)
                } else {
                    "  ".to_owned()
                };
                lines.push(Line::from(vec![
                    Span::styled(gutter, border_style),
                    Span::styled(format!("{row_str}{pad}"), text_style),
                ]));
            }
            ComposerShapeId::Pi => {
                lines.push(Line::from(vec![Span::styled(
                    format!(" {row_str}{pad} "),
                    text_style,
                )]));
            }
            ComposerShapeId::Field => {
                // `shapes.ts` line 339: `▐` + filled interior + `▌`
                lines.push(Line::from(vec![
                    Span::styled("▐".to_owned(), accent_style),
                    Span::styled(format!(" {row_str}{pad} "), surface_style),
                    Span::styled("▌".to_owned(), accent_style),
                ]));
            }
            ComposerShapeId::Rail => {
                // `shapes.ts` line 359: `▎` + filled interior
                lines.push(Line::from(vec![
                    Span::styled(
                        "▎".to_owned(),
                        Style::default().fg(theme.accent.to_ratatui()).bg(filled_bg),
                    ),
                    Span::styled(format!(" {row_str}{pad}  "), surface_style),
                ]));
            }
        }
    }

    lines.extend(kept_bottom);

    #[expect(
        clippy::cast_possible_truncation,
        reason = "capped below width, which callers take from a u16 terminal area"
    )]
    let cursor_x = (text_col_offset + caret_col).min(width.saturating_sub(1)) as u16;
    let visible_caret_row = caret_row.saturating_sub(visible_start);
    #[expect(
        clippy::cast_possible_truncation,
        reason = "exceeding u16 needs over 65k visual draft rows rendered without a height limit"
    )]
    let cursor_y = (first_text_row_index + visible_caret_row) as u16;

    RenderedComposer {
        lines,
        cursor_pos: Some((cursor_x, cursor_y)),
    }
}

fn render_top_rule_with_chip(
    theme: &OmsTheme,
    status_in: &StatusBarInput<'_>,
    border_style: Style,
    width: usize,
) -> Line<'static> {
    let horiz = theme.symbols().box_round.horizontal;
    if width <= 4 {
        return Line::from(Span::styled(horiz.repeat(width), border_style));
    }
    let chip = render_status_bar(
        theme,
        status_in,
        StatusAttachment::TopRuleChip,
        width.saturating_sub(2),
    );
    if chip.width == 0 || chip.width + 1 > width {
        return Line::from(Span::styled(horiz.repeat(width), border_style));
    }
    let lead = width.saturating_sub(chip.width + 1);
    let mut spans = Vec::with_capacity(chip.spans.len() + 2);
    spans.push(Span::styled(horiz.repeat(lead), border_style));
    spans.extend(chip.spans);
    spans.push(Span::styled(horiz.to_owned(), border_style));
    Line::from(spans)
}

fn wrap_editor_lines_with_cursor(
    text: &str,
    cursor_byte: usize,
    max_width: usize,
) -> (Vec<(String, usize)>, usize, usize) {
    let width = max_width.max(1);
    let mut rows: Vec<(String, usize)> = Vec::new();
    let mut current = String::new();
    let mut current_w = 0usize;

    let mut caret_row = 0usize;
    let mut caret_col = 0usize;
    let mut caret_recorded = false;

    for (byte_idx, grapheme) in text.grapheme_indices(true) {
        if is_newline_grapheme(grapheme) {
            if !caret_recorded && byte_idx >= cursor_byte {
                if current_w >= width && !current.is_empty() {
                    rows.push((std::mem::take(&mut current), current_w));
                    current_w = 0;
                }
                caret_row = rows.len();
                caret_col = current_w;
                caret_recorded = true;
            }
            rows.push((std::mem::take(&mut current), current_w));
            current_w = 0;
            continue;
        }

        let g_w = grapheme_width(grapheme);
        // Perform soft-wrap check BEFORE recording the caret for this grapheme!
        if current_w + g_w > width && !current.is_empty() {
            rows.push((std::mem::take(&mut current), current_w));
            current_w = 0;
        }

        if !caret_recorded && byte_idx >= cursor_byte {
            caret_row = rows.len();
            caret_col = current_w;
            caret_recorded = true;
        }

        current.push_str(grapheme);
        current_w += g_w;
    }

    if !caret_recorded {
        // When caret sits right after an exactly full visual row, open a real subsequent
        // visual row `(row + 1, 0)` instead of clamping onto the preceding character/border.
        if current_w >= width && !current.is_empty() {
            rows.push((std::mem::take(&mut current), current_w));
            current_w = 0;
        }
        caret_row = rows.len();
        caret_col = current_w;
    }
    rows.push((current, current_w));

    (rows, caret_row, caret_col)
}

/// Render the `/` slash-command completion popup (`packages/coding-agent/src/ui/styles/composer/popup.ts`).
pub fn render_slash_popup(
    theme: &OmsTheme,
    editor: &ComposerEditor,
    width: usize,
    max_visible_rows: usize,
) -> Vec<Line<'static>> {
    let entries = editor.matching_popup_items();
    if entries.is_empty() || width < 10 || max_visible_rows == 0 {
        return Vec::new();
    }

    let sym = theme.symbols();
    let term_bg = theme.terminal_bg.to_ratatui();
    let accent_style = Style::default().fg(theme.accent.to_ratatui()).bg(term_bg);
    let text_style = Style::default().fg(theme.text.to_ratatui()).bg(term_bg);
    let muted_style = Style::default().fg(theme.muted.to_ratatui()).bg(term_bg);

    let selected = editor.popup_selected().min(entries.len() - 1);
    let visible = max_visible_rows.max(1);
    let overflow = entries.len() > visible;
    let row_width = width.saturating_sub(usize::from(overflow));

    let cursor_marker = format!("{} ", sym.nav_cursor);
    let cursor_w = UnicodeWidthStr::width(cursor_marker.as_str());
    let blank_marker = " ".repeat(cursor_w);

    let is_ascii = theme.symbol_preset == SymbolPreset::Ascii;
    let widest_glyph = entries
        .iter()
        .map(|entry| {
            UnicodeWidthStr::width(if is_ascii {
                entry.ascii_glyph
            } else {
                entry.unicode_glyph
            })
        })
        .max()
        .unwrap_or(1);
    let widest_label = entries
        .iter()
        .map(|entry| UnicodeWidthStr::width(entry.label.as_str()) + 2)
        .max()
        .unwrap_or(16)
        .clamp(16, 26);

    let start = if overflow {
        selected
            .saturating_sub(visible / 2)
            .min(entries.len() - visible)
    } else {
        0
    };
    #[expect(
        clippy::indexing_slicing,
        reason = "start is at most entries.len() - visible when overflowing, else 0"
    )]
    let slice = &entries[start..(start + visible).min(entries.len())];

    let thumb = if overflow {
        ((visible * visible) / entries.len()).max(1)
    } else {
        0
    };
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "non-negative scrollbar ratio over a short popup list"
    )]
    let thumb_at = if overflow {
        let denom = (entries.len() - visible).max(1);
        (((start as f64 / denom as f64) * (slice.len().saturating_sub(thumb)) as f64).round())
            as usize
    } else {
        0
    };

    let mut rows = Vec::with_capacity(slice.len());
    for (rel_idx, entry) in slice.iter().enumerate() {
        let abs_idx = start + rel_idx;
        let is_sel = abs_idx == selected;
        let glyph = if is_ascii {
            entry.ascii_glyph
        } else {
            entry.unicode_glyph
        };
        let glyph_w = UnicodeWidthStr::width(glyph);
        let glyph_pad = " ".repeat(widest_glyph.saturating_sub(glyph_w) + 1);

        let prefix_w = cursor_w + widest_glyph + 1;
        let label_w = UnicodeWidthStr::width(entry.label.as_str());
        let label_spacing = " ".repeat(widest_label.saturating_sub(label_w).max(2));
        let desc_start = prefix_w + label_w + label_spacing.len();
        let desc_room = row_width.saturating_sub(desc_start + 1);
        let desc = if row_width > 40 && desc_room >= 8 {
            truncate_str(&entry.description, desc_room)
        } else {
            String::new()
        };

        let used_cols = desc_start + UnicodeWidthStr::width(desc.as_str());
        let trailing_pad = " ".repeat(row_width.saturating_sub(used_cols));

        let mut spans = Vec::with_capacity(6);
        if is_sel {
            spans.push(Span::styled(
                format!(
                    "{cursor_marker}{glyph}{glyph_pad}{}{label_spacing}{desc}{trailing_pad}",
                    entry.label
                ),
                accent_style,
            ));
        } else {
            spans.push(Span::styled(blank_marker.clone(), text_style));
            spans.push(Span::styled(format!("{glyph}{glyph_pad}"), muted_style));
            spans.push(Span::styled(entry.label.clone(), text_style));
            spans.push(Span::styled(
                format!("{label_spacing}{desc}{trailing_pad}"),
                muted_style,
            ));
        }

        if overflow {
            let bar_span = if rel_idx >= thumb_at && rel_idx < thumb_at + thumb {
                Span::styled("█".to_owned(), accent_style)
            } else {
                Span::styled("│".to_owned(), muted_style)
            };
            spans.push(bar_span);
        }

        rows.push(Line::from(spans));
    }

    rows
}

fn truncate_str(text: &str, max_cols: usize) -> String {
    let mut out = String::new();
    let mut used = 0usize;
    for grapheme in text.graphemes(true) {
        let w = grapheme_width(grapheme);
        if used + w > max_cols {
            break;
        }
        out.push_str(grapheme);
        used += w;
    }
    out
}
