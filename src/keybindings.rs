//! User-editable keybinding configuration (`keybindings.yml`), chord parsing, conflict
//! detection, and binding-aware `/hotkeys` rendering (`P1-18`).

mod chord;
mod parser;
mod registry;

pub use self::{
    chord::{KeyChord, KeyChordParseError},
    parser::{KeybindingLoadError, MAX_KEYBINDING_ENTRIES, MAX_KEYBINDINGS_FILE_BYTES},
    registry::{HotkeyDisplayRow, KeyActionId, KeybindingConflict, KeybindingMap, KeybindingScope},
};
