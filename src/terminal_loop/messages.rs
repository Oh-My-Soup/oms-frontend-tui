//! What the interactive session exchanges with the terminal and with the runtime worker.

use crossterm::event::KeyEvent;
use oms_contracts::{EngineEvent, TurnId};

use crate::{app::NoticeLevel, theme::ThinkingEffort};

/// Host terminal input event pumped into [`InteractiveTuiSession`](super::InteractiveTuiSession).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalInputEvent {
    Key(KeyEvent),
    /// One key that arrived the way pasted text does. It counts as typed, but answers no approval
    /// prompt.
    PastedKey(KeyEvent),
    Paste(String),
    Resize(u16, u16),
}

/// Unified FIFO request sent from [`InteractiveTuiSession`](super::InteractiveTuiSession) to a background runtime worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkerRequest {
    Prompt(String),
    Command(String),
}

/// Live background runtime event streamed into [`InteractiveTuiSession`](super::InteractiveTuiSession).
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
}
