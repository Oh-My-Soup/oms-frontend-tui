//! Feature-aware welcome tip filtering guaranteeing disabled or uncompiled features/modules
//! are never advertised on the welcome card.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

/// Feature or runtime module gate governing whether a welcome tip may be advertised.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WelcomeTipFeature {
    /// Core TUI interactions always available in every build.
    Core,
    /// Inline terminal images (`tui-inline-images` Cargo feature).
    InlineImages,
    /// Live Tern Surface Protocol support (`tui-tsp-live` Cargo feature).
    TspLive,
    /// Magic keyword highlighting and notices.
    MagicKeywords,
    /// Background subagent orchestration and task isolation.
    Subagents,
    /// Eval kernel (`$ ` Python / `judge()` / `completion()`).
    EvalKernel,
    /// Encrypted live session collaboration (`/collab`, `/join`).
    Collab,
    /// Auth broker / gateway and multi-account usage controls.
    AuthBroker,
    /// Secondary advisor model review (`/advisor`).
    Advisor,
    /// Inline bash shell command execution (`!`, `!!`).
    ShellTool,
}

impl WelcomeTipFeature {
    /// Whether this feature is compiled into the current binary.
    ///
    /// Optional Cargo features (`tui-inline-images`, `tui-tsp-live`) return `false` whenever
    /// their Cargo feature flag is disabled at compile time.
    pub const fn is_compiled(self) -> bool {
        match self {
            Self::InlineImages => cfg!(feature = "tui-inline-images"),
            Self::TspLive => cfg!(feature = "tui-tsp-live"),
            Self::Core
            | Self::MagicKeywords
            | Self::Subagents
            | Self::EvalKernel
            | Self::Collab
            | Self::AuthBroker
            | Self::Advisor
            | Self::ShellTool => true,
        }
    }
}

/// Welcome tip entry annotated with the exact features/modules it requires.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaggedWelcomeTip {
    pub text: &'static str,
    pub required_features: &'static [WelcomeTipFeature],
    /// Hide this tip when already running inside an active Tern TSP session (`[NO-TERN]`).
    pub hide_when_tsp_session_active: bool,
}

