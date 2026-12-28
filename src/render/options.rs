//! Bounded TUI rendering, motion, and speculative startup prepaint options
//! (`config/motion-presets.ts`, `cli/prepaint.ts`).

use std::time::Duration;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::tsp::sanitize_single_line;

/// Minimum allowed render frame rate in frames per second (`CS-37`).
pub const MIN_RENDER_FPS: u16 = 1;

/// Default target frame rate in frames per second.
pub const DEFAULT_RENDER_FPS: u16 = 60;

/// Maximum allowed render frame rate in frames per second (`CS-37`).
pub const MAX_RENDER_FPS: u16 = 120;

/// Minimum non-zero spinner animation interval in milliseconds (`CS-37`).
pub const MIN_SPINNER_INTERVAL_MS: u64 = 16;

/// Default spinner interval under [`MotionMode::Full`].
pub const DEFAULT_SPINNER_INTERVAL_MS: u64 = 80;

/// Default spinner interval under [`MotionMode::Reduced`].
pub const REDUCED_SPINNER_INTERVAL_MS: u64 = 250;

/// Static spinner sentinel (`0 ms`, no animation ticks).
pub const SPINNER_INTERVAL_STATIC_MS: u64 = 0;

/// Maximum allowed spinner animation interval in milliseconds (`CS-37`).
pub const MAX_SPINNER_INTERVAL_MS: u64 = 5_000;

/// Maximum `--config` overlay entries captured while scanning prepaint argv (`CS-37`).
pub const MAX_PREPAINT_OVERLAYS: usize = 32;

/// Typed parse errors for render option enums.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum RenderOptionsError {
    #[error("invalid motion mode `{0}` (expected `full`, `reduced`, or `none`)")]
    InvalidMotionMode(String),

    #[error("invalid prepaint mode `{0}` (expected `on`, `off`, or `force`)")]
    InvalidPrepaintMode(String),
}

/// Decorative motion and spinner cadence preset (`config/motion-presets.ts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum MotionMode {
    /// Full animations (shimmer, gradient sweep, default spinner cadence).
    #[default]
    Full,
    /// Slower spinner cadence (`>= 250 ms`) and no decorative shimmer/sweep effects.
    Reduced,
    /// Static UI (`spinner_interval_ms = 0`, all animations disabled).
    None,
}

impl MotionMode {
    /// All supported motion modes in canonical order.
    pub const ALL: [Self; 3] = [Self::Full, Self::Reduced, Self::None];

    /// Parse a case-insensitive motion mode token.
    pub fn parse(raw: &str) -> Result<Self, RenderOptionsError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "full" => Ok(Self::Full),
            "reduced" => Ok(Self::Reduced),
            "none" => Ok(Self::None),
            _ => Err(RenderOptionsError::InvalidMotionMode(sanitize_single_line(
                raw,
            ))),
        }
    }

    /// Canonical lowercase representation.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Reduced => "reduced",
            Self::None => "none",
        }
    }

    /// Default spinner interval in milliseconds for this motion preset.
    pub const fn default_spinner_interval_ms(self) -> u64 {
        match self {
            Self::Full => DEFAULT_SPINNER_INTERVAL_MS,
            Self::Reduced => REDUCED_SPINNER_INTERVAL_MS,
            Self::None => SPINNER_INTERVAL_STATIC_MS,
        }
    }

    /// Whether decorative animations (shimmer, rainbow glow, gradient sweep) should run.
    pub const fn decorative_effects_enabled(self) -> bool {
        matches!(self, Self::Full)
    }
}

/// Speculative first-frame prepaint policy (`cli/prepaint.ts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum PrepaintMode {
    /// Prepaint whenever launch arguments and terminal options allow it.
    #[default]
    On,
    /// Never paint a speculative first frame.
    Off,
    /// Force speculative prepaint regardless of non-headless launch flags.
    Force,
}

impl PrepaintMode {
    /// All supported prepaint modes in canonical order.
    pub const ALL: [Self; 3] = [Self::On, Self::Off, Self::Force];

    /// Parse a case-insensitive prepaint mode token.
    pub fn parse(raw: &str) -> Result<Self, RenderOptionsError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "on" => Ok(Self::On),
            "off" => Ok(Self::Off),
            "force" => Ok(Self::Force),
            _ => Err(RenderOptionsError::InvalidPrepaintMode(
                sanitize_single_line(raw),
            )),
        }
    }

    /// Canonical lowercase representation.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::Off => "off",
            Self::Force => "force",
        }
    }
}

