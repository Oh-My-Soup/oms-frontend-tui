//! Active keybinding registry, conflict detection, and binding-aware `/hotkeys` formatting.

use std::{collections::BTreeMap, fs, io::Read, path::Path};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::{
    chord::KeyChord,
    parser::{KeybindingLoadError, parse_keybindings_yaml_or_json},
};
use crate::tsp::sanitize_single_line;

/// Scope in which a keybinding is evaluated for conflict detection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum KeybindingScope {
    Global,
    Composer,
    Transcript,
    Queue,
    Overlay,
}

impl KeybindingScope {
    /// Human-readable group title shown in `/hotkeys`.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Global => "Global & Session",
            Self::Composer => "Composer & Editing",
            Self::Transcript => "Transcript & Search",
            Self::Queue => "Steering & Queue",
            Self::Overlay => "Overlays & Pickers",
        }
    }
}

/// Canonical bindable action identifiers matching upstream `oh-my-soup` `keybindings.yml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum KeyActionId {
    AppInterrupt,
    AppClear,
    AppExit,
    AppSuspend,
    AppDisplayReset,
    AppThinkingCycle,
    AppThinkingToggle,
    AppThinkingSelect,
    AppModelSelect,
    AppModelSelectTemporary,
    AppAgentsHub,
    AppToolsExpand,
    AppToolsToggleVisibility,
    AppEditorExternal,
    AppMessageSteer,
    AppMessageFollowUp,
    AppMessageDequeue,
    AppRetry,
    AppClipboardPasteTextRaw,
    AppHistorySearch,
    AppTranscriptPageUp,
    AppTranscriptPageDown,
    AppTranscriptSearch,
    AppTranscriptTop,
    AppTranscriptBottom,
    AppLinksHint,
    AppTreeGraph,
    AppBtwInject,
    AppVimToggle,
    TuiInputSubmit,
    TuiInputNewLine,
}

impl KeyActionId {
    /// All canonical actions in display order.
    pub const ALL: [Self; 31] = [
        Self::AppInterrupt,
        Self::AppClear,
        Self::AppExit,
        Self::AppSuspend,
        Self::AppDisplayReset,
        Self::AppThinkingCycle,
        Self::AppThinkingToggle,
        Self::AppThinkingSelect,
        Self::AppModelSelect,
        Self::AppModelSelectTemporary,
        Self::AppAgentsHub,
        Self::AppToolsExpand,
        Self::AppToolsToggleVisibility,
        Self::AppEditorExternal,
        Self::AppMessageSteer,
        Self::AppMessageFollowUp,
        Self::AppMessageDequeue,
        Self::AppRetry,
        Self::AppClipboardPasteTextRaw,
        Self::AppHistorySearch,
        Self::AppTranscriptPageUp,
        Self::AppTranscriptPageDown,
        Self::AppTranscriptSearch,
        Self::AppTranscriptTop,
        Self::AppTranscriptBottom,
        Self::AppLinksHint,
        Self::AppTreeGraph,
        Self::AppBtwInject,
        Self::AppVimToggle,
        Self::TuiInputSubmit,
        Self::TuiInputNewLine,
    ];

