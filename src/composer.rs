//! Composer Frame Shapes (all 8 upstream `oh-my-soup` shapes), Dynamic Mode Border Coloring,
//! Multi-line Cursor-Aware `ComposerEditor`, and `/` Slash-Command Completion Popup
//! (`styles/composer/shapes.ts`, `modes/interactive/border-color.ts`, `styles/composer/popup.ts`).

mod atom_doc;
mod attachments;
mod editor;
mod editor_motion;
mod input_mode;
mod kill_ring;
mod popup;
mod secret_scan;
mod shape;
mod undo;
mod view;
mod vim;
mod vim_motions;
mod vim_objects;
mod vim_ops;

pub(crate) use self::view::render_composer_in_height_with_status;
pub use self::{
    atom_doc::{
        AtomDocument, AtomKind, LARGE_PASTE_MAX_CHARS, LARGE_PASTE_MAX_LINES,
        MAX_ATOMS_PER_DOCUMENT, PositionedAtom,
    },
    attachments::{AttachmentKind, ComposerAttachment, MAX_COMPOSER_ATTACHMENTS, format_byte_size},
    editor::ComposerEditor,
    editor_motion::CharJumpDirection,
    input_mode::{ComposerInputMode, composer_border_color},
    kill_ring::{KillDirection, KillRing, MAX_KILL_RING_ENTRIES, MAX_KILL_RING_TOTAL_BYTES},
    popup::{render_completion_popup, render_slash_popup},
    secret_scan::{
        PastedSecretMatch, PendingSecretPaste, redact_detected_secrets, scan_pasted_secrets,
    },
    shape::ComposerShapeId,
    undo::{MAX_UNDO_DEPTH, MAX_UNDO_TOTAL_BYTES},
    view::{RenderedComposer, render_composer, render_composer_in_height},
    vim::{
        MAX_VIM_COMMAND_BYTES, MAX_VIM_COUNT, VimCommandAction, VimComposerState,
        VimDispatchResult, VimMode, VimOperator,
    },
};
