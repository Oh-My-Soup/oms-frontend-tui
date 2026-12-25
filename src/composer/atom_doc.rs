//! `AtomDocument`: inline atomic chips for collapsed pastes, mentions, and attachments.

use super::attachments::ComposerAttachment;

/// Paste line threshold above which a pasted block auto-collapses into a `[Paste #N]` chip.
pub const LARGE_PASTE_MAX_LINES: usize = 10;

/// Paste character threshold above which a pasted block auto-collapses into a `[Paste #N]` chip.
pub const LARGE_PASTE_MAX_CHARS: usize = 1_000;

/// Maximum atomic chips permitted inside a single composer draft (`CS-37`).
pub const MAX_ATOMS_PER_DOCUMENT: usize = 128;

/// Semantic payload owned by an inline atomic chip inside an [`AtomDocument`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AtomKind {
    /// Auto-collapsed large paste expandable back into raw text or resolved on submission.
    Paste {
        paste_number: usize,
        content: String,
        line_count: usize,
        char_count: usize,
    },
    /// Inline atomic mention chip (e.g. `@src/main.rs`, `@m:claude`, `@git:HEAD`).
    Mention { scope: String, target: String },
    /// Inline atomic attachment reference chip.
    Attachment(ComposerAttachment),
}

impl AtomKind {
    pub(crate) fn approx_bytes(&self) -> usize {
        match self {
            Self::Paste { content, .. } => content.len(),
            Self::Mention { scope, target } => scope.len().saturating_add(target.len()),
            Self::Attachment(att) => att.label.len(),
        }
    }
}

/// An inline chip spanning exact UTF-8 byte range `[byte_start..byte_end]` in the draft text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PositionedAtom {
    pub id: u64,
    pub byte_start: usize,
    pub byte_end: usize,
    pub label: String,
    pub kind: AtomKind,
}

impl PositionedAtom {
    pub(crate) fn approx_bytes(&self) -> usize {
        self.label
            .len()
            .saturating_add(self.kind.approx_bytes())
            .saturating_add(32)
    }

    fn shifted(&self, delta: isize) -> Self {
        let mut cloned = self.clone();
        cloned.byte_start = cloned.byte_start.saturating_add_signed(delta);
        cloned.byte_end = cloned.byte_end.saturating_add_signed(delta);
        cloned
    }
}

/// Extracted or insertable slice of an [`AtomDocument`] carrying both display text and any
/// atomic chips positioned relative to `0..text.len()`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct AtomFragment {
    pub(crate) text: String,
    pub(crate) atoms: Vec<PositionedAtom>,
}

impl AtomFragment {
    pub(crate) fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            atoms: Vec::new(),
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.text.is_empty() && self.atoms.is_empty()
    }

    pub(crate) fn approx_bytes(&self) -> usize {
        self.text.len().saturating_add(
            self.atoms
                .iter()
                .map(PositionedAtom::approx_bytes)
                .fold(0usize, usize::saturating_add),
        )
    }

    /// Concatenate `self` followed by `other`, shifting `other`'s atom spans by `self.text.len()`.
    pub(crate) fn concat(&self, other: &Self) -> Self {
        let offset = self.text.len();
        let mut text = String::with_capacity(offset.saturating_add(other.text.len()));
        text.push_str(&self.text);
        text.push_str(&other.text);
        let mut atoms = Vec::with_capacity(self.atoms.len().saturating_add(other.atoms.len()));
        atoms.extend(self.atoms.iter().cloned());
        for atom in &other.atoms {
            let mut shifted = atom.clone();
            shifted.byte_start = shifted.byte_start.saturating_add(offset);
            shifted.byte_end = shifted.byte_end.saturating_add(offset);
            atoms.push(shifted);
        }
        Self { text, atoms }
    }

    /// Clip this fragment so display text fits within `max_text_bytes` and total payload bytes fit
    /// within `max_total_bytes` without slicing through UTF-8 scalars or atomic chips.
    pub(crate) fn clipped(&self, max_text_bytes: usize, max_total_bytes: usize) -> Self {
        let mut end = self.text.len().min(max_text_bytes);
        while end > 0 && !self.text.is_char_boundary(end) {
            end -= 1;
        }
        // Never slice through the interior of an atomic chip label.
        for atom in &self.atoms {
            if atom.byte_start < end && atom.byte_end > end {
                end = atom.byte_start;
                break;
            }
        }
        let clipped_text = self.text.get(..end).unwrap_or("").to_owned();
        let mut kept_atoms = Vec::new();
        let mut used_bytes = clipped_text.len();
        for atom in &self.atoms {
            if atom.byte_end > clipped_text.len() {
                break;
            }
            let atom_bytes = atom.approx_bytes();
            if used_bytes.saturating_add(atom_bytes) > max_total_bytes {
                // Stop before a chip that would overflow the byte cap; trim trailing label so we
                // never turn a paste chip silently into plain label text.
                let trim_to = atom.byte_start.min(clipped_text.len());
                let trimmed_text = clipped_text.get(..trim_to).unwrap_or("").to_owned();
                return Self {
                    text: trimmed_text,
                    atoms: kept_atoms,
                };
            }
            used_bytes = used_bytes.saturating_add(atom_bytes);
            kept_atoms.push(atom.clone());
        }
        Self {
            text: clipped_text,
            atoms: kept_atoms,
        }
    }
}