    /// Namespaced configuration identifier written in `keybindings.yml`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AppInterrupt => "app.interrupt",
            Self::AppClear => "app.clear",
            Self::AppExit => "app.exit",
            Self::AppSuspend => "app.suspend",
            Self::AppDisplayReset => "app.display.reset",
            Self::AppThinkingCycle => "app.thinking.cycle",
            Self::AppThinkingToggle => "app.thinking.toggle",
            Self::AppThinkingSelect => "app.thinking.select",
            Self::AppModelSelect => "app.model.select",
            Self::AppModelSelectTemporary => "app.model.selectTemporary",
            Self::AppAgentsHub => "app.agents.hub",
            Self::AppToolsExpand => "app.tools.expand",
            Self::AppToolsToggleVisibility => "app.tools.toggleVisibility",
            Self::AppEditorExternal => "app.editor.external",
            Self::AppMessageSteer => "app.message.steer",
            Self::AppMessageFollowUp => "app.message.followUp",
            Self::AppMessageDequeue => "app.message.dequeue",
            Self::AppRetry => "app.retry",
            Self::AppClipboardPasteTextRaw => "app.clipboard.pasteTextRaw",
            Self::AppHistorySearch => "app.history.search",
            Self::AppTranscriptPageUp => "app.transcript.pageUp",
            Self::AppTranscriptPageDown => "app.transcript.pageDown",
            Self::AppTranscriptSearch => "app.transcript.search",
            Self::AppTranscriptTop => "app.transcript.top",
            Self::AppTranscriptBottom => "app.transcript.bottom",
            Self::AppLinksHint => "app.links.hint",
            Self::AppTreeGraph => "app.tree.graph",
            Self::AppBtwInject => "app.btw.inject",
            Self::AppVimToggle => "app.vim.toggle",
            Self::TuiInputSubmit => "tui.input.submit",
            Self::TuiInputNewLine => "tui.input.newLine",
        }
    }

    /// Resolve a canonical namespaced action identifier.
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        Self::ALL
            .into_iter()
            .find(|action| action.as_str().eq_ignore_ascii_case(trimmed))
    }

    /// Evaluation scope used for conflict detection.
    pub const fn scope(self) -> KeybindingScope {
        match self {
            Self::AppInterrupt
            | Self::AppClear
            | Self::AppExit
            | Self::AppSuspend
            | Self::AppDisplayReset
            | Self::AppThinkingCycle
            | Self::AppThinkingToggle
            | Self::AppThinkingSelect
            | Self::AppModelSelect
            | Self::AppModelSelectTemporary
            | Self::AppAgentsHub
            | Self::AppToolsExpand
            | Self::AppToolsToggleVisibility
            | Self::AppRetry => KeybindingScope::Global,
            Self::AppEditorExternal
            | Self::AppClipboardPasteTextRaw
            | Self::AppHistorySearch
            | Self::AppVimToggle
            | Self::TuiInputSubmit
            | Self::TuiInputNewLine => KeybindingScope::Composer,
            Self::AppTranscriptPageUp
            | Self::AppTranscriptPageDown
            | Self::AppTranscriptSearch
            | Self::AppTranscriptTop
            | Self::AppTranscriptBottom
            | Self::AppLinksHint => KeybindingScope::Transcript,
            Self::AppMessageSteer | Self::AppMessageFollowUp | Self::AppMessageDequeue => {
                KeybindingScope::Queue
            }
            Self::AppTreeGraph | Self::AppBtwInject => KeybindingScope::Overlay,
        }
    }

    /// Human-readable description shown in `/hotkeys`.
    pub const fn description(self) -> &'static str {
        match self {
            Self::AppInterrupt => "Interrupt running turn / double-Esc rewind",
            Self::AppClear => "Clear draft, cancel turn, or quit",
            Self::AppExit => "Exit on empty draft (EOF)",
            Self::AppSuspend => "Suspend terminal session",
            Self::AppDisplayReset => "Force full screen redraw",
            Self::AppThinkingCycle => "Cycle thinking effort level",
            Self::AppThinkingToggle => "Toggle thinking trace visibility",
            Self::AppThinkingSelect => "Open thinking effort selector",
            Self::AppModelSelect => "Open persistent model picker",
            Self::AppModelSelectTemporary => "Open temporary session model picker",
            Self::AppAgentsHub => "Open unified agent/model hub",
            Self::AppToolsExpand => "Toggle expanded tool & thinking output",
            Self::AppToolsToggleVisibility => "Cycle tool card visibility (collapsed/full/hidden)",
            Self::AppEditorExternal => "Open draft in external $VISUAL/$EDITOR",
            Self::AppMessageSteer => "Send immediate mid-turn steering message",
            Self::AppMessageFollowUp => "Queue follow-up message after current turn",
            Self::AppMessageDequeue => "Dequeue latest queued message back into composer",
            Self::AppRetry => "Retry last turn",
            Self::AppClipboardPasteTextRaw => "Arm raw paste (disable large-paste collapse)",
            Self::AppHistorySearch => "Fuzzy search prompt history",
            Self::AppTranscriptPageUp => "Scroll transcript up one page",
            Self::AppTranscriptPageDown => "Scroll transcript down one page",
            Self::AppTranscriptSearch => "Incremental search inside transcript",
            Self::AppTranscriptTop => "Jump transcript to top",
            Self::AppTranscriptBottom => "Jump transcript to bottom",
            Self::AppLinksHint => "Toggle link hints / open link browser",
            Self::AppTreeGraph => "Open visual branch graph picker",
            Self::AppBtwInject => "Inject /btw answer as steering prompt",
            Self::AppVimToggle => "Toggle Vim modal editing mode",
            Self::TuiInputSubmit => "Submit composer prompt or command",
            Self::TuiInputNewLine => "Insert newline inside composer",
        }
    }

    /// Default chords for this action.
    pub fn default_chords(self) -> Vec<KeyChord> {
        match self {
            Self::AppInterrupt => vec![KeyChord::plain(KeyCode::Esc)],
            Self::AppClear => vec![KeyChord::ctrl(KeyCode::Char('c'))],
            Self::AppExit => vec![KeyChord::ctrl(KeyCode::Char('d'))],
            Self::AppSuspend => vec![KeyChord::ctrl(KeyCode::Char('z'))],
            Self::AppDisplayReset => vec![KeyChord::alt(KeyCode::Char('l'))],
            Self::AppThinkingCycle => vec![KeyChord::plain(KeyCode::BackTab)],
            Self::AppThinkingToggle => vec![KeyChord::ctrl(KeyCode::Char('t'))],
            Self::AppThinkingSelect => vec![KeyChord::alt(KeyCode::Char('t'))],
            Self::AppModelSelect => vec![KeyChord::alt(KeyCode::Char('m'))],
            Self::AppModelSelectTemporary => vec![KeyChord::alt(KeyCode::Char('p'))],
            Self::AppAgentsHub => vec![
                KeyChord::alt(KeyCode::Char('a')),
                KeyChord::ctrl(KeyCode::Char('s')),
            ],
            Self::AppToolsExpand => vec![KeyChord::ctrl(KeyCode::Char('o'))],
            Self::AppToolsToggleVisibility => vec![KeyChord::new(
                KeyCode::Char('o'),
                KeyModifiers::CONTROL | KeyModifiers::SHIFT,
            )],
            Self::AppEditorExternal => vec![KeyChord::ctrl(KeyCode::Char('g'))],
            Self::AppMessageSteer => vec![KeyChord::ctrl(KeyCode::Enter)],
            Self::AppMessageFollowUp => vec![KeyChord::ctrl(KeyCode::Char('q'))],
            Self::AppMessageDequeue => {
                vec![KeyChord::alt(KeyCode::Up), KeyChord::shift(KeyCode::Up)]
            }
            Self::AppRetry => vec![
                KeyChord::plain(KeyCode::F(5)),
                KeyChord::alt(KeyCode::Char('r')),
            ],
            Self::AppClipboardPasteTextRaw => vec![KeyChord::new(
                KeyCode::Char('v'),
                KeyModifiers::CONTROL | KeyModifiers::SHIFT,
            )],
            Self::AppHistorySearch => vec![KeyChord::ctrl(KeyCode::Char('r'))],
            Self::AppTranscriptPageUp => vec![KeyChord::plain(KeyCode::PageUp)],
            Self::AppTranscriptPageDown => vec![KeyChord::plain(KeyCode::PageDown)],
            Self::AppTranscriptSearch => vec![KeyChord::alt(KeyCode::Char('/'))],
            Self::AppTranscriptTop => vec![KeyChord::ctrl(KeyCode::Home)],
            Self::AppTranscriptBottom => vec![KeyChord::ctrl(KeyCode::End)],
            Self::AppLinksHint => vec![KeyChord::alt(KeyCode::Char('o'))],
            Self::AppTreeGraph => vec![KeyChord::alt(KeyCode::Char('b'))],
            Self::AppBtwInject => vec![KeyChord::alt(KeyCode::Char('i'))],
            Self::AppVimToggle => vec![KeyChord::alt(KeyCode::Char('v'))],
            Self::TuiInputSubmit => vec![
                KeyChord::plain(KeyCode::Enter),
                KeyChord::ctrl(KeyCode::Char('m')),
            ],
            Self::TuiInputNewLine => vec![
                KeyChord::shift(KeyCode::Enter),
                KeyChord::alt(KeyCode::Enter),
                KeyChord::ctrl(KeyCode::Char('j')),
            ],
        }
    }
}

