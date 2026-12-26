//! Full Vim modal composer state machine (`Normal`, `Insert`, `Visual`, `VisualLine`,
//! `CommandLine`), numeric counts, operator-pending state, and yank/paste register.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::{
    atom_doc::AtomFragment,
    editor::ComposerEditor,
    vim_motions::{
        clamp_normal_cursor, first_non_blank_in, last_grapheme_start_in, line_info_at, line_spans,
        linewise_range, motion_b, motion_e, motion_goto_line, motion_h, motion_l, motion_vertical,
        motion_w, next_grapheme_in_line, prev_grapheme_in_line,
    },
};
use crate::tsp::is_unicode_bidi_control;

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

/// Pending operator awaiting a motion or doubled operator (`d`, `c`, `y`).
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

/// High-level action emitted by Vim command-line or mode commands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VimCommandAction {
    None,
    SubmitDraft,
    Quit,
    RunSlashCommand(String),
}

/// Outcome of routing a key through [`VimComposerState::handle_key`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VimDispatchResult {
    /// Key was handled by Vim state machine.
    Consumed(VimCommandAction),
    /// Key should fall through to normal Insert-mode composer handling.
    PassThrough,
}

/// Toggleable Vim modal editing state operating over [`ComposerEditor`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VimComposerState {
    enabled: bool,
    mode: VimMode,
    count: Option<usize>,
    operator_count: Option<usize>,
    pending_operator: Option<VimOperator>,
    pending_g: bool,
    visual_anchor: Option<usize>,
    command_buffer: String,
    /// Keeps the content of collapsed pastes, not only the labels that the draft shows.
    register: AtomFragment,
    register_linewise: bool,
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

    /// Short indicator for operator-pending / count state (e.g. `"2d"`, `"g"`, `""`).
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
                    "q" | "q!" | "quit" => VimCommandAction::Quit,
                    "w" | "wq" | "x" => VimCommandAction::SubmitDraft,
                    other => {
                        let slash = if other.starts_with('/') {
                            other.to_owned()
                        } else {
                            format!("/{other}")
                        };
                        VimCommandAction::RunSlashCommand(slash)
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

    fn handle_normal_key(
        &mut self,
        editor: &mut ComposerEditor,
        key: KeyEvent,
    ) -> VimDispatchResult {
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
            self.reset_pending();
            return VimDispatchResult::Consumed(VimCommandAction::SubmitDraft);
        }

        if ctrl || alt {
            return VimDispatchResult::PassThrough;
        }

        let KeyCode::Char(ch) = key.code else {
            return self.handle_normal_non_char(editor, key.code);
        };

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

        // Operator was pending, unrecognized key cancels operator-pending cleanly
        if self.pending_operator.is_some() {
            self.reset_pending();
            return VimDispatchResult::Consumed(VimCommandAction::None);
        }

        self.handle_normal_command(editor, ch);
        VimDispatchResult::Consumed(VimCommandAction::None)
    }

    fn handle_normal_non_char(
        &mut self,
        editor: &mut ComposerEditor,
        code: KeyCode,
    ) -> VimDispatchResult {
        let count = self.take_count();
        match code {
            KeyCode::Left => self.apply_char_motion(editor, 'h', count),
            KeyCode::Right => self.apply_char_motion(editor, 'l', count),
            KeyCode::Up => self.apply_char_motion(editor, 'k', count),
            KeyCode::Down => self.apply_char_motion(editor, 'j', count),
            KeyCode::Home => self.apply_char_motion(editor, '0', 1),
            KeyCode::End => self.apply_char_motion(editor, '$', 1),
            _ => return VimDispatchResult::PassThrough,
        }
        VimDispatchResult::Consumed(VimCommandAction::None)
    }

    fn handle_normal_command(&mut self, editor: &mut ComposerEditor, ch: char) {
        let count = self.take_count();
        match ch {
            'i' => self.mode = VimMode::Insert,
            'I' => {
                let (_, start, end) = line_info_at(editor.text(), editor.cursor_byte());
                editor.set_cursor_byte(first_non_blank_in(editor.text(), start, end));
                self.mode = VimMode::Insert;
            }
            'a' => {
                let cur = editor.cursor_byte();
                let (_, _, end) = line_info_at(editor.text(), cur);
                editor.set_cursor_byte(next_grapheme_in_line(editor.text(), cur, end));
                self.mode = VimMode::Insert;
            }
            'A' => {
                let (_, _, end) = line_info_at(editor.text(), editor.cursor_byte());
                editor.set_cursor_byte(end);
                self.mode = VimMode::Insert;
            }
            'o' => {
                let (_, _, end) = line_info_at(editor.text(), editor.cursor_byte());
                editor.set_cursor_byte(end);
                editor.insert_newline();
                self.mode = VimMode::Insert;
            }
            'O' => {
                let (_, start, _) = line_info_at(editor.text(), editor.cursor_byte());
                editor.set_cursor_byte(start);
                editor.insert_newline();
                editor.set_cursor_byte(start);
                self.mode = VimMode::Insert;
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

    fn handle_visual_key(
        &mut self,
        editor: &mut ComposerEditor,
        key: KeyEvent,
    ) -> VimDispatchResult {
        if key.code == KeyCode::Esc {
            self.visual_anchor = None;
            self.mode = VimMode::Normal;
            self.reset_pending();
            return VimDispatchResult::Consumed(VimCommandAction::None);
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        if ctrl || alt {
            return VimDispatchResult::PassThrough;
        }
        let KeyCode::Char(ch) = key.code else {
            return self.handle_normal_non_char(editor, key.code);
        };

        if self.pending_g {
            self.pending_g = false;
            if ch == 'g' {
                let target_line = self.take_optional_count().unwrap_or(1).saturating_sub(1);
                let dest = motion_goto_line(editor.text(), target_line);
                editor.set_cursor_byte(dest);
            } else {
                self.reset_pending();
            }
            return VimDispatchResult::Consumed(VimCommandAction::None);
        }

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

        match ch {
            'v' if self.mode == VimMode::Visual => {
                self.visual_anchor = None;
                self.mode = VimMode::Normal;
            }
            'V' if self.mode == VimMode::VisualLine => {
                self.visual_anchor = None;
                self.mode = VimMode::Normal;
            }
            'v' => self.mode = VimMode::Visual,
            'V' => self.mode = VimMode::VisualLine,
            'g' => self.pending_g = true,
            'G' => {
                let target = match self.take_optional_count() {
                    Some(num) => num.saturating_sub(1),
                    None => line_spans(editor.text()).len().saturating_sub(1),
                };
                editor.set_cursor_byte(motion_goto_line(editor.text(), target));
            }
            'h' | 'j' | 'k' | 'l' | 'w' | 'b' | 'e' | '0' | '$' | '^' => {
                let count = self.take_count();
                self.apply_char_motion(editor, ch, count);
            }
            'd' | 'x' | 'c' | 'y' => {
                let is_linewise = self.mode == VimMode::VisualLine;
                let range = if is_linewise {
                    let anchor = self.visual_anchor.unwrap_or(0);
                    let (line_a, _, _) =
                        line_info_at(editor.text(), anchor.min(editor.text().len()));
                    let (line_b, _, _) =
                        line_info_at(editor.text(), editor.cursor_byte().min(editor.text().len()));
                    let (first, last) = if line_a <= line_b {
                        (line_a, line_b)
                    } else {
                        (line_b, line_a)
                    };
                    Some(linewise_range(editor.text(), first, last, ch != 'y'))
                } else {
                    self.visual_byte_range(editor.text(), editor.cursor_byte())
                };
                self.visual_anchor = None;
                self.reset_pending();
                if let Some((start, end)) = range {
                    match ch {
                        'y' => {
                            let yanked = editor.copy_byte_range(start, end);
                            self.store_register(yanked, is_linewise);
                            editor.set_cursor_byte(start);
                            self.mode = VimMode::Normal;
                        }
                        'c' => {
                            let deleted = editor.delete_byte_range(start, end);
                            self.store_register(deleted, is_linewise);
                            self.mode = VimMode::Insert;
                        }
                        _ => {
                            let deleted = editor.delete_byte_range(start, end);
                            self.store_register(deleted, is_linewise);
                            let clamped = clamp_normal_cursor(editor.text(), editor.cursor_byte());
                            editor.set_cursor_byte(clamped);
                            self.mode = VimMode::Normal;
                        }
                    }
                } else {
                    self.mode = VimMode::Normal;
                }
            }
            _ => {}
        }
        VimDispatchResult::Consumed(VimCommandAction::None)
    }

    fn apply_char_motion(&mut self, editor: &mut ComposerEditor, motion: char, count: usize) {
        let cur = editor.cursor_byte();
        let text = editor.text();
        let op = self.pending_operator.take();

        if let Some(operator) = op {
            // Linewise vertical motions with operators (`dj`, `dk`, `cj`, `yj`).
            if matches!(motion, 'j' | 'k') {
                let (cur_line, _, _) = line_info_at(text, cur);
                let total_lines = line_spans(text).len();
                let other_line = if motion == 'j' {
                    cur_line
                        .saturating_add(count)
                        .min(total_lines.saturating_sub(1))
                } else {
                    cur_line.saturating_sub(count)
                };
                let (first, last) = if cur_line <= other_line {
                    (cur_line, other_line)
                } else {
                    (other_line, cur_line)
                };
                self.execute_line_span_operator(editor, operator, first, last);
                return;
            }

            let (start, end) = match motion {
                'h' => (motion_h(text, cur, count), cur),
                'l' => (cur, motion_l(text, cur, count, true)),
                'w' => (cur, motion_w(text, cur, count)),
                'b' => (motion_b(text, cur, count), cur),
                'e' => {
                    let word_end = motion_e(text, cur, count);
                    let (_, _, line_end) = line_info_at(text, word_end);
                    (cur, next_grapheme_in_line(text, word_end, line_end))
                }
                '0' => {
                    let (_, line_start, _) = line_info_at(text, cur);
                    (line_start, cur)
                }
                '^' => {
                    let (_, line_start, line_end) = line_info_at(text, cur);
                    let non_blank = first_non_blank_in(text, line_start, line_end);
                    if non_blank <= cur {
                        (non_blank, cur)
                    } else {
                        (cur, non_blank)
                    }
                }
                '$' => {
                    let (_, _, line_end) = line_info_at(text, cur);
                    (cur, line_end)
                }
                _ => (cur, cur),
            };
            self.execute_char_operator(editor, operator, start, end);
            return;
        }

        let dest = match motion {
            'h' => motion_h(text, cur, count),
            'l' => motion_l(text, cur, count, false),
            'j' => motion_vertical(text, cur, isize::try_from(count).unwrap_or(isize::MAX)),
            'k' => motion_vertical(
                text,
                cur,
                isize::try_from(count)
                    .unwrap_or(isize::MAX)
                    .saturating_neg(),
            ),
            'w' => clamp_normal_cursor(text, motion_w(text, cur, count)),
            'b' => motion_b(text, cur, count),
            'e' => motion_e(text, cur, count),
            '0' => line_info_at(text, cur).1,
            '^' => {
                let (_, start, end) = line_info_at(text, cur);
                first_non_blank_in(text, start, end)
            }
            '$' => {
                let (_, start, end) = line_info_at(text, cur);
                last_grapheme_start_in(text, start, end)
            }
            _ => cur,
        };
        editor.set_cursor_byte(dest);
    }

    fn apply_line_motion(&mut self, editor: &mut ComposerEditor, target_line: usize) {
        if let Some(op) = self.pending_operator.take() {
            let (cur_line, _, _) = line_info_at(editor.text(), editor.cursor_byte());
            let (first, last) = if cur_line <= target_line {
                (cur_line, target_line)
            } else {
                (target_line, cur_line)
            };
            self.execute_line_span_operator(editor, op, first, last);
        } else {
            let dest = motion_goto_line(editor.text(), target_line);
            editor.set_cursor_byte(dest);
        }
    }

    fn apply_linewise_operator(
        &mut self,
        editor: &mut ComposerEditor,
        op: VimOperator,
        count: usize,
    ) {
        let (cur_line, _, _) = line_info_at(editor.text(), editor.cursor_byte());
        let last_line = cur_line.saturating_add(count.saturating_sub(1));
        self.execute_line_span_operator(editor, op, cur_line, last_line);
    }

    fn execute_line_span_operator(
        &mut self,
        editor: &mut ComposerEditor,
        op: VimOperator,
        first_line: usize,
        last_line: usize,
    ) {
        match op {
            VimOperator::Yank => {
                let (start, end) = linewise_range(editor.text(), first_line, last_line, false);
                let yanked = editor.copy_byte_range(start, end);
                self.store_register(yanked, true);
            }
            VimOperator::Delete => {
                let (start, end) = linewise_range(editor.text(), first_line, last_line, true);
                let deleted = editor.delete_byte_range(start, end);
                self.store_register(deleted, true);
                let clamped = clamp_normal_cursor(editor.text(), editor.cursor_byte());
                editor.set_cursor_byte(clamped);
            }
            VimOperator::Change => {
                let spans = line_spans(editor.text());
                let max_idx = spans.len().saturating_sub(1);
                let (start, _) = spans
                    .get(first_line.min(max_idx))
                    .copied()
                    .unwrap_or((0, 0));
                let (_, end) = spans
                    .get(last_line.min(max_idx))
                    .copied()
                    .unwrap_or((0, editor.text().len()));
                let deleted = editor.delete_byte_range(start, end);
                self.store_register(deleted, true);
                self.mode = VimMode::Insert;
            }
        }
    }

    fn execute_char_operator(
        &mut self,
        editor: &mut ComposerEditor,
        op: VimOperator,
        start: usize,
        end: usize,
    ) {
        if start >= end {
            if op == VimOperator::Change {
                self.mode = VimMode::Insert;
            }
            return;
        }
        match op {
            VimOperator::Yank => {
                let yanked = editor.copy_byte_range(start, end);
                self.store_register(yanked, false);
            }
            VimOperator::Delete => {
                let deleted = editor.delete_byte_range(start, end);
                self.store_register(deleted, false);
                let clamped = clamp_normal_cursor(editor.text(), editor.cursor_byte());
                editor.set_cursor_byte(clamped);
            }
            VimOperator::Change => {
                let deleted = editor.delete_byte_range(start, end);
                self.store_register(deleted, false);
                self.mode = VimMode::Insert;
            }
        }
    }

    fn paste(&mut self, editor: &mut ComposerEditor, after: bool, count: usize) {
        if self.register.is_empty() {
            return;
        }
        let repeat_times = count.min(64);
        if self.register_linewise {
            let block = self
                .register
                .without_outer_newlines()
                .repeated(repeat_times, "\n");
            let (_, line_start, line_end) = line_info_at(editor.text(), editor.cursor_byte());
            if after {
                editor.set_cursor_byte(line_end);
                editor.insert_fragment(&AtomFragment::plain("\n").concat(&block));
                let dest = line_end.saturating_add(1);
                editor.set_cursor_byte(clamp_normal_cursor(editor.text(), dest));
            } else {
                editor.set_cursor_byte(line_start);
                editor.insert_fragment(&block.concat(&AtomFragment::plain("\n")));
                editor.set_cursor_byte(clamp_normal_cursor(editor.text(), line_start));
            }
        } else {
            let repeated = self.register.repeated(repeat_times, "");
            let cur = editor.cursor_byte();
            let (_, _, line_end) = line_info_at(editor.text(), cur);
            let insert_at = if after {
                next_grapheme_in_line(editor.text(), cur, line_end)
            } else {
                cur
            };
            editor.set_cursor_byte(insert_at);
            editor.insert_fragment(&repeated);
            let landed = prev_grapheme_in_line(
                editor.text(),
                editor.cursor_byte(),
                line_info_at(editor.text(), editor.cursor_byte()).1,
            );
            editor.set_cursor_byte(clamp_normal_cursor(editor.text(), landed));
        }
    }

    fn store_register(&mut self, content: AtomFragment, linewise: bool) {
        self.register = content;
        self.register_linewise = linewise;
    }

    fn take_count(&mut self) -> usize {
        let op_count = self.operator_count.take().unwrap_or(1).max(1);
        let motion_count = self.count.take().unwrap_or(1).max(1);
        op_count.saturating_mul(motion_count).min(MAX_VIM_COUNT)
    }

    fn take_optional_count(&mut self) -> Option<usize> {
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

    const fn has_pending(&self) -> bool {
        self.count.is_some()
            || self.operator_count.is_some()
            || self.pending_operator.is_some()
            || self.pending_g
    }

    fn reset_pending(&mut self) {
        self.count = None;
        self.operator_count = None;
        self.pending_operator = None;
        self.pending_g = false;
    }
}
