//! Typed TUI actions and composer submission parsing (`P0-21`, `P0-23`, `P0-25`).
//!
//! **Security Note (`R16`)**: `TuiAction` NEVER carries capability approval decisions;
//! approvals travel exclusively through [`crate::approval::TrustedTuiApprovalChannel`].

use oms_contracts::{BranchId, HostUiResponse, ModelRole, SessionId};

use crate::{
    composer::ComposerAttachment, overlay::SetupWizardResult, steering::SteeringKind,
    theme::ThinkingEffort,
};

/// Mode argument parsed from `/reload [keep|tree]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ReloadMode {
    /// Full config and extension reload (`/reload`).
    #[default]
    Full,
    /// Reload config while keeping the current transcript and context (`/reload keep`).
    Keep,
    /// Reload config and re-hydrate the conversation branch tree (`/reload tree`).
    Tree,
}

impl ReloadMode {
    /// Parse an optional `/reload` argument (`""`, `"keep"`, `"tree"`).
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "full" => Ok(Self::Full),
            "keep" => Ok(Self::Keep),
            "tree" => Ok(Self::Tree),
            other => Err(format!(
                "Unknown `/reload` mode `{other}`. Expected `keep` or `tree`."
            )),
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Keep => "keep",
            Self::Tree => "tree",
        }
    }
}

/// Tool output visibility state cycled by `Ctrl+Shift+O`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ToolOutputVisibility {
    /// Show up to [`crate::render::COLLAPSED_TOOL_BODY_LIMIT`] lines per tool card.
    #[default]
    Collapsed,
    /// Show complete tool card output.
    Expanded,
    /// Hide tool card bodies completely, keeping only the summary header/footer.
    Hidden,
}

impl ToolOutputVisibility {
    /// Cycle `Collapsed -> Expanded -> Hidden -> Collapsed`.
    pub const fn cycle_next(self) -> Self {
        match self {
            Self::Collapsed => Self::Expanded,
            Self::Expanded => Self::Hidden,
            Self::Hidden => Self::Collapsed,
        }
    }

    /// Short display label.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Collapsed => "collapsed",
            Self::Expanded => "expanded",
            Self::Hidden => "hidden",
        }
    }
}