/// A detected conflict where two or more actions share the same chord in the same scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeybindingConflict {
    pub scope: KeybindingScope,
    pub chord: KeyChord,
    pub actions: Vec<KeyActionId>,
}

/// One row displayed in the binding-aware `/hotkeys` overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HotkeyDisplayRow {
    pub action: KeyActionId,
    pub scope: KeybindingScope,
    pub keys_label: String,
    pub description: &'static str,
    pub is_overridden: bool,
    pub has_conflict: bool,
}

/// Active keybinding map with user `keybindings.yml` overrides, fallback to defaults,
/// unknown-action diagnostics, and conflict detection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeybindingMap {
    bindings: BTreeMap<KeyActionId, Vec<KeyChord>>,
    overridden: BTreeMap<KeyActionId, bool>,
    unknown_actions: Vec<String>,
}

impl Default for KeybindingMap {
    fn default() -> Self {
        Self::defaults()
    }
}

impl KeybindingMap {
    /// Construct the default keybinding map with all built-in shortcuts.
    pub fn defaults() -> Self {
        let mut bindings = BTreeMap::new();
        for action in KeyActionId::ALL {
            bindings.insert(action, action.default_chords());
        }
        Self {
            bindings,
            overridden: BTreeMap::new(),
            unknown_actions: Vec::new(),
        }
    }