/// Authoritative feature-tagged catalog matching [`crate::welcome::WELCOME_TIPS`].
pub const TAGGED_WELCOME_TIPS: &[TaggedWelcomeTip] = &[
    TaggedWelcomeTip {
        text: "Tired of typing \"keep going\"? Just send a '.'",
        required_features: &[WelcomeTipFeature::Core],
        hide_when_tsp_session_active: false,
    },
    TaggedWelcomeTip {
        text: "Type `#` anywhere in your prompt for quick actions — copy the line or the whole prompt, undo, jump the cursor",
        required_features: &[WelcomeTipFeature::Core],
        hide_when_tsp_session_active: false,
    },
    TaggedWelcomeTip {
        text: "Type `/` at the start of your prompt to browse every command",
        required_features: &[WelcomeTipFeature::Core],
        hide_when_tsp_session_active: false,
    },
    TaggedWelcomeTip {
        text: "Start your prompt with `!` to run it as bash — `!!` runs it without adding the output to context",
        required_features: &[WelcomeTipFeature::ShellTool],
        hide_when_tsp_session_active: false,
    },
    TaggedWelcomeTip {
        text: "Start your prompt with `$ ` to run Python — `$$ ` runs it without adding the output to context",
        required_features: &[WelcomeTipFeature::EvalKernel],
        hide_when_tsp_session_active: false,
    },
    TaggedWelcomeTip {
        text: "You can /btw to ask a side question",
        required_features: &[WelcomeTipFeature::Core],
        hide_when_tsp_session_active: false,
    },
    TaggedWelcomeTip {
        text: "Use /tan to fork the current conversation into a background agent",
        required_features: &[WelcomeTipFeature::Subagents],
        hide_when_tsp_session_active: false,
    },
    TaggedWelcomeTip {
        text: "With default keybindings, {key:ctrl+d} deletes the character under the cursor instead of quitting your draft — see /hotkeys for your exit key",
        required_features: &[WelcomeTipFeature::Core],
        hide_when_tsp_session_active: false,
    },
    TaggedWelcomeTip {
        text: "Find out which model you emotionally abuse the most with `oms stats`",
        required_features: &[WelcomeTipFeature::Core],
        hide_when_tsp_session_active: false,
    },
    TaggedWelcomeTip {
        text: "Try task isolation to create CoW worktrees",
        required_features: &[WelcomeTipFeature::Subagents],
        hide_when_tsp_session_active: false,
    },
    TaggedWelcomeTip {
        text: "Need a cheap nested model call? Use `completion(x...)`. Have a big batch of tasks? Ask clanker to use it!",
        required_features: &[WelcomeTipFeature::EvalKernel],
        hide_when_tsp_session_active: false,
    },
    TaggedWelcomeTip {
        text: "Spaghetti code? Try complaining with /omfg",
        required_features: &[WelcomeTipFeature::Core],
        hide_when_tsp_session_active: false,
    },
    TaggedWelcomeTip {
        text: "Did you know? Each kitty/tmux/cmux/zellij/wezterm split keeps its own session — `oms -c` resumes the right one",
        required_features: &[WelcomeTipFeature::Core],
        hide_when_tsp_session_active: false,
    },
    TaggedWelcomeTip {
        text: "Drop the word `ultrathink` in your message for harder multi-step reasoning — watch it glow rainbow as you type",
        required_features: &[WelcomeTipFeature::MagicKeywords],
        hide_when_tsp_session_active: false,
    },
    TaggedWelcomeTip {
        text: "Agent overthinking? Say `chillax` — on models with per-message effort, thinking drops to the lowest level, even mid-turn — watch it glow as you type",
        required_features: &[WelcomeTipFeature::MagicKeywords],
        hide_when_tsp_session_active: false,
    },
    TaggedWelcomeTip {
        text: "Say `orchestrate` in your message to drive a multi-phase task with parallel subagents — watch it glow as you type",
        required_features: &[
            WelcomeTipFeature::MagicKeywords,
            WelcomeTipFeature::Subagents,
        ],
        hide_when_tsp_session_active: false,
    },
    TaggedWelcomeTip {
        text: "Say `workflowz` in your message to drive the task with parallel subagents in eval — watch it glow as you type",
        required_features: &[
            WelcomeTipFeature::MagicKeywords,
            WelcomeTipFeature::Subagents,
            WelcomeTipFeature::EvalKernel,
        ],
        hide_when_tsp_session_active: false,
    },
    TaggedWelcomeTip {
        text: "Bulk data to classify or triage? Say `jevify` in your message — the eval kernel's `judge()` processes the batch and you read only what it flags — watch it glow as you type",
        required_features: &[
            WelcomeTipFeature::MagicKeywords,
            WelcomeTipFeature::EvalKernel,
        ],
        hide_when_tsp_session_active: false,
    },
    TaggedWelcomeTip {
        text: "Log in to several accounts of the same provider — `/login` again — and oms load-balances across them automatically",
        required_features: &[WelcomeTipFeature::AuthBroker],
        hide_when_tsp_session_active: false,
    },
    TaggedWelcomeTip {
        text: "Run `oms auth-broker serve` once and every machine pulls live tokens over the wire — refresh keys never leave the host; `oms auth-gateway` fronts it as a drop-in proxy any OpenAI-compatible client can hit",
        required_features: &[WelcomeTipFeature::AuthBroker],
        hide_when_tsp_session_active: false,
    },
    TaggedWelcomeTip {
        text: "Press {key:alt+p} (or /switch) to switch provider, and {key:ctrl+p} to cycle role models smol -> slow -> etc",
        required_features: &[WelcomeTipFeature::Core],
        hide_when_tsp_session_active: false,
    },
    TaggedWelcomeTip {
        text: "Press {key:ctrl+r} to search your prompt history and reuse a past message",
        required_features: &[WelcomeTipFeature::Core],
        hide_when_tsp_session_active: false,
    },
    TaggedWelcomeTip {
        text: "`/force read` pins the next turn to one specific tool when the model keeps reaching for the wrong one",
        required_features: &[WelcomeTipFeature::Core],
        hide_when_tsp_session_active: false,
    },
    TaggedWelcomeTip {
        text: "`/copy code` grabs the last code block to your clipboard — `/copy cmd` grabs the last shell/python command",
        required_features: &[WelcomeTipFeature::Core],
        hide_when_tsp_session_active: false,
    },
    TaggedWelcomeTip {
        text: "`/shake` rips heavy tool results out of context to reclaim tokens without a full /compact — `/shake images` drops just images",
        required_features: &[WelcomeTipFeature::InlineImages],
        hide_when_tsp_session_active: false,
    },
    TaggedWelcomeTip {
        text: "Pair up live: `/collab` shares your session through an end-to-end encrypted relay link — a teammate runs `/join <link>` to watch tool calls stream and prompt the agent from their own oms",
        required_features: &[WelcomeTipFeature::Collab],
        hide_when_tsp_session_active: false,
    },
    TaggedWelcomeTip {
        text: "Press {key:left} twice or {tap:left} to drill into a running or finished agent and inspect its tool calls and transcript",
        required_features: &[WelcomeTipFeature::Subagents],
        hide_when_tsp_session_active: false,
    },
    TaggedWelcomeTip {
        text: "Hit a Codex rate limit? `/usage reset` spends a saved reset credit to immediately restore your quota",
        required_features: &[WelcomeTipFeature::AuthBroker],
        hide_when_tsp_session_active: false,
    },
    TaggedWelcomeTip {
        text: "Turn on `/advisor` to attach a second model that reviews every turn and quietly injects advice",
        required_features: &[WelcomeTipFeature::Advisor],
        hide_when_tsp_session_active: false,
    },
    TaggedWelcomeTip {
        text: "Try starting your prompt with a ->, and writing a list (1. Do X, 2. Do Y)",
        required_features: &[WelcomeTipFeature::Core],
        hide_when_tsp_session_active: false,
    },
    TaggedWelcomeTip {
        text: "Press {key:shift+tab} to cycle through reasoning effort levels",
        required_features: &[WelcomeTipFeature::Core],
        hide_when_tsp_session_active: false,
    },
    TaggedWelcomeTip {
        text: "oms can reconfigure and extend itself — ask any questions you have!",
        required_features: &[WelcomeTipFeature::Core],
        hide_when_tsp_session_active: false,
    },
    TaggedWelcomeTip {
        text: "Lint/type errors piling up? `oms cleanse` (or /cleanse right here) hunts project diagnostics and fixes them with parallel subagents — {key:escape} cancels",
        required_features: &[WelcomeTipFeature::Subagents],
        hide_when_tsp_session_active: false,
    },
    TaggedWelcomeTip {
        text: "[NO-TERN] Psst, oms has a natural habitat 🐦 tern (https://scl.so/tern)",
        required_features: &[WelcomeTipFeature::TspLive],
        hide_when_tsp_session_active: true,
    },
];