/// Typed semantic action emitted by keyboard shortcuts, inline syntax, and interactive overlays.
///
/// **Security Note (`R16`)**: None of these variants can authorize a capability approval.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TuiAction {
    /// Execute an inline shell command (`!cmd` or `!!cmd`).
    SubmitInlineShell {
        command: String,
        exclude_from_context: bool,
    },
    /// Evaluate an inline Python expression/snippet (`$code` or `$$code`).
    SubmitInlineEval {
        code: String,
        exclude_from_context: bool,
    },
    /// Enqueue a steering / yield-queue follow-up (`-> text`).
    SubmitYieldQueue { text: String },
    /// Continue the previous turn or prompt (`.`).
    SubmitContinue,
    /// Open the draft in the user's external `$VISUAL` / `$EDITOR` (`Ctrl+G`).
    OpenExternalEditor { draft: String },
    /// Request terminal suspend (`Ctrl+Z`).
    Suspend,
    /// Retry the last failed or completed turn (`F5` / `Alt+R`).
    RetryLastTurn,
    /// Open or trigger session rewind (`Esc Esc` / `/rewind`).
    TriggerRewind,
    /// Open the unified agent/model hub (`Alt+A` / `Ctrl+S`).
    OpenAgentHub,
    /// Open the model picker (`Alt+P` session-temp vs `Alt+M` persistent).
    OpenModelPicker { persistent: bool },
    /// Open the thinking effort selector overlay.
    OpenThinkingSelector,
    /// Open the transcript search overlay (`Alt+/`).
    OpenTranscriptSearch,
    /// Request a full screen redraw (`Alt+L`).
    RedrawScreen,
    /// Toggle inline link hints (`Alt+O`).
    ToggleLinkHints { enabled: bool },
    /// Toggle thinking trace visibility independently (`Ctrl+T`).
    ToggleThinking { visible: bool },
    /// Cycle tool card visibility (`Ctrl+Shift+O`).
    CycleToolVisibility { visibility: ToolOutputVisibility },
    /// Ordinary non-security host UI response (`HostUiPort`, strictly isolated from `R16`).
    HostUiResponded(HostUiResponse),
    /// User selected a model in the Model Picker/Hub.
    SelectModel {
        model_id: String,
        provider: String,
        persistent: bool,
        role: Option<ModelRole>,
    },
    /// User selected a thinking effort in the Thinking Selector.
    SelectThinkingEffort { effort: ThinkingEffort },
    /// User jumped to a node in the `/tree` overlay.
    TreeJump { entry_id: u64, branch_id: BranchId },
    /// User attached or updated a label on a node in `/tree`.
    TreeLabel { entry_id: u64, label: String },
    /// User rewound to a prior prompt, restoring text and attachments into the composer.
    RewindTo {
        entry_id: u64,
        restored_prompt: String,
        attachments: Vec<ComposerAttachment>,
    },
    /// User requested deleting a stored session from the enhanced `/resume` picker.
    DeleteSession { session_id: SessionId },
    /// User toggled pin state on a stored session in the enhanced `/resume` picker.
    TogglePinSession { session_id: SessionId, pinned: bool },
    /// Raw keyboard passthrough bytes for an interactive PTY console overlay.
    PtyInput { pty_id: String, data: Vec<u8> },
    /// Terminal resize notification for an interactive PTY console overlay.
    PtyResize {
        pty_id: String,
        cols: u16,
        rows: u16,
    },
    /// Operator decision on the pasted-secret guard prompt (never carries raw secret bytes).
    PastedSecretDecision {
        detected_kind: String,
        allow_paste: bool,
    },
    /// Immediate mid-turn steering message (`Ctrl+Enter`).
    SubmitSteering { text: String },
    /// Queued follow-up message waiting for the active turn to yield (`Ctrl+Q`).
    EnqueueFollowUp { text: String },
    /// Dequeued message pulled back from the steering queue into the composer (`Alt+Up`).
    DequeueToComposer { kind: SteeringKind, text: String },
    /// Structured `/reload [keep|tree]` configuration reload action.
    ReloadConfig { mode: ReloadMode },
    /// Opened the visual branch graph picker (`Alt+B`).
    OpenBranchGraph,
    /// User chose a branch in the visual branch graph picker.
    SwitchBranch { branch_id: BranchId },
    /// Opened the `/open` interactive link browser overlay.
    OpenLinkBrowser,
    /// User activated a safe link from `/open`.
    OpenLink { url: String, label: String },
    /// Opened the interactive `/context` token breakdown + subagent tree overlay.
    OpenContextInspector,
    /// User injected a `/btw` side-panel answer as a steering prompt into the main session.
    BtwInject { text: String },
    /// User branched a `/btw` side-panel Q&A into the main conversation.
    BtwBranch { question: String, answer: String },
    /// User toggled Vim modal composer editing (`Alt+V` or `/settings vim`).
    ToggleVimMode { enabled: bool },
    /// User completed the 6-scene interactive first-run setup wizard.
    CompleteSetup(SetupWizardResult),
}

/// Classification of a submitted composer draft (`P0-23`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComposerSubmission {
    /// Empty or whitespace-only draft.
    Empty,
    /// Leading `/` slash command.
    SlashCommand(String),
    /// Inline shell command (`!cmd` or `!!cmd`).
    InlineShell {
        command: String,
        exclude_from_context: bool,
    },
    /// Inline Python evaluation (`$code` or `$$code`).
    InlineEval {
        code: String,
        exclude_from_context: bool,
    },
    /// Steering / yield-queue follow-up (`-> text`).
    YieldQueue { text: String },
    /// Shorthand continuation (`.`).
    Continue,
    /// Ordinary user prompt sent to the LLM.
    Prompt(String),
}