/// Draft text paired with positioned atomic chips that never split under cursor motion or deletion.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AtomDocument {
    text: String,
    atoms: Vec<PositionedAtom>,
    next_atom_id: u64,
    next_paste_number: usize,
}

impl AtomDocument {
    /// Construct an empty [`AtomDocument`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Construct an [`AtomDocument`] from plain text with no atomic chips.
    pub fn from_plain_text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }

    /// Current display text (including inline chip labels such as `[Paste #1 · 24 lines]`).
    pub fn text(&self) -> &str {
        &self.text
    }

    /// All positioned atomic chips in sorted ascending byte order.
    pub fn atoms(&self) -> &[PositionedAtom] {
        &self.atoms
    }

    /// Whether `raw` exceeds the large-paste collapse thresholds (`> 10` lines or `> 1,000` chars).
    pub fn should_collapse_paste(raw: &str) -> bool {
        let line_count = raw.split('\n').count();
        let char_count = raw.chars().count();
        line_count > LARGE_PASTE_MAX_LINES || char_count > LARGE_PASTE_MAX_CHARS
    }

    /// Whether an edit range `[from..to]` intersects any atomic chip.
    pub fn overlaps_atom(&self, from: usize, to: usize) -> bool {
        self.atoms
            .iter()
            .any(|atom| atom.byte_start < to && atom.byte_end > from)
    }

    /// Clamp a candidate cursor offset `next` (moving from `prev`) so it lands on a valid
    /// UTF-8 char boundary and never inside an atomic chip.
    pub fn clamp_cursor(&self, next: usize, prev: usize) -> usize {
        let clamped = if next > prev {
            self.ceil_char_boundary(next)
        } else {
            self.floor_char_boundary(next)
        };
        for atom in &self.atoms {
            if clamped <= atom.byte_start {
                break;
            }
            if clamped < atom.byte_end {
                return if clamped < prev {
                    atom.byte_start
                } else {
                    atom.byte_end
                };
            }
        }
        clamped
    }

    /// Snap a deletion range `[from..to]` outward to valid UTF-8 char boundaries and to encompass
    /// any partially intersected atomic chips.
    pub fn snap_range(&self, from: usize, to: usize) -> (usize, usize) {
        let mut start = self.floor_char_boundary(from);
        let mut end = if to <= from {
            start
        } else {
            self.ceil_char_boundary(to).max(start)
        };
        if start == end {
            return (start, end);
        }
        for atom in &self.atoms {
            if atom.byte_start >= end {
                break;
            }
            if atom.byte_end > start {
                start = start.min(atom.byte_start);
                end = end.max(atom.byte_end);
            }
        }
        (start, end)
    }

    /// Insert a new atomic chip at `cursor_byte`, returning `(new_cursor_byte, atom_id)`.
    ///
    /// When [`MAX_ATOMS_PER_DOCUMENT`] has already been reached, falls back to inserting the
    /// full payload text verbatim (never dropping collapsed paste content) with `atom_id == 0`.
    pub fn insert_atom(
        &mut self,
        cursor_byte: usize,
        label: impl Into<String>,
        kind: AtomKind,
    ) -> (usize, u64) {
        let insert_at = self.clamp_cursor(cursor_byte, cursor_byte);
        let label = label.into();
        if self.atoms.len() >= MAX_ATOMS_PER_DOCUMENT {
            let fallback_text = match &kind {
                AtomKind::Paste { content, .. } => content.as_str(),
                AtomKind::Mention { .. } | AtomKind::Attachment(_) => label.as_str(),
            };
            let (_, new_cursor, _) = self.replace_plain_range(insert_at, insert_at, fallback_text);
            return (new_cursor, 0);
        }
        self.next_atom_id = self.next_atom_id.saturating_add(1);
        let id = self.next_atom_id;
        let len = label.len();
        self.text.insert_str(insert_at, &label);
        self.shift_atoms_after(insert_at, len);
        let atom = PositionedAtom {
            id,
            byte_start: insert_at,
            byte_end: insert_at.saturating_add(len),
            label,
            kind,
        };
        let pos = self
            .atoms
            .partition_point(|existing| existing.byte_start < insert_at);
        self.atoms.insert(pos, atom);
        (insert_at.saturating_add(len), id)
    }

    /// Collapse `content` into an inline `[Paste #N · ...]` chip at `cursor_byte`.
    ///
    /// If [`MAX_ATOMS_PER_DOCUMENT`] has been reached, inserts `content` verbatim as plain text
    /// without dropping data and returns `(new_cursor, 0)`.
    pub fn insert_collapsed_paste(
        &mut self,
        cursor_byte: usize,
        content: String,
    ) -> (usize, usize) {
        if self.atoms.len() >= MAX_ATOMS_PER_DOCUMENT {
            let (_, new_cursor, _) = self.replace_plain_range(cursor_byte, cursor_byte, &content);
            return (new_cursor, 0);
        }
        self.next_paste_number = self.next_paste_number.saturating_add(1);
        let paste_number = self.next_paste_number;
        let line_count = content.split('\n').count();
        let char_count = content.chars().count();
        let label = if line_count > LARGE_PASTE_MAX_LINES {
            format!("[Paste #{paste_number} · {line_count} lines]")
        } else {
            format!("[Paste #{paste_number} · {char_count} chars]")
        };
        let (new_cursor, _) = self.insert_atom(
            cursor_byte,
            label,
            AtomKind::Paste {
                paste_number,
                content,
                line_count,
                char_count,
            },
        );
        (new_cursor, paste_number)
    }

    /// Expand a collapsed `[Paste #N]` chip back into editable plain text inside the document.
    ///
    /// Returns the new caret byte offset at the end of the expanded text if found.
    pub fn expand_paste_chip(&mut self, paste_number: usize) -> Option<usize> {
        let idx = self.atoms.iter().position(|atom| {
            matches!(
                atom.kind,
                AtomKind::Paste {
                    paste_number: num,
                    ..
                } if num == paste_number
            )
        })?;
        let atom = self.atoms.remove(idx);
        let AtomKind::Paste { content, .. } = atom.kind else {
            return None;
        };
        let old_len = atom.byte_end.saturating_sub(atom.byte_start);
        let new_len = content.len();
        self.text
            .replace_range(atom.byte_start..atom.byte_end, &content);
        for later in self.atoms.iter_mut().skip(idx) {
            later.byte_start = later
                .byte_start
                .saturating_sub(old_len)
                .saturating_add(new_len);
            later.byte_end = later
                .byte_end
                .saturating_sub(old_len)
                .saturating_add(new_len);
        }
        Some(atom.byte_start.saturating_add(new_len))
    }

    /// Replace range `[from..to]` (snapping outward over intersected atoms) with plain text `insert`.
    /// Returns `(snapped_start, new_cursor_end, removed_text)`.
    pub fn replace_plain_range(
        &mut self,
        from: usize,
        to: usize,
        insert: &str,
    ) -> (usize, usize, String) {
        let (start, end, removed) = self.replace_range_extract_fragment(from, to, insert);
        (start, end, removed.text)
    }

    /// Replace range `[from..to]` (snapping outward over intersected atoms) with plain text `insert`,
    /// returning `(snapped_start, new_cursor_end, removed_fragment)` with all removed atoms preserved
    /// relative to `0..removed_fragment.text.len()`.
    pub(crate) fn replace_range_extract_fragment(
        &mut self,
        from: usize,
        to: usize,
        insert: &str,
    ) -> (usize, usize, AtomFragment) {
        let (start, end) = if from == to {
            let safe = self.clamp_cursor(from, from);
            (safe, safe)
        } else {
            self.snap_range(from, to)
        };
        let removed_text = self.text.get(start..end).unwrap_or("").to_owned();
        let neg_start = isize::try_from(start)
            .ok()
            .and_then(isize::checked_neg)
            .unwrap_or(0);
        let mut removed_atoms = Vec::new();
        let mut kept_atoms = Vec::with_capacity(self.atoms.len());
        let removed_len = end.saturating_sub(start);
        let inserted_len = insert.len();
        for mut atom in self.atoms.drain(..) {
            if atom.byte_end <= start {
                kept_atoms.push(atom);
            } else if atom.byte_start >= end {
                atom.byte_start = atom
                    .byte_start
                    .saturating_sub(removed_len)
                    .saturating_add(inserted_len);
                atom.byte_end = atom
                    .byte_end
                    .saturating_sub(removed_len)
                    .saturating_add(inserted_len);
                kept_atoms.push(atom);
            } else {
                removed_atoms.push(atom.shifted(neg_start));
            }
        }
        self.text.replace_range(start..end, insert);
        self.atoms = kept_atoms;
        (
            start,
            start.saturating_add(inserted_len),
            AtomFragment {
                text: removed_text,
                atoms: removed_atoms,
            },
        )
    }

    /// Replace range `[from..to]` (snapping outward over intersected atoms) with `fragment`,
    /// restoring its inline atomic chips with fresh IDs while enforcing [`MAX_ATOMS_PER_DOCUMENT`].
    ///
    /// Returns `(snapped_start, new_cursor_end)`.
    pub(crate) fn replace_range_with_fragment(
        &mut self,
        from: usize,
        to: usize,
        fragment: &AtomFragment,
    ) -> (usize, usize) {
        let (start, end) = if from == to {
            let safe = self.clamp_cursor(from, from);
            (safe, safe)
        } else {
            self.snap_range(from, to)
        };
        let remaining_existing = self
            .atoms
            .iter()
            .filter(|atom| atom.byte_end <= start || atom.byte_start >= end)
            .count();
        let mut atom_budget = MAX_ATOMS_PER_DOCUMENT.saturating_sub(remaining_existing);

        // Build the concrete inserted text & positioned atoms relative to `start`. Any paste atom
        // that would exceed `MAX_ATOMS_PER_DOCUMENT` expands to its full content so data is never lost.
        let mut inserted_text = String::with_capacity(fragment.text.len());
        let mut inserted_atoms = Vec::with_capacity(fragment.atoms.len().min(atom_budget));
        let mut frag_cursor = 0usize;
        for atom in &fragment.atoms {
            if atom.byte_start < frag_cursor || atom.byte_end > fragment.text.len() {
                continue;
            }
            if let Some(before) = fragment.text.get(frag_cursor..atom.byte_start) {
                inserted_text.push_str(before);
            }
            if atom_budget > 0 {
                atom_budget -= 1;
                self.next_atom_id = self.next_atom_id.saturating_add(1);
                let chip_start = start.saturating_add(inserted_text.len());
                let chip_text = fragment
                    .text
                    .get(atom.byte_start..atom.byte_end)
                    .unwrap_or(atom.label.as_str());
                inserted_text.push_str(chip_text);
                let chip_end = start.saturating_add(inserted_text.len());
                inserted_atoms.push(PositionedAtom {
                    id: self.next_atom_id,
                    byte_start: chip_start,
                    byte_end: chip_end,
                    label: atom.label.clone(),
                    kind: atom.kind.clone(),
                });
            } else {
                match &atom.kind {
                    AtomKind::Paste { content, .. } => inserted_text.push_str(content),
                    AtomKind::Mention { .. } | AtomKind::Attachment(_) => {
                        inserted_text.push_str(&atom.label);
                    }
                }
            }
            frag_cursor = atom.byte_end;
        }
        if let Some(tail) = fragment.text.get(frag_cursor..) {
            inserted_text.push_str(tail);
        }

        let removed_len = end.saturating_sub(start);
        let inserted_len = inserted_text.len();
        self.text.replace_range(start..end, &inserted_text);

        let mut next_atoms =
            Vec::with_capacity(remaining_existing.saturating_add(inserted_atoms.len()));
        let mut inserted_slot = Some(inserted_atoms);
        for mut atom in self.atoms.drain(..) {
            if atom.byte_end <= start {
                next_atoms.push(atom);
            } else if atom.byte_start >= end {
                if let Some(new_chips) = inserted_slot.take() {
                    next_atoms.extend(new_chips);
                }
                atom.byte_start = atom
                    .byte_start
                    .saturating_sub(removed_len)
                    .saturating_add(inserted_len);
                atom.byte_end = atom
                    .byte_end
                    .saturating_sub(removed_len)
                    .saturating_add(inserted_len);
                next_atoms.push(atom);
            }
        }
        if let Some(new_chips) = inserted_slot.take() {
            next_atoms.extend(new_chips);
        }
        self.atoms = next_atoms;
        (start, start.saturating_add(inserted_len))
    }

    /// Replace the entire document with plain text, clearing all atoms.
    pub fn set_plain_text(&mut self, text: String) {
        self.text = text;
        self.atoms.clear();
    }

    /// Restore text and positioned atoms from an undo/redo snapshot.
    pub(crate) fn restore_snapshot(&mut self, text: String, atoms: Vec<PositionedAtom>) {
        self.text = text;
        self.atoms = atoms;
    }

    /// Expand all `[Paste #N]` chips into their full payload text for submission.
    pub fn expand_for_submission(&self) -> String {
        if self.atoms.is_empty() {
            return self.text.clone();
        }
        let mut expanded = String::with_capacity(self.text.len());
        let mut cursor = 0usize;
        for atom in &self.atoms {
            if let Some(before) = self.text.get(cursor..atom.byte_start) {
                expanded.push_str(before);
            }
            match &atom.kind {
                AtomKind::Paste { content, .. } => expanded.push_str(content),
                AtomKind::Mention { .. } | AtomKind::Attachment(_) => {
                    expanded.push_str(&atom.label);
                }
            }
            cursor = atom.byte_end;
        }
        if let Some(tail) = self.text.get(cursor..) {
            expanded.push_str(tail);
        }
        expanded
    }

    /// Find the paste chip immediately before or under `cursor_byte`, if any.
    pub fn paste_chip_at_or_before(&self, cursor_byte: usize) -> Option<usize> {
        self.atoms.iter().find_map(|atom| {
            let touches = cursor_byte == atom.byte_end
                || (cursor_byte >= atom.byte_start && cursor_byte < atom.byte_end);
            if !touches {
                return None;
            }
            match atom.kind {
                AtomKind::Paste { paste_number, .. } => Some(paste_number),
                AtomKind::Mention { .. } | AtomKind::Attachment(_) => None,
            }
        })
    }

    fn floor_char_boundary(&self, offset: usize) -> usize {
        let mut idx = offset.min(self.text.len());
        while idx > 0 && !self.text.is_char_boundary(idx) {
            idx -= 1;
        }
        idx
    }

    fn ceil_char_boundary(&self, offset: usize) -> usize {
        let mut idx = offset.min(self.text.len());
        while idx < self.text.len() && !self.text.is_char_boundary(idx) {
            idx += 1;
        }
        idx
    }

    fn shift_atoms_after(&mut self, at: usize, delta: usize) {
        for atom in &mut self.atoms {
            if atom.byte_start >= at {
                atom.byte_start = atom.byte_start.saturating_add(delta);
                atom.byte_end = atom.byte_end.saturating_add(delta);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_paste_collapses_snaps_atomically_and_expands_on_submit() {
        let big = (1..=12)
            .map(|num| format!("row-{num}"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(AtomDocument::should_collapse_paste(&big));
        assert!(!AtomDocument::should_collapse_paste("short\ntext"));

        let mut doc = AtomDocument::from_plain_text("see ");
        let (cursor, paste_num) = doc.insert_collapsed_paste(doc.text().len(), big.clone());
        assert_eq!(paste_num, 1);
        assert_eq!(doc.text(), "see [Paste #1 · 12 lines]");
        assert_eq!(cursor, doc.text().len());

        // Cursor clamped out of interior of chip
        assert_eq!(doc.clamp_cursor(8, cursor), 4);
        assert_eq!(doc.clamp_cursor(8, 4), cursor);

        // Expansion produces full text
        assert_eq!(doc.expand_for_submission(), format!("see {big}"));

        // Deleting 1 byte inside chip removes the entire chip atomically
        let (start, end, _) = doc.replace_plain_range(cursor - 1, cursor, "");
        assert_eq!((start, end), (4, 4));
        assert_eq!(doc.text(), "see ");
        assert_eq!(doc.atoms(), []);
    }

    #[test]
    fn paste_chip_can_be_expanded_in_place_for_editing() {
        let mut doc = AtomDocument::from_plain_text("before  after");
        let (_, paste_num) = doc.insert_collapsed_paste(7, "line1\nline2".to_owned());
        assert_eq!(doc.text(), "before [Paste #1 · 11 chars] after");
        let new_cursor = doc.expand_paste_chip(paste_num).expect("expanded");
        assert_eq!(doc.text(), "before line1\nline2 after");
        assert_eq!(new_cursor, 7 + "line1\nline2".len());
        assert_eq!(doc.atoms(), []);
    }
}