    /// Parse a user `keybindings.yml` (or legacy JSON) document and layer overrides on top of defaults.
    pub fn from_yaml_str(raw: &str) -> Result<Self, KeybindingLoadError> {
        let parsed = parse_keybindings_yaml_or_json(raw)?;
        let mut map = Self::defaults();
        for (raw_name, chords) in parsed {
            if let Some(action) = KeyActionId::parse(&raw_name) {
                map.bindings.insert(action, chords);
                map.overridden.insert(action, true);
            } else {
                map.unknown_actions.push(sanitize_single_line(&raw_name));
            }
        }
        Ok(map)
    }

    /// Load `keybindings.yml` from an explicit file path.
    ///
    /// Fails closed on symlinks, non-regular files (directories/FIFOs/devices), TOCTOU file
    /// swaps, or files exceeding [`super::parser::MAX_KEYBINDINGS_FILE_BYTES`].
    pub fn load_from_path(path: &Path) -> Result<Self, KeybindingLoadError> {
        let raw = read_bounded_regular_file(path, super::parser::MAX_KEYBINDINGS_FILE_BYTES)?;
        Self::from_yaml_str(&raw)
    }

    /// Load keybindings from a config directory (`keybindings.yml`, then `.yaml`, then legacy `.json`).
    /// Returns [`Self::defaults`] if no file exists.
    pub fn load_from_dir(dir: &Path) -> Result<Self, KeybindingLoadError> {
        for filename in ["keybindings.yml", "keybindings.yaml", "keybindings.json"] {
            let candidate = dir.join(filename);
            match fs::symlink_metadata(&candidate) {
                Ok(_) => return Self::load_from_path(&candidate),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => return Err(KeybindingLoadError::Io(err.to_string())),
            }
        }
        Ok(Self::defaults())
    }

    /// Override the bindings for a single action programmatically.
    pub fn set_binding(&mut self, action: KeyActionId, chords: Vec<KeyChord>) {
        self.bindings.insert(action, chords);
        self.overridden.insert(action, true);
    }

