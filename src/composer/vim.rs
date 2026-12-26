//! Full Vim modal composer state machine (`Normal`, `Insert`, `Visual`, `VisualLine`,
//! `CommandLine`), numeric counts, operator-pending state, character searches (`f`/`F`/`t`/`T`,
//! `;`/`,`), single-char replace (`r`), text objects (`iw`/`aw`/quotes/delimiters), and
//! yank/paste register.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::{
    atom_doc::AtomFragment,
    editor::ComposerEditor,
    vim_motions::{
        clamp_normal_cursor, first_non_blank_in, last_grapheme_start_in, line_info_at, line_spans,
        linewise_range, motion_h, motion_l, next_grapheme_in_line, prev_grapheme_in_line,
    },
    vim_objects::{CharFindKind, text_object_range},
};
use crate::{slash::find_slash_command, tsp::is_unicode_bidi_control};

/// Upper bound on numeric Vim counts (`CS-37`).
pub const MAX_VIM_COUNT: usize = 10_000;

/// Upper bound on `:` command-line buffer length (`CS-37`).
pub const MAX_VIM_COMMAND_BYTES: usize = 1_024;

/// Active Vim editing mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum VimMode {
    Normal,
    #[default]
    Insert,
    Visual,
    VisualLine,
    CommandLine,
}

impl VimMode {
    /// Short pill label displayed in the composer/status bar when Vim mode is enabled.
    pub const fn badge(self) -> &'static str {
        match self {
            Self::Normal => "NORMAL",
            Self::Insert => "INSERT",
            Self::Visual => "VISUAL",
            Self::VisualLine => "V-LINE",
            Self::CommandLine => "COMMAND",
        }
    }
}

/// Pending operator awaiting a motion, text object, or doubled operator (`d`, `c`, `y`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VimOperator {
    Delete,
    Change,
    Yank,
}

impl VimOperator {
    pub const fn as_char(self) -> char {
        match self {
            Self::Delete => 'd',
            Self::Change => 'c',
            Self::Yank => 'y',
        }
    }
}

/// Incomplete argument-taking Vim command awaiting its operand key(s).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum PendingArg {
    Replace,
    CharFind(CharFindKind),
    TextObject { around: bool },
    IgnoredChar,
    IgnoredSearch,
}

/// High-level action emitted by Vim command-line or mode commands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VimCommandAction {
    None,
    SubmitDraft,
    Quit,
    RunSlashCommand(String),
    UnknownCommand(String),
}

/// Outcome of routing a key through [`VimComposerState::handle_key`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VimDispatchResult {
    /// Key was handled by Vim state machine.
    Consumed(VimCommandAction),
    /// Key should fall through to normal Insert-mode or non-editing composer handling.
    PassThrough,
}

/// Toggleable Vim modal editing state operating over [`ComposerEditor`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VimComposerState {
    enabled: bool,
    pub(super) mode: VimMode,
    pub(super) count: Option<usize>,
    operator_count: Option<usize>,
    pub(super) pending_operator: Option<VimOperator>,
    pub(super) pending_g: bool,
    pub(super) pending_arg: Option<PendingArg>,
    pub(super) last_char_find: Option<(CharFindKind, char)>,
    pub(super) visual_anchor: Option<usize>,
    command_buffer: String,
    /// Keeps the content of collapsed pastes, not only the labels that the draft shows.
    pub(super) register: AtomFragment,
    pub(super) register_linewise: bool,
}

impl Default for VimComposerState {
    fn default() -> Self {
        Self::new(false)
    }
}

impl VimComposerState {
    /// Construct a Vim composer state (`enabled = false` by default).
    pub const fn new(enabled: bool) -> Self {
        Self {
            enabled,
            mode: VimMode::Insert,
            count: None,
            operator_count: None,
            pending_operator: None,
            pending_g: false,
            pending_arg: None,
            last_char_find: None,
            visual_anchor: None,
            command_buffer: String::new(),
            register: AtomFragment {
                text: String::new(),
                atoms: Vec::new(),
            },
            register_linewise: false,
        }
    }

