//! Bounded composer undo/redo history (`Ctrl+-` undo, `Ctrl+^` redo, `CS-37`).

use std::collections::VecDeque;

use super::atom_doc::PositionedAtom;

/// Maximum undo snapshots retained per composer (`CS-37`).
pub const MAX_UNDO_DEPTH: usize = 128;

/// Maximum cumulative text bytes retained across undo + redo stacks (`CS-37`).
pub const MAX_UNDO_TOTAL_BYTES: usize = 2 * 1024 * 1024;

/// A single restorable composer snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UndoSnapshot {
    pub(crate) text: String,
    pub(crate) cursor_byte: usize,
    pub(crate) atoms: Vec<PositionedAtom>,
}

impl UndoSnapshot {
    fn approx_bytes(&self) -> usize {
        self.text.len().saturating_add(
            self.atoms
                .iter()
                .map(PositionedAtom::approx_bytes)
                .fold(0usize, usize::saturating_add),
        )
    }
}

/// Bounded undo/redo stack enforcing both depth and memory caps.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct UndoStack {
    undo: VecDeque<UndoSnapshot>,
    redo: Vec<UndoSnapshot>,
    total_bytes: usize,
}

impl UndoStack {
    pub(crate) fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.total_bytes = 0;
    }

    /// Record the state BEFORE an edit and clear any invalidated redo branch.
    pub(crate) fn record(&mut self, snapshot: UndoSnapshot) {
        for dropped in self.redo.drain(..) {
            self.total_bytes = self.total_bytes.saturating_sub(dropped.approx_bytes());
        }
        if self
            .undo
            .back()
            .is_some_and(|last| last.text == snapshot.text && last.atoms == snapshot.atoms)
        {
            return;
        }
        let added = snapshot.approx_bytes();
        self.undo.push_back(snapshot);
        self.total_bytes = self.total_bytes.saturating_add(added);
        self.evict_if_over_budget();
    }

    /// Pop the previous snapshot, pushing `current` onto the redo stack.
    pub(crate) fn undo(&mut self, current: UndoSnapshot) -> Option<UndoSnapshot> {
        let prev = self.undo.pop_back()?;
        self.total_bytes = self.total_bytes.saturating_sub(prev.approx_bytes());
        let cur_bytes = current.approx_bytes();
        self.redo.push(current);
        self.total_bytes = self.total_bytes.saturating_add(cur_bytes);
        self.evict_if_over_budget();
        Some(prev)
    }

    /// Pop the next redo snapshot, pushing `current` onto the undo stack.
    pub(crate) fn redo(&mut self, current: UndoSnapshot) -> Option<UndoSnapshot> {
        let next = self.redo.pop()?;
        self.total_bytes = self.total_bytes.saturating_sub(next.approx_bytes());
        let cur_bytes = current.approx_bytes();
        self.undo.push_back(current);
        self.total_bytes = self.total_bytes.saturating_add(cur_bytes);
        self.evict_if_over_budget();
        Some(next)
    }

    pub(crate) fn undo_len(&self) -> usize {
        self.undo.len()
    }

    pub(crate) fn redo_len(&self) -> usize {
        self.redo.len()
    }

    /// Discard trailing undo snapshots matching `predicate`, keeping byte accounting exact.
    pub(crate) fn discard_trailing_while(
        &mut self,
        mut predicate: impl FnMut(&UndoSnapshot) -> bool,
    ) {
        while self.undo.back().is_some_and(&mut predicate) {
            if let Some(dropped) = self.undo.pop_back() {
                self.total_bytes = self.total_bytes.saturating_sub(dropped.approx_bytes());
            }
        }
    }

    /// Pop the most recent undo snapshot if `predicate` holds, updating byte accounting.
    pub(crate) fn pop_back_if(&mut self, predicate: impl FnOnce(&UndoSnapshot) -> bool) -> bool {
        if self.undo.back().is_some_and(predicate) {
            if let Some(dropped) = self.undo.pop_back() {
                self.total_bytes = self.total_bytes.saturating_sub(dropped.approx_bytes());
                return true;
            }
        }
        false
    }

    fn evict_if_over_budget(&mut self) {
        while self.undo.len() > MAX_UNDO_DEPTH
            || (self.total_bytes > MAX_UNDO_TOTAL_BYTES && self.undo.len() > 1)
        {
            if let Some(oldest) = self.undo.pop_front() {
                self.total_bytes = self.total_bytes.saturating_sub(oldest.approx_bytes());
            } else {
                break;
            }
        }
    }
}