/// Filters welcome card tips strictly to features/modules that are BOTH compiled into this binary
/// AND enabled in the active runtime configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeatureAwareTipsFilter {
    enabled: BTreeSet<WelcomeTipFeature>,
    tsp_session_active: bool,
}

impl Default for FeatureAwareTipsFilter {
    fn default() -> Self {
        Self::from_compiled_features()
    }
}

impl FeatureAwareTipsFilter {
    /// Construct a minimal filter with only [`WelcomeTipFeature::Core`] enabled.
    pub fn core_only() -> Self {
        let mut enabled = BTreeSet::new();
        enabled.insert(WelcomeTipFeature::Core);
        Self {
            enabled,
            tsp_session_active: false,
        }
    }

    /// Construct a filter enabling core TUI features plus any optional Cargo features compiled into
    /// this build (`tui-inline-images`, `tui-tsp-live`) and built-in magic keywords.
    ///
    /// Optional runtime modules (`Subagents`, `EvalKernel`, `Collab`, `AuthBroker`, `Advisor`,
    /// `ShellTool`) stay off until explicitly enabled by the host so unconfigured modules are
    /// never advertised.
    pub fn from_compiled_features() -> Self {
        let mut filter = Self::core_only();
        filter.set_feature(WelcomeTipFeature::MagicKeywords, true);
        if WelcomeTipFeature::InlineImages.is_compiled() {
            filter.set_feature(WelcomeTipFeature::InlineImages, true);
        }
        if WelcomeTipFeature::TspLive.is_compiled() {
            filter.set_feature(WelcomeTipFeature::TspLive, true);
        }
        filter
    }

    /// Enable or disable `feature` at runtime.
    ///
    /// Uncompiled Cargo features (`InlineImages` without `tui-inline-images`, `TspLive` without
    /// `tui-tsp-live`) are NEVER enabled even if `enabled == true`.
    pub fn set_feature(&mut self, feature: WelcomeTipFeature, enabled: bool) {
        if enabled && feature.is_compiled() {
            self.enabled.insert(feature);
        } else if feature != WelcomeTipFeature::Core {
            self.enabled.remove(&feature);
        }
    }

    /// Builder variant of [`Self::set_feature`].
    pub fn with_feature(mut self, feature: WelcomeTipFeature, enabled: bool) -> Self {
        self.set_feature(feature, enabled);
        self
    }

    /// Mark whether a live Tern TSP surface is currently active (suppressing `[NO-TERN]` tips).
    pub const fn with_tsp_session_active(mut self, active: bool) -> Self {
        self.tsp_session_active = active;
        self
    }

    /// Whether `feature` is both compiled and enabled in this filter.
    pub fn is_feature_enabled(&self, feature: WelcomeTipFeature) -> bool {
        feature.is_compiled() && self.enabled.contains(&feature)
    }

    /// Whether a single [`TaggedWelcomeTip`] is eligible to display.
    pub fn allows_tip(&self, tip: &TaggedWelcomeTip) -> bool {
        if self.tsp_session_active && tip.hide_when_tsp_session_active {
            return false;
        }
        tip.required_features
            .iter()
            .all(|&feature| self.is_feature_enabled(feature))
    }

    /// Return all eligible tips from [`TAGGED_WELCOME_TIPS`].
    pub fn filtered_tips(&self) -> Vec<&'static str> {
        self.filter_entries(TAGGED_WELCOME_TIPS)
    }

    /// Filter an arbitrary slice of [`TaggedWelcomeTip`] entries against enabled features.
    pub fn filter_entries(&self, tips: &[TaggedWelcomeTip]) -> Vec<&'static str> {
        tips.iter()
            .filter(|tip| self.allows_tip(tip))
            .map(|tip| tip.text)
            .collect()
    }

    /// Deterministically select one eligible tip by wrapping `index` over [`Self::filtered_tips`].
    pub fn select_tip(&self, index: usize) -> Option<&'static str> {
        let eligible = self.filtered_tips();
        if eligible.is_empty() {
            return None;
        }
        eligible.get(index % eligible.len()).copied()
    }
}