    pub const fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Enable or disable Vim mode. Enabling enters `Normal` mode; disabling resets to `Insert`.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        self.reset_pending();
        self.visual_anchor = None;
        self.command_buffer.clear();
        self.mode = if enabled {
            VimMode::Normal
        } else {
            VimMode::Insert
        };
    }

    /// Toggle Vim mode on or off, returning the new enabled state.
    pub fn toggle_enabled(&mut self) -> bool {
        self.set_enabled(!self.enabled);
        self.enabled
    }

    pub const fn mode(&self) -> VimMode {
        self.mode
    }

    /// Explicitly switch mode (mainly for tests and host integrations).
    pub fn set_mode(&mut self, mode: VimMode) {
        self.mode = mode;
        self.reset_pending();
        if !matches!(mode, VimMode::Visual | VimMode::VisualLine) {
            self.visual_anchor = None;
        }
        if mode != VimMode::CommandLine {
            self.command_buffer.clear();
        }
    }

    pub const fn pending_operator(&self) -> Option<VimOperator> {
        self.pending_operator
    }

    pub const fn pending_count(&self) -> Option<usize> {
        self.count
    }

    /// Whether an operator, count, prefix (`g`), or argument-taking command is still incomplete.
    pub const fn has_pending(&self) -> bool {
        self.count.is_some()
            || self.operator_count.is_some()
            || self.pending_operator.is_some()
            || self.pending_g
            || self.pending_arg.is_some()
    }

    /// Clamp `editor`'s caret to a valid Normal-mode position (useful when enabling Vim mode
    /// while the caret sits past the last character or chip of a draft).
    pub(crate) fn clamp_editor_for_normal(&self, editor: &mut ComposerEditor) {
        if self.enabled && self.mode == VimMode::Normal {
            let clamped = clamp_normal_cursor(editor.text(), editor.cursor_byte());
            editor.set_cursor_byte(clamped);
        }
    }

    /// Short indicator for operator-pending / count state (e.g. `"2d"`, `"g"`, `"ci"`, `""`).
    pub fn pending_indicator(&self) -> String {
        let mut out = String::new();
        if let Some(op_count) = self.operator_count {
            out.push_str(&op_count.to_string());
        }
        if let Some(op) = self.pending_operator {
            out.push(op.as_char());
        }
        if let Some(count) = self.count {
            out.push_str(&count.to_string());
        }
        if self.pending_g {
            out.push('g');
        }
        if let Some(arg) = self.pending_arg {
            match arg {
                PendingArg::Replace => out.push('r'),
                PendingArg::CharFind(kind) => out.push(kind.as_char()),
                PendingArg::TextObject { around } => out.push(if around { 'a' } else { 'i' }),
                PendingArg::IgnoredChar => {}
                PendingArg::IgnoredSearch => out.push('/'),
            }
        }
        out
    }

    /// Mode pill text when Vim mode is enabled, or `None` when disabled.
    pub fn status_badge(&self) -> Option<String> {
        if !self.enabled {
            return None;
        }
        let pending = self.pending_indicator();
        if pending.is_empty() {
            Some(self.mode.badge().to_owned())
        } else {
            Some(format!("{} {pending}", self.mode.badge()))
        }
    }

    /// Active yank/delete register content, as the draft shows it.
    pub fn register(&self) -> &str {
        &self.register.text
    }

    pub const fn is_register_linewise(&self) -> bool {
        self.register_linewise
    }

    /// Active `:` command-line buffer when in [`VimMode::CommandLine`].
    pub fn command_line(&self) -> Option<&str> {
        (self.mode == VimMode::CommandLine).then_some(self.command_buffer.as_str())
    }

    /// Inclusive byte range `(start, end)` currently highlighted in `Visual` or `VisualLine` mode.
    pub fn visual_byte_range(&self, text: &str, cursor: usize) -> Option<(usize, usize)> {
        let anchor = self.visual_anchor?;
        match self.mode {
            VimMode::Visual => {
                let (lo, hi) = if anchor <= cursor {
                    (anchor, cursor)
                } else {
                    (cursor, anchor)
                };
                let (_, _, hi_end) = line_info_at(text, hi.min(text.len()));
                let end = next_grapheme_in_line(text, hi.min(text.len()), hi_end);
                Some((lo.min(text.len()), end.min(text.len())))
            }
            VimMode::VisualLine => {
                let (line_a, _, _) = line_info_at(text, anchor.min(text.len()));
                let (line_b, _, _) = line_info_at(text, cursor.min(text.len()));
                let (first, last) = if line_a <= line_b {
                    (line_a, line_b)
                } else {
                    (line_b, line_a)
                };
                Some(linewise_range(text, first, last, false))
            }
            VimMode::Normal | VimMode::Insert | VimMode::CommandLine => None,
        }
    }

    /// Process a key event against `editor` when Vim mode is enabled.
    pub fn handle_key(&mut self, editor: &mut ComposerEditor, key: KeyEvent) -> VimDispatchResult {
        if !self.enabled {
            return VimDispatchResult::PassThrough;
        }
        match self.mode {
            VimMode::Insert => self.handle_insert_key(editor, key),
            VimMode::Normal => self.handle_normal_key(editor, key),
            VimMode::Visual | VimMode::VisualLine => self.handle_visual_key(editor, key),
            VimMode::CommandLine => self.handle_command_line_key(key),
        }
    }

    fn handle_insert_key(
        &mut self,
        editor: &mut ComposerEditor,
        key: KeyEvent,
    ) -> VimDispatchResult {
        if key.code == KeyCode::Esc {
            editor.end_undo_group();
            self.mode = VimMode::Normal;
            self.reset_pending();
            let cur = editor.cursor_byte();
            let (_, line_start, _) = line_info_at(editor.text(), cur);
            let backed = prev_grapheme_in_line(editor.text(), cur, line_start);
            let clamped = clamp_normal_cursor(editor.text(), backed);
            editor.set_cursor_byte(clamped);
            return VimDispatchResult::Consumed(VimCommandAction::None);
        }
        VimDispatchResult::PassThrough
    }

    fn handle_command_line_key(&mut self, key: KeyEvent) -> VimDispatchResult {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::Esc => {
                self.command_buffer.clear();
                self.mode = VimMode::Normal;
                VimDispatchResult::Consumed(VimCommandAction::None)
            }
            KeyCode::Backspace => {
                if self.command_buffer.pop().is_none() {
                    self.mode = VimMode::Normal;
                }
                VimDispatchResult::Consumed(VimCommandAction::None)
            }
            KeyCode::Enter => {
                let cmd = self.command_buffer.trim().to_owned();
                self.command_buffer.clear();
                self.mode = VimMode::Normal;
                let action = match cmd.as_str() {
                    "" => VimCommandAction::None,
                    "q" | "q!" | "qa" | "qa!" | "quit" | "quit!" => VimCommandAction::Quit,
                    "w" | "w!" | "wq" | "wq!" | "x" | "x!" => VimCommandAction::SubmitDraft,
                    other => {
                        let slash = if other.starts_with('/') {
                            other.to_owned()
                        } else {
                            format!("/{other}")
                        };
                        let cmd_name = slash.split_whitespace().next().unwrap_or("");
                        if find_slash_command(cmd_name).is_some() {
                            VimCommandAction::RunSlashCommand(slash)
                        } else {
                            VimCommandAction::UnknownCommand(other.to_owned())
                        }
                    }
                };
                VimDispatchResult::Consumed(action)
            }
            KeyCode::Char(ch)
                if !ctrl && !alt && !ch.is_control() && !is_unicode_bidi_control(ch) =>
            {
                if self.command_buffer.len().saturating_add(ch.len_utf8()) <= MAX_VIM_COMMAND_BYTES
                {
                    self.command_buffer.push(ch);
                }
                VimDispatchResult::Consumed(VimCommandAction::None)
            }
            _ => VimDispatchResult::Consumed(VimCommandAction::None),
        }
    }

    pub(super) fn handle_pending_arg(
        &mut self,
        editor: &mut ComposerEditor,
        key: KeyEvent,
        visual: bool,
    ) -> Option<VimDispatchResult> {
        let pending = self.pending_arg?;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        match pending {
            PendingArg::IgnoredSearch => {
                if matches!(key.code, KeyCode::Esc | KeyCode::Enter) {
                    self.reset_pending();
                }
                Some(VimDispatchResult::Consumed(VimCommandAction::None))
            }
            PendingArg::IgnoredChar => {
                self.reset_pending();
                Some(VimDispatchResult::Consumed(VimCommandAction::None))
            }
            PendingArg::Replace => {
                self.pending_arg = None;
                if let KeyCode::Char(ch) = key.code {
                    if !ctrl && !alt && !ch.is_control() && !is_unicode_bidi_control(ch) {
                        if visual {
                            self.apply_visual_replace(editor, ch);
                        } else {
                            let count = self.take_count();
                            self.reset_pending();
                            Self::apply_normal_replace(editor, ch, count);
                        }
                        return Some(VimDispatchResult::Consumed(VimCommandAction::None));
                    }
                }
                self.reset_pending();
                Some(VimDispatchResult::Consumed(VimCommandAction::None))
            }
            PendingArg::CharFind(kind) => {
                self.pending_arg = None;
                if let KeyCode::Char(ch) = key.code {
                    if !ctrl && !alt && !ch.is_control() && !is_unicode_bidi_control(ch) {
                        let count = self.take_count();
                        self.last_char_find = Some((kind, ch));
                        self.apply_char_find(editor, kind, ch, count, false);
                        return Some(VimDispatchResult::Consumed(VimCommandAction::None));
                    }
                }
                self.reset_pending();
                Some(VimDispatchResult::Consumed(VimCommandAction::None))
            }
            PendingArg::TextObject { around } => {
                self.pending_arg = None;
                if let KeyCode::Char(obj) = key.code {
                    if !ctrl && !alt {
                        let range =
                            text_object_range(editor.text(), editor.cursor_byte(), around, obj);
                        if visual {
                            self.reset_pending();
                            if let Some((start, end)) = range {
                                self.visual_anchor = Some(start);
                                let dest = last_grapheme_start_in(editor.text(), start, end);
                                editor.set_cursor_byte(dest);
                            }
                        } else {
                            let op = self.pending_operator.take();
                            self.reset_pending();
                            if let (Some(op), Some((start, end))) = (op, range) {
                                self.execute_char_operator(editor, op, start, end);
                            }
                        }
                        return Some(VimDispatchResult::Consumed(VimCommandAction::None));
                    }
                }
                self.reset_pending();
                Some(VimDispatchResult::Consumed(VimCommandAction::None))
            }
        }
    }

    fn handle_normal_key(
        &mut self,
        editor: &mut ComposerEditor,
        key: KeyEvent,
    ) -> VimDispatchResult {
        if let Some(res) = self.handle_pending_arg(editor, key, false) {
            return res;
        }

        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);

        if ctrl && !alt && matches!(key.code, KeyCode::Char('r' | 'R')) {
            let times = self.take_count();
            self.reset_pending();
            for _ in 0..times {
                if !editor.redo() {
                    break;
                }
            }
            let clamped = clamp_normal_cursor(editor.text(), editor.cursor_byte());
            editor.set_cursor_byte(clamped);
            return VimDispatchResult::Consumed(VimCommandAction::None);
        }

        if key.code == KeyCode::Esc {
            if !ctrl && !alt && self.has_pending() {
                self.reset_pending();
                return VimDispatchResult::Consumed(VimCommandAction::None);
            }
            return VimDispatchResult::PassThrough;
        }

        if key.code == KeyCode::Enter && key.modifiers.is_empty() {
            if self.has_pending() {
                self.reset_pending();
                return VimDispatchResult::Consumed(VimCommandAction::None);
            }
            return VimDispatchResult::Consumed(VimCommandAction::SubmitDraft);
        }

        if ctrl || alt {
            return if is_non_editing_chord(key, !self.has_pending()) {
                VimDispatchResult::PassThrough
            } else {
                VimDispatchResult::Consumed(VimCommandAction::None)
            };
        }

        let KeyCode::Char(ch) = key.code else {
            return self.handle_normal_non_char(editor, key.code);
        };

        if matches!(ch, '\u{8}' | '\u{7f}') {
            let count = self.take_count();
            self.apply_char_motion(editor, 'h', count);
            return VimDispatchResult::Consumed(VimCommandAction::None);
        }

        // Handle second key of `gg`
        if self.pending_g {
            self.pending_g = false;
            if ch == 'g' {
                let target_line = self.take_optional_count().unwrap_or(1).saturating_sub(1);
                self.apply_line_motion(editor, target_line);
                return VimDispatchResult::Consumed(VimCommandAction::None);
            }
            self.reset_pending();
            return VimDispatchResult::Consumed(VimCommandAction::None);
        }

        // Numeric count accumulation (`1`..`9`, or `0` if count already started)
        if let Some(digit) = ch.to_digit(10) {
            if digit > 0 || self.count.is_some() {
                let next = self
                    .count
                    .unwrap_or(0)
                    .saturating_mul(10)
                    .saturating_add(digit as usize)
                    .min(MAX_VIM_COUNT);
                self.count = Some(next);
                return VimDispatchResult::Consumed(VimCommandAction::None);
            }
        }

        // Doubled operators (`dd`, `cc`, `yy`) or arming operator-pending
        if let Some(op) = match ch {
            'd' => Some(VimOperator::Delete),
            'c' => Some(VimOperator::Change),
            'y' => Some(VimOperator::Yank),
            _ => None,
        } {
            if let Some(pending) = self.pending_operator {
                self.pending_operator = None;
                if pending == op {
                    let count = self.take_count();
                    self.apply_linewise_operator(editor, op, count);
                } else {
                    self.reset_pending();
                }
            } else {
                self.operator_count = self.count.take();
                self.pending_operator = Some(op);
            }
            return VimDispatchResult::Consumed(VimCommandAction::None);
        }

        // Text-object prefix (`i`/`a`) while an operator is pending (e.g. `ciw`, `da"`, `yi(`).
        if self.pending_operator.is_some() && matches!(ch, 'i' | 'a') {
            self.pending_arg = Some(PendingArg::TextObject { around: ch == 'a' });
            return VimDispatchResult::Consumed(VimCommandAction::None);
        }

        // Character-find motions (`f`/`F`/`t`/`T`) and repeat (`;`/`,`), standalone or with operator
        if let Some(kind) = char_find_kind_for(ch) {
            self.pending_arg = Some(PendingArg::CharFind(kind));
            return VimDispatchResult::Consumed(VimCommandAction::None);
        }
        if matches!(ch, ';' | ',') {
            let count = self.take_count();
            if let Some((kind, target)) = self.last_char_find {
                let effective = if ch == ',' { kind.reversed() } else { kind };
                self.apply_char_find(editor, effective, target, count, true);
            } else {
                self.reset_pending();
            }
            return VimDispatchResult::Consumed(VimCommandAction::None);
        }

        // Motions (move in Normal, or execute operator-pending over motion range)
        match ch {
            'g' => {
                self.pending_g = true;
                return VimDispatchResult::Consumed(VimCommandAction::None);
            }
            'G' => {
                let spans_len = line_spans(editor.text()).len();
                let target_line = match self.take_optional_count() {
                    Some(num) => num.saturating_sub(1),
                    None => spans_len.saturating_sub(1),
                };
                self.apply_line_motion(editor, target_line);
                return VimDispatchResult::Consumed(VimCommandAction::None);
            }
            'h' | 'j' | 'k' | 'l' | 'w' | 'b' | 'e' | '0' | '$' | '^' => {
                let count = self.take_count();
                self.apply_char_motion(editor, ch, count);
                return VimDispatchResult::Consumed(VimCommandAction::None);
            }
            _ => {}
        }

        // Unsupported argument-taking keys consume their operand(s) cleanly so subsequent keys are
        // never misexecuted as editing commands or prompt submission.
        if matches!(ch, '/' | '?') {
            self.reset_pending();
            self.pending_arg = Some(PendingArg::IgnoredSearch);
            return VimDispatchResult::Consumed(VimCommandAction::None);
        }
        if matches!(ch, 'm' | '\'' | '`' | 'q' | '@' | 'Z') {
            self.reset_pending();
            self.pending_arg = Some(PendingArg::IgnoredChar);
            return VimDispatchResult::Consumed(VimCommandAction::None);
        }

        // Operator was pending, unrecognized key cancels operator-pending cleanly
        if self.pending_operator.is_some() {
            self.reset_pending();
            return VimDispatchResult::Consumed(VimCommandAction::None);
        }

        self.handle_normal_command(editor, ch);
        VimDispatchResult::Consumed(VimCommandAction::None)
    }

    pub(super) fn handle_normal_non_char(
        &mut self,
        editor: &mut ComposerEditor,
        code: KeyCode,
    ) -> VimDispatchResult {
        let count = self.take_count();
        match code {
            KeyCode::Left | KeyCode::Backspace => self.apply_char_motion(editor, 'h', count),
            KeyCode::Right => self.apply_char_motion(editor, 'l', count),
            KeyCode::Up => self.apply_char_motion(editor, 'k', count),
            KeyCode::Down => self.apply_char_motion(editor, 'j', count),
            KeyCode::Home => self.apply_char_motion(editor, '0', 1),
            KeyCode::End => self.apply_char_motion(editor, '$', 1),
            _ => self.reset_pending(),
        }
        VimDispatchResult::Consumed(VimCommandAction::None)
    }

    fn handle_normal_command(&mut self, editor: &mut ComposerEditor, ch: char) {
        let count = self.take_count();
        match ch {
            'i' => {
                editor.begin_undo_group();
                self.mode = VimMode::Insert;
            }
            'I' => {
                let (_, start, end) = line_info_at(editor.text(), editor.cursor_byte());
                editor.set_cursor_byte(first_non_blank_in(editor.text(), start, end));
                editor.begin_undo_group();
                self.mode = VimMode::Insert;
            }
            'a' => {
                let cur = editor.cursor_byte();
                let (_, _, end) = line_info_at(editor.text(), cur);
                editor.set_cursor_byte(next_grapheme_in_line(editor.text(), cur, end));
                editor.begin_undo_group();
                self.mode = VimMode::Insert;
            }
            'A' => {
                let (_, _, end) = line_info_at(editor.text(), editor.cursor_byte());
                editor.set_cursor_byte(end);
                editor.begin_undo_group();
                self.mode = VimMode::Insert;
            }
            'o' => {
                editor.begin_undo_group();
                let (_, _, end) = line_info_at(editor.text(), editor.cursor_byte());
                editor.set_cursor_byte(end);
                editor.insert_newline();
                self.mode = VimMode::Insert;
            }
            'O' => {
                editor.begin_undo_group();
                let (_, start, _) = line_info_at(editor.text(), editor.cursor_byte());
                editor.set_cursor_byte(start);
                editor.insert_newline();
                editor.set_cursor_byte(start);
                self.mode = VimMode::Insert;
            }
            'r' => {
                self.count = (count > 1).then_some(count);
                self.pending_arg = Some(PendingArg::Replace);
            }
            'v' => {
                self.visual_anchor = Some(editor.cursor_byte());
                self.mode = VimMode::Visual;
            }
            'V' => {
                self.visual_anchor = Some(editor.cursor_byte());
                self.mode = VimMode::VisualLine;
            }
            ':' => {
                self.command_buffer.clear();
                self.mode = VimMode::CommandLine;
            }
            'x' => {
                let cur = editor.cursor_byte();
                let (_, _, line_end) = line_info_at(editor.text(), cur);
                if cur < line_end {
                    let end = motion_l(editor.text(), cur, count, true);
                    let deleted = editor.delete_byte_range(cur, end);
                    self.store_register(deleted, false);
                    let clamped = clamp_normal_cursor(editor.text(), editor.cursor_byte());
                    editor.set_cursor_byte(clamped);
                }
            }
            'X' => {
                let cur = editor.cursor_byte();
                let start = motion_h(editor.text(), cur, count);
                if start < cur {
                    let deleted = editor.delete_byte_range(start, cur);
                    self.store_register(deleted, false);
                }
            }
            'D' => {
                let cur = editor.cursor_byte();
                let (_, _, end) = line_info_at(editor.text(), cur);
                let deleted = editor.delete_byte_range(cur, end);
                self.store_register(deleted, false);
                let clamped = clamp_normal_cursor(editor.text(), editor.cursor_byte());
                editor.set_cursor_byte(clamped);
            }
            'C' => {
                editor.begin_undo_group();
                let cur = editor.cursor_byte();
                let (_, _, end) = line_info_at(editor.text(), cur);
                let deleted = editor.delete_byte_range(cur, end);
                self.store_register(deleted, false);
                self.mode = VimMode::Insert;
            }
            'Y' => self.apply_linewise_operator(editor, VimOperator::Yank, count),
            'p' => self.paste(editor, true, count),
            'P' => self.paste(editor, false, count),
            'u' => {
                for _ in 0..count {
                    if !editor.undo() {
                        break;
                    }
                }
                let clamped = clamp_normal_cursor(editor.text(), editor.cursor_byte());
                editor.set_cursor_byte(clamped);
            }
            _ => {}
        }
    }

    pub(super) fn store_register(&mut self, content: AtomFragment, linewise: bool) {
        self.register = content;
        self.register_linewise = linewise;
    }

    pub(super) fn take_count(&mut self) -> usize {
        let op_count = self.operator_count.take().unwrap_or(1).max(1);
        let motion_count = self.count.take().unwrap_or(1).max(1);
        op_count.saturating_mul(motion_count).min(MAX_VIM_COUNT)
    }

    pub(super) fn take_optional_count(&mut self) -> Option<usize> {
        match (self.operator_count.take(), self.count.take()) {
            (None, None) => None,
            (Some(op_count), None) => Some(op_count.clamp(1, MAX_VIM_COUNT)),
            (None, Some(motion_count)) => Some(motion_count.clamp(1, MAX_VIM_COUNT)),
            (Some(op_count), Some(motion_count)) => Some(
                op_count
                    .max(1)
                    .saturating_mul(motion_count.max(1))
                    .min(MAX_VIM_COUNT),
            ),
        }
    }

    pub(super) fn reset_pending(&mut self) {
        self.count = None;
        self.operator_count = None;
        self.pending_operator = None;
        self.pending_g = false;
        self.pending_arg = None;
    }
}

