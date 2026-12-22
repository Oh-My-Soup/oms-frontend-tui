//! The composer frame shapes.

use serde::{Deserialize, Serialize};

/// All 8 built-in `oh-my-soup` composer shapes (`packages/coding-agent/src/ui/styles/composer/shapes.ts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ComposerShapeId {
    #[default]
    Box,
    Band,
    Claude,
    Pi,
    Borderless,
    Rule,
    Field,
    Rail,
}

impl ComposerShapeId {
    /// All 8 built-in shapes in canonical order.
    pub const ALL: [Self; 8] = [
        Self::Box,
        Self::Band,
        Self::Claude,
        Self::Pi,
        Self::Borderless,
        Self::Rule,
        Self::Field,
        Self::Rail,
    ];

    /// Parse a shape ID string (`box`, `band`, `claude`, `pi`, `borderless`, `rule`, `field`, `rail`).
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "box" => Some(Self::Box),
            "band" => Some(Self::Band),
            "claude" => Some(Self::Claude),
            "pi" => Some(Self::Pi),
            "borderless" => Some(Self::Borderless),
            "rule" => Some(Self::Rule),
            "field" => Some(Self::Field),
            "rail" => Some(Self::Rail),
            _ => None,
        }
    }

    /// Canonical lowercase shape identifier.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Box => "box",
            Self::Band => "band",
            Self::Claude => "claude",
            Self::Pi => "pi",
            Self::Borderless => "borderless",
            Self::Rule => "rule",
            Self::Field => "field",
            Self::Rail => "rail",
        }
    }

    /// Short description shown in the `/shape` completion popup (`shapes.ts`).
    pub const fn description(self) -> &'static str {
        match self {
            Self::Box => "Status line embedded in top border, compact 2-line prompt",
            Self::Band => "Flush soft-capped status band above a curved prompt, no frame",
            Self::Claude => "Full-width horizontal rules above and below, status line at bottom",
            Self::Pi => "Framed horizontal rules with status line at bottom",
            Self::Borderless => "Clean prompt glyph with status line at bottom, no box borders",
            Self::Rule => "Single top rule with status docked onto it and below",
            Self::Field => "Filled one-row field with accent end caps",
            Self::Rail => "Filled one-row field anchored by a single accent rail",
        }
    }
}
