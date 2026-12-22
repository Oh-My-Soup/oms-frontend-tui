//! Composer Frame Shapes (all 8 upstream `oh-my-soup` shapes), Dynamic Mode Border Coloring,
//! Multi-line Cursor-Aware `ComposerEditor`, and `/` Slash-Command Completion Popup
//! (`styles/composer/shapes.ts`, `modes/interactive/border-color.ts`, `styles/composer/popup.ts`).

mod editor;
mod input_mode;
mod popup;
mod shape;
mod view;

pub use self::{
    editor::ComposerEditor,
    input_mode::{ComposerInputMode, composer_border_color},
    popup::render_slash_popup,
    shape::ComposerShapeId,
    view::{RenderedComposer, render_composer, render_composer_in_height},
};
