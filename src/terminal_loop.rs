//! Interactive Terminal Session Runner (`InteractiveTuiSession` + RAII `TerminalGuard`)
//! driving 30–60 FPS `oh-my-soup` rendering, `/` slash-command completion, background
//! prompt submission, and `R16`-isolated physical keyboard approval resolution.

mod answer_guard;
mod clipboard;
mod external_editor;
mod guard;
mod host_ui_keys;
mod input_pump;
mod keys;
mod messages;
mod overlay_keys;
mod panic_report;
mod paste_detection;
mod popup_keys;
mod rich_overlay_keys;
mod session;
mod session_guard;
mod session_terminal;
#[cfg(test)]
mod session_tests;
mod shortcut_keys;
mod updates;

pub use self::{
    guard::TerminalGuard,
    keys::{KeyDispatchOutcome, dispatch_terminal_key},
    messages::{InteractiveRuntimeUpdate, QueuedMessageOutcome, TerminalInputEvent, WorkerRequest},
    session::{InteractiveSessionError, InteractiveTuiSession, sanitize_pasted_text},
};