/// Parse a submitted draft into its semantic [`ComposerSubmission`] variant (`P0-23`).
///
/// Handles:
/// - `!!<cmd>` -> inline shell excluded from LLM context
/// - `!<cmd>` -> inline shell included in LLM context
/// - `$$<code>` -> inline Python eval excluded from LLM context
/// - `$<code>` -> inline Python eval included in LLM context
/// - `-> <text>` -> yield-queue steering message
/// - `.` -> shorthand continue
/// - `/...` -> slash command
/// - anything else -> ordinary prompt
pub fn parse_composer_submission(raw: &str) -> ComposerSubmission {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return ComposerSubmission::Empty;
    }
    if trimmed == "." {
        return ComposerSubmission::Continue;
    }
    if let Some(rest) = trimmed.strip_prefix("->") {
        let queued = rest.trim();
        if queued.is_empty() {
            return ComposerSubmission::Empty;
        }
        return ComposerSubmission::YieldQueue {
            text: queued.to_owned(),
        };
    }
    if let Some(rest) = trimmed.strip_prefix("!!") {
        let command = rest.trim();
        if command.is_empty() {
            return ComposerSubmission::Empty;
        }
        return ComposerSubmission::InlineShell {
            command: command.to_owned(),
            exclude_from_context: true,
        };
    }
    if let Some(rest) = trimmed.strip_prefix('!') {
        let command = rest.trim();
        if command.is_empty() {
            return ComposerSubmission::Empty;
        }
        return ComposerSubmission::InlineShell {
            command: command.to_owned(),
            exclude_from_context: false,
        };
    }
    if let Some(rest) = trimmed.strip_prefix("$$") {
        let code = rest.trim();
        if code.is_empty() {
            return ComposerSubmission::Empty;
        }
        return ComposerSubmission::InlineEval {
            code: code.to_owned(),
            exclude_from_context: true,
        };
    }
    if let Some(rest) = trimmed.strip_prefix('$') {
        let code = rest.trim();
        if code.is_empty() {
            return ComposerSubmission::Empty;
        }
        return ComposerSubmission::InlineEval {
            code: code.to_owned(),
            exclude_from_context: false,
        };
    }
    if trimmed.starts_with('/') {
        return ComposerSubmission::SlashCommand(trimmed.to_owned());
    }
    ComposerSubmission::Prompt(raw.to_owned())
}

/// Resolve the preferred external editor command from `$VISUAL`, `$EDITOR`, or platform default.
pub fn resolve_external_editor() -> String {
    resolve_external_editor_from(
        std::env::var("VISUAL").ok().as_deref(),
        std::env::var("EDITOR").ok().as_deref(),
    )
}

pub(crate) fn resolve_external_editor_from(visual: Option<&str>, editor: Option<&str>) -> String {
    for candidate in [visual, editor].into_iter().flatten() {
        let trimmed = candidate.trim();
        if !trimmed.is_empty() {
            return trimmed.to_owned();
        }
    }
    if cfg!(windows) {
        "notepad".to_owned()
    } else {
        "vi".to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_shell_eval_yield_queue_and_continue_parse_cleanly() {
        assert_eq!(parse_composer_submission("   "), ComposerSubmission::Empty);
        assert_eq!(parse_composer_submission("."), ComposerSubmission::Continue);
        assert_eq!(
            parse_composer_submission("  .  "),
            ComposerSubmission::Continue
        );
        assert_eq!(
            parse_composer_submission("!cargo test"),
            ComposerSubmission::InlineShell {
                command: "cargo test".to_owned(),
                exclude_from_context: false,
            }
        );
        assert_eq!(
            parse_composer_submission("!! git status"),
            ComposerSubmission::InlineShell {
                command: "git status".to_owned(),
                exclude_from_context: true,
            }
        );
        assert_eq!(
            parse_composer_submission("$ 2 + 2"),
            ComposerSubmission::InlineEval {
                code: "2 + 2".to_owned(),
                exclude_from_context: false,
            }
        );
        assert_eq!(
            parse_composer_submission("$$ import math; math.pi"),
            ComposerSubmission::InlineEval {
                code: "import math; math.pi".to_owned(),
                exclude_from_context: true,
            }
        );
        assert_eq!(
            parse_composer_submission("-> check edge cases"),
            ComposerSubmission::YieldQueue {
                text: "check edge cases".to_owned(),
            }
        );
        assert_eq!(parse_composer_submission("!"), ComposerSubmission::Empty);
        assert_eq!(parse_composer_submission("!!  "), ComposerSubmission::Empty);
        assert_eq!(parse_composer_submission("$"), ComposerSubmission::Empty);
        assert_eq!(parse_composer_submission("->"), ComposerSubmission::Empty);
        assert_eq!(
            parse_composer_submission("/model high"),
            ComposerSubmission::SlashCommand("/model high".to_owned())
        );
        assert_eq!(
            parse_composer_submission("explain this"),
            ComposerSubmission::Prompt("explain this".to_owned())
        );
    }

    #[test]
    fn external_editor_prefers_visual_then_editor_then_default() {
        assert_eq!(
            resolve_external_editor_from(Some("nvim"), Some("nano")),
            "nvim"
        );
        assert_eq!(resolve_external_editor_from(Some("  "), Some("hx")), "hx");
        assert_ne!(resolve_external_editor_from(None, None), "");
    }
}