/// Bounded TUI render loop, animation cadence, terminal chrome, and prepaint configuration (`CS-37`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TuiRenderOptions {
    pub max_fps: u16,
    pub spinner_interval_ms: u64,
    pub motion_mode: MotionMode,
    pub quiet: bool,
    pub no_title: bool,
    pub no_ui: bool,
    pub prepaint: PrepaintMode,
}

impl Default for TuiRenderOptions {
    fn default() -> Self {
        Self {
            max_fps: DEFAULT_RENDER_FPS,
            spinner_interval_ms: DEFAULT_SPINNER_INTERVAL_MS,
            motion_mode: MotionMode::Full,
            quiet: false,
            no_title: false,
            no_ui: false,
            prepaint: PrepaintMode::On,
        }
    }
}

impl TuiRenderOptions {
    /// Return a copy with all numeric cadence settings strictly clamped to safe bounds (`CS-37`).
    ///
    /// - `max_fps` is clamped into `1..=120`.
    /// - `spinner_interval_ms` is forced to `0` under [`MotionMode::None`], clamped to
    ///   `250..=5000` (or `0` if static) under [`MotionMode::Reduced`], and clamped to
    ///   `16..=5000` (or `0` if static) under [`MotionMode::Full`].
    pub const fn clamped(self) -> Self {
        let max_fps = if self.max_fps < MIN_RENDER_FPS {
            MIN_RENDER_FPS
        } else if self.max_fps > MAX_RENDER_FPS {
            MAX_RENDER_FPS
        } else {
            self.max_fps
        };

        let spinner_interval_ms = match self.motion_mode {
            MotionMode::None => SPINNER_INTERVAL_STATIC_MS,
            MotionMode::Reduced => {
                if self.spinner_interval_ms == SPINNER_INTERVAL_STATIC_MS {
                    SPINNER_INTERVAL_STATIC_MS
                } else if self.spinner_interval_ms < REDUCED_SPINNER_INTERVAL_MS {
                    REDUCED_SPINNER_INTERVAL_MS
                } else if self.spinner_interval_ms > MAX_SPINNER_INTERVAL_MS {
                    MAX_SPINNER_INTERVAL_MS
                } else {
                    self.spinner_interval_ms
                }
            }
            MotionMode::Full => {
                if self.spinner_interval_ms == SPINNER_INTERVAL_STATIC_MS {
                    SPINNER_INTERVAL_STATIC_MS
                } else if self.spinner_interval_ms < MIN_SPINNER_INTERVAL_MS {
                    MIN_SPINNER_INTERVAL_MS
                } else if self.spinner_interval_ms > MAX_SPINNER_INTERVAL_MS {
                    MAX_SPINNER_INTERVAL_MS
                } else {
                    self.spinner_interval_ms
                }
            }
        };

        Self {
            max_fps,
            spinner_interval_ms,
            motion_mode: self.motion_mode,
            quiet: self.quiet,
            no_title: self.no_title,
            no_ui: self.no_ui,
            prepaint: self.prepaint,
        }
    }

    /// Set `max_fps` and return the clamped options.
    pub const fn with_max_fps(mut self, max_fps: u16) -> Self {
        self.max_fps = max_fps;
        self.clamped()
    }

    /// Set `spinner_interval_ms` and return the clamped options.
    pub const fn with_spinner_interval_ms(mut self, spinner_interval_ms: u64) -> Self {
        self.spinner_interval_ms = spinner_interval_ms;
        self.clamped()
    }

    /// Set `motion_mode` (updating `spinner_interval_ms` to the preset default) and clamp.
    pub const fn with_motion_mode(mut self, motion_mode: MotionMode) -> Self {
        self.motion_mode = motion_mode;
        self.spinner_interval_ms = motion_mode.default_spinner_interval_ms();
        self.clamped()
    }

    /// Set `quiet` mode (suppressing non-essential chrome/banners).
    pub const fn with_quiet(mut self, quiet: bool) -> Self {
        self.quiet = quiet;
        self.clamped()
    }

    /// Set `no_title` (suppressing OSC terminal window title updates).
    pub const fn with_no_title(mut self, no_title: bool) -> Self {
        self.no_title = no_title;
        self.clamped()
    }

    /// Set `no_ui` (disabling interactive TUI frame rendering).
    pub const fn with_no_ui(mut self, no_ui: bool) -> Self {
        self.no_ui = no_ui;
        self.clamped()
    }

