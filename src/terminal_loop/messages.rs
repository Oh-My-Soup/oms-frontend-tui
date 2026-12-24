//! What the interactive session exchanges with the terminal and with the runtime worker.

use crossterm::event::{KeyEvent, MouseEvent};
use oms_contracts::{CanonicalMessage, EngineEvent, TurnId};

use crate::{
    actions::TuiAction,
    app::NoticeLevel,
    autocomplete::AutocompleteCatalog,
    composer::ComposerShapeId,
    overlay::{ModelPickerEntry, RewindEntry, SessionEntry, SettingChange, TreeNodeEntry},
    settings::{SettingKey, SettingsSnapshot},
    theme::ThinkingEffort,
};

/// Host terminal input event pumped into [`InteractiveTuiSession`](super::InteractiveTuiSession).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalInputEvent {
    Key(KeyEvent),
    /// One key that arrived the way pasted text does. It counts as typed, but answers no approval
    /// prompt, resumes no session and changes no setting.
    PastedKey(KeyEvent),
    /// One key that arrived together with others, where nothing marks pasted text. Over a slow
    /// connection typed keys arrive like that too, so it only answers no approval prompt.
    BurstKey(KeyEvent),
    Paste(String),
    Mouse(MouseEvent),
    Resize(u16, u16),
}

/// Unified FIFO request sent from [`InteractiveTuiSession`](super::InteractiveTuiSession) to a background runtime worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkerRequest {
    Prompt(String),
    Command(String),
    /// Typed TUI action (inline `!`/`$` execution, shorthand `.`/`->`, overlay commands, etc.).
    Action(TuiAction),
    /// The user chose another value for a setting. The runtime applies and saves it, and answers
    /// with an [`InteractiveRuntimeUpdate::Settings`] that names the number of the change. The
    /// interface has already applied its own settings, so those are only saved.
    ChangeSetting {
        key: SettingKey,
        change: SettingChange,
    },
}

/// Live background runtime event streamed into [`InteractiveTuiSession`](super::InteractiveTuiSession).
///
/// No update opens a panel or answers a prompt, whatever a tool or a model has written into it.
#[derive(Debug, Clone)]
pub enum InteractiveRuntimeUpdate {
    /// Canonical `oms_contracts::EngineEvent` from `oms-runtime::SessionCoordinator`.
    Engine(EngineEvent),
    /// Streaming assistant thinking delta + incremental token count.
    ThinkingDelta {
        turn_id: TurnId,
        delta: String,
        tokens_delta: u64,
    },
    /// Token throughput & context usage telemetry update.
    Telemetry {
        tok_per_sec: Option<f64>,
        context_used_tokens: Option<u64>,
    },
    /// Live powerline chrome update (e.g., after `/model`, `/provider`, or `/mode`).
    ChromeUpdate {
        model_label: Option<String>,
        thinking_effort: Option<ThinkingEffort>,
        context_window_tokens: Option<u64>,
        status_label: Option<String>,
    },
    /// Inline sanitized notice card rendered in the transcript.
    Notice {
        level: NoticeLevel,
        code: String,
        message: String,
    },
    /// Another session or branch is open now. Its stored messages replace the transcript, see
    /// [`TuiAppState::hydrate_transcript`](crate::TuiAppState::hydrate_transcript).
    HydrateTranscript {
        messages: Vec<CanonicalMessage>,
        /// How many messages in front of these were left out.
        omitted: usize,
    },
    /// The stored sessions for the picker, newest first. Dropped if the picker is not open.
    Sessions {
        sessions: Vec<SessionEntry>,
        /// Whether there are older ones.
        has_more: bool,
    },
    /// The settings that are in effect.
    Settings(SettingsSnapshot),
    /// The theme and the composer shape of the config, for example after `/reload`.
    Appearance {
        theme_name: Option<String>,
        composer_shape: Option<ComposerShapeId>,
    },
    /// No program took this text for the clipboard, so the terminal has to.
    CopyViaTerminal(String),
    /// Host-provided prompt history backing `Ctrl+R` fuzzy search.
    PromptHistory(Vec<String>),
    /// Host-provided model catalog backing `/model` and the Model Picker/Hub.
    Models(Vec<ModelPickerEntry>),
    /// Host-provided conversation tree nodes backing `/tree`.
    TreeNodes(Vec<TreeNodeEntry>),
    /// Host-provided rewindable prompt checkpoints backing `/rewind`.
    RewindPoints(Vec<RewindEntry>),
    /// Host-provided autocomplete catalog (`@` mentions, `/skill:`, `#<num>` refs).
    Autocomplete(AutocompleteCatalog),
    /// Edited draft returned from an external `$VISUAL` / `$EDITOR` invocation (`Ctrl+G`).
    ExternalEditApplied(String),
    /// Register an interactive PTY console session in the dock (`oms-tool-shell` `pty: true`).
    ///
    /// Never opens an overlay automatically or clobbers an active user panel (`R16`); the
    /// operator opens/restores the PTY console via `F12` or `Alt+B`.
    PtyOpened {
        pty_id: String,
        title: String,
        cols: u16,
        rows: u16,
    },
    /// Streamed output chunk for an active or docked PTY console.
    PtyOutput { pty_id: String, chunk: String },
    /// Process exit notification for an active or docked PTY console.
    PtyExited { pty_id: String, exit_code: i32 },
}
