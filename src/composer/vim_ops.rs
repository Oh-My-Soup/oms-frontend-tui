//! Visual-mode dispatch, operator/motion execution, inline replace, char-find application, and
//! register paste helpers for [`VimComposerState`].

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use unicode_segmentation::UnicodeSegmentation;

use super::{
    atom_doc::AtomFragment,
    editor::ComposerEditor,
    vim::{
        MAX_VIM_COUNT, PendingArg, VimCommandAction, VimComposerState, VimDispatchResult, VimMode,
        VimOperator, char_find_kind_for, is_non_editing_chord,
    },
    vim_motions::{
        clamp_normal_cursor, first_non_blank_in, last_grapheme_start_in, line_info_at, line_spans,
        linewise_range, motion_b, motion_cw_end, motion_e, motion_goto_line, motion_h, motion_l,
        motion_vertical, motion_w, motion_w_for_operator, next_grapheme_in_line,
        prev_grapheme_in_line,
    },
    vim_objects::{CharFindKind, find_char_motion, replace_graphemes_range},
};

impl VimComposerState {
    pub(super) fn handle_visual_key(
        &mut self,
        editor: &mut ComposerEditor,
        key: KeyEvent,
    ) -> VimDispatchResult {
        if let Some(res) = self.handle_pending_arg(editor, key, true) {
            return res;
        }
        if key.code == KeyCode::Esc {
            self.visual_anchor = None;
            self.mode = VimMode::Normal;
            self.reset_pending();
            return VimDispatchResult::Consumed(VimCommandAction::None);
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        if ctrl || alt {
            return if is_non_editing_chord(key, false) {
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

        if let Some(kind) = char_find_kind_for(ch) {
            self.pending_arg = Some(PendingArg::CharFind(kind));
            return VimDispatchResult::Consumed(VimCommandAction::None);
        }
        if matches!(ch, ';' | ',') {
            let count = self.take_count();
            if let Some((kind, target)) = self.last_char_find {
                let effective = if ch == ',' { kind.reversed() } else { kind };
                self.apply_char_find(editor, effective, target, count, true);
            }
            return VimDispatchResult::Consumed(VimCommandAction::None);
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
            'i' | 'a' => {
                self.pending_arg = Some(PendingArg::TextObject { around: ch == 'a' });
            }
            'r' => {
                self.pending_arg = Some(PendingArg::Replace);
            }
            '/' | '?' => {
                self.pending_arg = Some(PendingArg::IgnoredSearch);
            }
            'm' | '\'' | '`' | 'q' | '@' | 'Z' => {
                self.pending_arg = Some(PendingArg::IgnoredChar);
            }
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
                let anchor = self.visual_anchor.unwrap_or(0);
                let char_range = (!is_linewise)
                    .then(|| self.visual_byte_range(editor.text(), editor.cursor_byte()))
                    .flatten();
                self.visual_anchor = None;
                self.reset_pending();

                if is_linewise {
                    let (line_a, _, _) =
                        line_info_at(editor.text(), anchor.min(editor.text().len()));
                    let (line_b, _, _) =
                        line_info_at(editor.text(), editor.cursor_byte().min(editor.text().len()));
                    let (first, last) = if line_a <= line_b {
                        (line_a, line_b)
                    } else {
                        (line_b, line_a)
                    };
                    let op = match ch {
                        'y' => VimOperator::Yank,
                        'c' => VimOperator::Change,
                        _ => VimOperator::Delete,
                    };
                    self.execute_line_span_operator(editor, op, first, last);
                    if op == VimOperator::Yank {
                        let (start, _) = linewise_range(editor.text(), first, last, false);
                        editor.set_cursor_byte(start);
                        self.mode = VimMode::Normal;
                    } else if op == VimOperator::Delete {
                        self.mode = VimMode::Normal;
                    }
                } else if let Some((start, end)) = char_range {
                    match ch {
                        'y' => {
                            let yanked = editor.copy_byte_range(start, end);
                            self.store_register(yanked, false);
                            editor.set_cursor_byte(start);
                            self.mode = VimMode::Normal;
                        }
                        'c' => {
                            editor.begin_undo_group();
                            let deleted = editor.delete_byte_range(start, end);
                            self.store_register(deleted, false);
                            self.mode = VimMode::Insert;
                        }
                        _ => {
                            let deleted = editor.delete_byte_range(start, end);
                            self.store_register(deleted, false);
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

    pub(super) fn apply_normal_replace(editor: &mut ComposerEditor, ch: char, count: usize) {
        let cur = editor.cursor_byte();
        let Some((start, end)) = replace_graphemes_range(editor.text(), cur, count) else {
            return;
        };
        let replacement: String = std::iter::repeat_n(ch, count).collect();
        editor.replace_range(start, end, &replacement);
        let landed = start.saturating_add(ch.len_utf8().saturating_mul(count.saturating_sub(1)));
        editor.set_cursor_byte(clamp_normal_cursor(editor.text(), landed));
    }

    pub(super) fn apply_visual_replace(&mut self, editor: &mut ComposerEditor, ch: char) {
        let range = self.visual_byte_range(editor.text(), editor.cursor_byte());
        self.visual_anchor = None;
        self.reset_pending();
        self.mode = VimMode::Normal;
        let Some((start, end)) = range else {
            return;
        };
        if start >= end {
            return;
        }
        let Some(slice) = editor.text().get(start..end) else {
            return;
        };
        let mut replacement = String::with_capacity(slice.len());
        for grapheme in slice.graphemes(true) {
            if grapheme == "\n" || grapheme == "\r\n" || grapheme == "\r" {
                replacement.push_str(grapheme);
            } else {
                replacement.push(ch);
            }
        }
        editor.replace_range(start, end, &replacement);
        editor.set_cursor_byte(clamp_normal_cursor(editor.text(), start));
    }

    pub(super) fn apply_char_find(
        &mut self,
        editor: &mut ComposerEditor,
        kind: CharFindKind,
        target: char,
        count: usize,
        repeat_skip_adjacent: bool,
    ) {
        let cur = editor.cursor_byte();
        let text = editor.text();
        let op = self.pending_operator.take();
        let Some(dest) = find_char_motion(text, cur, kind, target, count, repeat_skip_adjacent)
        else {
            self.reset_pending();
            return;
        };
        if let Some(operator) = op {
            let (start, end) = if kind.is_forward() {
                let (_, _, line_end) = line_info_at(text, dest);
                (cur, next_grapheme_in_line(text, dest, line_end))
            } else {
                (dest, cur)
            };
            self.execute_char_operator(editor, operator, start, end);
        } else {
            editor.set_cursor_byte(dest);
        }
    }

    pub(super) fn apply_char_motion(
        &mut self,
        editor: &mut ComposerEditor,
        motion: char,
        count: usize,
    ) {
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
                'w' => {
                    let stop = if operator == VimOperator::Change {
                        motion_cw_end(text, cur, count)
                    } else {
                        motion_w_for_operator(text, cur, count)
                    };
                    (cur, stop)
                }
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

    pub(super) fn apply_line_motion(&mut self, editor: &mut ComposerEditor, target_line: usize) {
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

    pub(super) fn apply_linewise_operator(
        &mut self,
        editor: &mut ComposerEditor,
        op: VimOperator,
        count: usize,
    ) {
        let (cur_line, _, _) = line_info_at(editor.text(), editor.cursor_byte());
        let last_line = cur_line.saturating_add(count.saturating_sub(1));
        self.execute_line_span_operator(editor, op, cur_line, last_line);
    }

    pub(super) fn execute_line_span_operator(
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
                editor.begin_undo_group();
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

    pub(super) fn execute_char_operator(
        &mut self,
        editor: &mut ComposerEditor,
        op: VimOperator,
        start: usize,
        end: usize,
    ) {
        if start >= end {
            if op == VimOperator::Change {
                editor.begin_undo_group();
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
                editor.begin_undo_group();
                let deleted = editor.delete_byte_range(start, end);
                self.store_register(deleted, false);
                self.mode = VimMode::Insert;
            }
        }
    }

    pub(super) fn paste(&mut self, editor: &mut ComposerEditor, after: bool, count: usize) {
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
}