    /// Layer `overrides` on top of `self` (profile inheritance).
    pub fn merge_over(&self, overrides: &Self) -> Self {
        let mut merged = self.clone();
        for (&action, &is_overridden) in &overrides.overridden {
            if is_overridden {
                if let Some(chords) = overrides.bindings.get(&action) {
                    merged.bindings.insert(action, chords.clone());
                    merged.overridden.insert(action, true);
                }
            }
        }
        merged
            .unknown_actions
            .extend(overrides.unknown_actions.iter().cloned());
        merged
    }

    /// Active chords bound to `action`.
    pub fn bindings_for(&self, action: KeyActionId) -> &[KeyChord] {
        self.bindings.get(&action).map_or(&[], Vec::as_slice)
    }

    /// Whether `action` has been overridden from its built-in default.
    pub fn is_overridden(&self, action: KeyActionId) -> bool {
        self.overridden.get(&action).copied().unwrap_or(false)
    }

    /// Unrecognized action names encountered in the loaded config file.
    pub fn unknown_actions(&self) -> &[String] {
        &self.unknown_actions
    }

    /// Whether `event` matches any active chord bound to `action`.
    pub fn matches(&self, action: KeyActionId, event: KeyEvent) -> bool {
        self.bindings_for(action)
            .iter()
            .any(|chord| chord.matches(event))
    }

    /// Whether any action other than `excluded` was explicitly overridden to match `event`.
    pub(crate) fn has_other_override_matching(
        &self,
        excluded: KeyActionId,
        event: KeyEvent,
    ) -> bool {
        KeyActionId::ALL.into_iter().any(|action| {
            action != excluded && self.is_overridden(action) && self.matches(action, event)
        })
    }

    /// Whether any composer-level action (`TuiInputSubmit`, `TuiInputNewLine`, `AppInterrupt`)
    /// is currently bound to `event`.
    pub(crate) fn matches_composer_action(&self, event: KeyEvent) -> bool {
        [
            KeyActionId::TuiInputSubmit,
            KeyActionId::TuiInputNewLine,
            KeyActionId::AppInterrupt,
        ]
        .into_iter()
        .any(|action| self.matches(action, event))
    }

    /// Find the first matching action in `scope` for `event`.
    pub fn action_for_in_scope(
        &self,
        scope: KeybindingScope,
        event: KeyEvent,
    ) -> Option<KeyActionId> {
        KeyActionId::ALL
            .into_iter()
            .filter(|action| action.scope() == scope)
            .find(|&action| self.matches(action, event))
    }

    /// Detect all chord conflicts within the same scope (or overlapping with `Global`).
    pub fn detect_conflicts(&self) -> Vec<KeybindingConflict> {
        let mut by_chord: BTreeMap<String, (KeyChord, Vec<KeyActionId>)> = BTreeMap::new();
        for action in KeyActionId::ALL {
            for &chord in self.bindings_for(action) {
                let entry = by_chord
                    .entry(chord.canonical_id())
                    .or_insert_with(|| (chord, Vec::new()));
                if !entry.1.contains(&action) {
                    entry.1.push(action);
                }
            }
        }

        let mut conflicts = Vec::new();
        for (_, (chord, actions)) in by_chord {
            if actions.len() <= 1 {
                continue;
            }
            let has_global = actions
                .iter()
                .any(|action| action.scope() == KeybindingScope::Global);
            if has_global {
                conflicts.push(KeybindingConflict {
                    scope: KeybindingScope::Global,
                    chord,
                    actions,
                });
            } else {
                let mut by_scope: BTreeMap<KeybindingScope, Vec<KeyActionId>> = BTreeMap::new();
                for action in actions {
                    by_scope.entry(action.scope()).or_default().push(action);
                }
                for (scope, scope_actions) in by_scope {
                    if scope_actions.len() > 1 {
                        conflicts.push(KeybindingConflict {
                            scope,
                            chord,
                            actions: scope_actions,
                        });
                    }
                }
            }
        }
        conflicts.sort_by(|lhs, rhs| {
            lhs.scope
                .cmp(&rhs.scope)
                .then_with(|| lhs.chord.canonical_id().cmp(&rhs.chord.canonical_id()))
        });
        conflicts
    }