pub(super) const fn char_find_kind_for(ch: char) -> Option<CharFindKind> {
    match ch {
        'f' => Some(CharFindKind::Forward),
        'F' => Some(CharFindKind::Backward),
        't' => Some(CharFindKind::TillForward),
        'T' => Some(CharFindKind::TillBackward),
        _ => None,
    }
}

/// Whether a `Ctrl`/`Alt` key chord is strictly non-editing and safe to pass through to the
/// composer in Vim `Normal` / `Visual` modes (blocking `Ctrl+U`, `Ctrl+W`, `Ctrl+K`, `Ctrl+Y`,
/// `Alt+D`, `Ctrl+D`, `Ctrl+H`, `Ctrl+J`, `Shift/Alt+Enter`, etc.).
pub(super) fn is_non_editing_chord(key: KeyEvent, allow_ctrl_enter_submit: bool) -> bool {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    match key.code {
        KeyCode::Enter => allow_ctrl_enter_submit && ctrl && !alt && !shift,
        KeyCode::Left | KeyCode::Right => ctrl || alt,
        KeyCode::Home | KeyCode::End | KeyCode::Char('a' | 'A' | 'e' | 'E') => ctrl && !alt,
        KeyCode::Char('b' | 'B' | 'f' | 'F') => alt && !ctrl,
        KeyCode::Char(']') => ctrl,
        _ => false,
    }
}