    /// Set speculative first-frame `prepaint` mode.
    pub const fn with_prepaint(mut self, prepaint: PrepaintMode) -> Self {
        self.prepaint = prepaint;
        self.clamped()
    }

    /// Frame pacing interval derived from clamped `max_fps`.
    pub fn frame_interval(self) -> Duration {
        let clamped = self.clamped();
        let micros = 1_000_000_u64 / u64::from(clamped.max_fps);
        Duration::from_micros(micros)
    }

    /// Effective spinner tick duration, or `None` when static (`0 ms`, `MotionMode::None`, or `no_ui`).
    pub const fn effective_spinner_interval(self) -> Option<Duration> {
        let clamped = self.clamped();
        if clamped.no_ui || clamped.spinner_interval_ms == SPINNER_INTERVAL_STATIC_MS {
            None
        } else {
            Some(Duration::from_millis(clamped.spinner_interval_ms))
        }
    }

    /// Whether interactive TUI painting is enabled.
    pub const fn should_render_ui(self) -> bool {
        !self.no_ui
    }

    /// Whether decorative animations (shimmer, rainbow badges, keyword sweep) should run.
    pub const fn decorative_effects_enabled(self) -> bool {
        !self.no_ui && self.motion_mode.decorative_effects_enabled()
    }

    /// Whether terminal title escape updates (`OSC 0`/`OSC 2`) are permitted.
    pub const fn title_updates_enabled(self) -> bool {
        !self.no_ui && !self.no_title
    }

    /// Whether welcome banners and non-essential startup chrome should be shown.
    pub const fn show_startup_chrome(self) -> bool {
        !self.no_ui && !self.quiet
    }

    /// Whether the startup speculative first frame should paint given argv safety.
    pub const fn should_prepaint(self, launch_argv_safe: bool) -> bool {
        if self.no_ui {
            return false;
        }
        match self.prepaint {
            PrepaintMode::Off => false,
            PrepaintMode::Force => true,
            PrepaintMode::On => launch_argv_safe && !self.quiet,
        }
    }
}

/// Classification of raw launch CLI arguments for speculative startup prepaint (`cli/prepaint.ts`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrepaintArgv {
    pub mode: PrepaintMode,
    pub safe: bool,
    pub overlays: Vec<String>,
}

const PREPAINT_SAFE_FLAGS: &[&str] = &[
    "--no-session",
    "--no-extensions",
    "--no-skills",
    "--no-rules",
    "--no-context-files",
    "--no-tools",
    "--no-judge",
    "--no-spotlight",
    "--offline",
    "--no-lsp",
    "--no-title",
    "--no-prewalk",
    "--no-pty",
    "--standalone",
];

const PREPAINT_VALUE_FLAGS: &[&str] = &[
    "-e",
    "--extension",
    "--append-system-prompt",
    "--config",
    "--only-mcp",
    "--prepaint",
];

/// Scan launch CLI arguments (without binary path prefix) to classify prepaint eligibility.
pub fn scan_prepaint_argv(argv: &[&str]) -> PrepaintArgv {
    let mut mode = PrepaintMode::On;
    let mut safe = true;
    let mut overlays = Vec::new();
    let mut idx = 0usize;

    while idx < argv.len() {
        let Some(&arg) = argv.get(idx) else {
            break;
        };
        let (flag, inline_val) = if arg.starts_with("--") {
            match arg.split_once('=') {
                Some((head, tail)) => (head, Some(tail)),
                None => (arg, None),
            }
        } else {
            (arg, None)
        };

        if !PREPAINT_VALUE_FLAGS.contains(&flag) {
            if !PREPAINT_SAFE_FLAGS.contains(&arg) {
                safe = false;
            }
            idx = idx.saturating_add(1);
            continue;
        }

        let value = if let Some(val) = inline_val {
            Some(val)
        } else {
            idx = idx.saturating_add(1);
            argv.get(idx).copied()
        };

        if flag == "--prepaint" {
            mode = value
                .and_then(|val| PrepaintMode::parse(val).ok())
                .unwrap_or(PrepaintMode::Off);
        } else if flag == "--config" {
            if let Some(overlay) = value {
                if overlays.len() < MAX_PREPAINT_OVERLAYS {
                    let clean = sanitize_single_line(overlay);
                    if !clean.is_empty() {
                        overlays.push(clean);
                    }
                }
            }
        }

        idx = idx.saturating_add(1);
    }

    PrepaintArgv {
        mode,
        safe,
        overlays,
    }
}