    /// Build structured display rows for the binding-aware `/hotkeys` overlay.
    pub fn hotkeys_rows(&self) -> Vec<HotkeyDisplayRow> {
        let conflicts = self.detect_conflicts();
        KeyActionId::ALL
            .into_iter()
            .map(|action| {
                let chords = self.bindings_for(action);
                let keys_label = if chords.is_empty() {
                    "(unbound)".to_owned()
                } else {
                    chords
                        .iter()
                        .map(|chord| chord.display_label())
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                let has_conflict = conflicts
                    .iter()
                    .any(|conflict| conflict.actions.contains(&action));
                HotkeyDisplayRow {
                    action,
                    scope: action.scope(),
                    keys_label,
                    description: action.description(),
                    is_overridden: self.is_overridden(action),
                    has_conflict,
                }
            })
            .collect()
    }

    /// Render a concise binding-aware text summary for `/hotkeys` notices.
    pub fn render_hotkeys_summary(&self) -> String {
        let rows = self.hotkeys_rows();
        let conflicts = self.detect_conflicts();
        let mut lines = vec!["Active keybindings (from defaults + keybindings.yml):".to_owned()];
        for row in rows {
            let mut tag = String::new();
            if row.is_overridden {
                tag.push_str(" [custom]");
            }
            if row.has_conflict {
                tag.push_str(" [CONFLICT]");
            }
            lines.push(format!(
                "  {:<26} {:<20} {}{tag}",
                row.action.as_str(),
                row.keys_label,
                row.description
            ));
        }
        if !conflicts.is_empty() {
            lines.push(format!(
                "Detected {} keybinding conflict(s):",
                conflicts.len()
            ));
            for conflict in conflicts {
                let names = conflict
                    .actions
                    .iter()
                    .map(|action| action.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                lines.push(format!(
                    "  ! {} ({}) bound to: {names}",
                    conflict.chord.display_label(),
                    conflict.scope.label()
                ));
            }
        }
        lines.join("\n")
    }
}

fn read_bounded_regular_file(path: &Path, max_bytes: usize) -> Result<String, KeybindingLoadError> {
    let sym_meta =
        fs::symlink_metadata(path).map_err(|err| KeybindingLoadError::Io(err.to_string()))?;
    if sym_meta.file_type().is_symlink() {
        return Err(KeybindingLoadError::Io(
            "refusing to load symlinked keybindings file".to_owned(),
        ));
    }
    if !sym_meta.file_type().is_file() {
        return Err(KeybindingLoadError::Io(
            "refusing to load non-regular keybindings file".to_owned(),
        ));
    }
    let file = fs::File::open(path).map_err(|err| KeybindingLoadError::Io(err.to_string()))?;
    let file_meta = file
        .metadata()
        .map_err(|err| KeybindingLoadError::Io(err.to_string()))?;
    if !file_meta.file_type().is_file() {
        return Err(KeybindingLoadError::Io(
            "refusing to load non-regular keybindings file".to_owned(),
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if sym_meta.dev() != file_meta.dev() || sym_meta.ino() != file_meta.ino() {
            return Err(KeybindingLoadError::Io(
                "keybindings file changed while opening".to_owned(),
            ));
        }
    }
    if file_meta.len() > max_bytes as u64 {
        return Err(KeybindingLoadError::FileTooLarge);
    }
    let initial_cap = usize::try_from(file_meta.len())
        .unwrap_or(max_bytes)
        .min(max_bytes);
    let mut buf = Vec::with_capacity(initial_cap);
    let read_cap = (max_bytes as u64).saturating_add(1);
    file.take(read_cap)
        .read_to_end(&mut buf)
        .map_err(|err| KeybindingLoadError::Io(err.to_string()))?;
    if buf.len() > max_bytes {
        return Err(KeybindingLoadError::FileTooLarge);
    }
    String::from_utf8(buf).map_err(|err| {
        KeybindingLoadError::Io(format!("keybindings file is not valid UTF-8: {err}"))
    })
}
