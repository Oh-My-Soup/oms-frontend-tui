//! Reads `oh-my-soup` theme files in JSON.

use std::collections::BTreeMap;

use serde_json::Value;
use thiserror::Error;

use super::{OmsTheme, RgbColor, SoupLogoPalette, SymbolPreset, xterm_256_to_rgb};
use crate::tsp::sanitize_single_line;

/// Errors returned when loading or parsing a custom `oh-my-soup` theme JSON document.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ThemeError {
    #[error("invalid theme JSON: {0}")]
    Json(String),
    #[error("missing required theme field `{0}`")]
    MissingField(String),
    #[error("invalid color token `{key}` value `{value}`")]
    InvalidColor { key: String, value: String },
    #[error("theme `{0}` not found")]
    NotFound(String),
    #[error("invalid theme name `{0}`")]
    InvalidName(String),
    #[error("theme file exceeds {max_bytes} byte limit")]
    FileTooLarge { max_bytes: usize },
    #[error("theme I/O error: {0}")]
    Io(String),
}

impl OmsTheme {
    /// Parse an upstream `oh-my-soup` theme JSON file (`dark.json`, `light.json`, or custom user theme).
    pub fn from_json_str(raw: &str) -> Result<Self, ThemeError> {
        let root: Value = serde_json::from_str(raw)
            .map_err(|error| ThemeError::Json(sanitize_single_line(&error.to_string())))?;
        Self::from_json_value(&root)
    }

    /// Parse an upstream `oh-my-soup` theme from a deserialized JSON [`Value`].
    pub fn from_json_value(root: &Value) -> Result<Self, ThemeError> {
        let obj = root
            .as_object()
            .ok_or_else(|| ThemeError::Json("root value must be a JSON object".to_owned()))?;

        let raw_name = obj
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| ThemeError::MissingField("name".to_owned()))?;
        let name = sanitize_single_line(raw_name);
        if name.is_empty() {
            return Err(ThemeError::InvalidName(String::new()));
        }

        let vars = resolve_vars_map(obj.get("vars").and_then(Value::as_object))?;

        let base = Self::dark();
        let term_obj = obj.get("terminal").and_then(Value::as_object);
        let terminal_bg = match term_obj.and_then(|terminal| terminal.get("background")) {
            Some(value) => {
                resolve_raw_color("terminal.background", value, &vars, base.terminal_bg)?
            }
            None => base.terminal_bg,
        };
        let foreground_rgb = match term_obj.and_then(|terminal| terminal.get("foreground")) {
            Some(value) => {
                resolve_raw_color("terminal.foreground", value, &vars, base.terminal_fg)?
            }
            None => base.terminal_fg,
        };
        let terminal_widget = match term_obj.and_then(|terminal| terminal.get("widget")) {
            Some(value) => resolve_raw_color("terminal.widget", value, &vars, terminal_bg)?,
            None => terminal_bg,
        };

        let colors = obj
            .get("colors")
            .and_then(Value::as_object)
            .ok_or_else(|| ThemeError::MissingField("colors".to_owned()))?;

        let req = |key: &str| -> Result<RgbColor, ThemeError> {
            let value = colors
                .get(key)
                .ok_or_else(|| ThemeError::MissingField(format!("colors.{key}")))?;
            resolve_raw_color(key, value, &vars, foreground_rgb)
        };
        let opt = |key: &str, fallback: RgbColor| -> Result<RgbColor, ThemeError> {
            match colors.get(key) {
                Some(value) => resolve_raw_color(key, value, &vars, fallback),
                None => Ok(fallback),
            }
        };

        let accent = req("accent")?;
        let thinking_xhigh = req("thinkingXhigh")?;
        let symbol_preset = obj
            .get("symbols")
            .and_then(Value::as_object)
            .and_then(|symbols| symbols.get("preset"))
            .and_then(Value::as_str)
            .and_then(SymbolPreset::parse)
            .unwrap_or(SymbolPreset::Unicode);

        Ok(Self {
            name,
            symbol_preset,
            terminal_bg,
            terminal_fg: foreground_rgb,
            terminal_widget,
            accent,
            border: req("border")?,
            border_accent: req("borderAccent")?,
            border_muted: req("borderMuted")?,
            success: req("success")?,
            error: req("error")?,
            warning: req("warning")?,
            muted: req("muted")?,
            dim: req("dim")?,
            text: opt("text", foreground_rgb)?,
            thinking_text: req("thinkingText")?,
            selected_bg: req("selectedBg")?,
            user_message_bg: req("userMessageBg")?,
            user_message_text: opt("userMessageText", foreground_rgb)?,
            custom_message_bg: req("customMessageBg")?,
            custom_message_label: req("customMessageLabel")?,
            tool_pending_bg: req("toolPendingBg")?,
            tool_success_bg: req("toolSuccessBg")?,
            tool_error_bg: req("toolErrorBg")?,
            tool_output: req("toolOutput")?,
            tool_diff_added: req("toolDiffAdded")?,
            tool_diff_removed: req("toolDiffRemoved")?,
            tool_diff_context: req("toolDiffContext")?,
            md_heading: req("mdHeading")?,
            md_link: req("mdLink")?,
            md_link_url: req("mdLinkUrl")?,
            md_code: req("mdCode")?,
            md_code_block: req("mdCodeBlock")?,
            md_code_block_border: req("mdCodeBlockBorder")?,
            md_quote: req("mdQuote")?,
            md_quote_border: req("mdQuoteBorder")?,
            md_hr: req("mdHr")?,
            md_list_bullet: req("mdListBullet")?,
            syntax_comment: req("syntaxComment")?,
            syntax_keyword: req("syntaxKeyword")?,
            syntax_function: req("syntaxFunction")?,
            syntax_variable: req("syntaxVariable")?,
            syntax_string: req("syntaxString")?,
            syntax_number: req("syntaxNumber")?,
            syntax_type: req("syntaxType")?,
            thinking_off: req("thinkingOff")?,
            thinking_minimal: req("thinkingMinimal")?,
            thinking_low: req("thinkingLow")?,
            thinking_medium: req("thinkingMedium")?,
            thinking_high: req("thinkingHigh")?,
            thinking_xhigh,
            thinking_max: opt("thinkingMax", thinking_xhigh)?,
            bash_mode: req("bashMode")?,
            python_mode: req("pythonMode")?,
            btw_mode: opt("btwMode", accent)?,
            status_line_bg: req("statusLineBg")?,
            status_line_sep: req("statusLineSep")?,
            status_line_model: req("statusLineModel")?,
            status_line_path: req("statusLinePath")?,
            status_line_git_clean: req("statusLineGitClean")?,
            status_line_git_dirty: req("statusLineGitDirty")?,
            status_line_context: req("statusLineContext")?,
            status_line_spend: req("statusLineSpend")?,
            welcome_gradient_start: opt("welcomeGradientStart", RgbColor::new(0xff, 0x5c, 0xc8))?,
            welcome_gradient_end: opt("welcomeGradientEnd", RgbColor::new(0x78, 0xff, 0xdc))?,
            logo: SoupLogoPalette {
                bowl: opt("welcomeLogoBowl", SoupLogoPalette::SOUP_DEFAULTS.bowl)?,
                speckle: opt("welcomeLogoSpeckle", SoupLogoPalette::SOUP_DEFAULTS.speckle)?,
                rim: opt("welcomeLogoRim", SoupLogoPalette::SOUP_DEFAULTS.rim)?,
                oh: opt("welcomeLogoOh", SoupLogoPalette::SOUP_DEFAULTS.oh)?,
                my: opt("welcomeLogoMy", SoupLogoPalette::SOUP_DEFAULTS.my)?,
                my_alt: opt("welcomeLogoMyAlt", SoupLogoPalette::SOUP_DEFAULTS.my_alt)?,
            },
        })
    }
}

/// Maximum allowed chained variable indirection depth in theme `vars` (`CS-37`).
const MAX_THEME_VAR_DEPTH: usize = 64;

fn resolve_vars_map(
    vars_obj: Option<&serde_json::Map<String, Value>>,
) -> Result<BTreeMap<String, RgbColor>, ThemeError> {
    let Some(raw_vars) = vars_obj else {
        return Ok(BTreeMap::new());
    };
    let mut resolved = BTreeMap::new();
    let fallback = RgbColor::new(0xd4, 0xd4, 0xd4);
    for key in raw_vars.keys() {
        let rgb = resolve_var_chain(key, raw_vars, &mut resolved, fallback)?;
        resolved.insert(key.clone(), rgb);
    }
    Ok(resolved)
}

fn resolve_var_chain(
    start_key: &str,
    raw_vars: &serde_json::Map<String, Value>,
    resolved: &mut BTreeMap<String, RgbColor>,
    fallback: RgbColor,
) -> Result<RgbColor, ThemeError> {
    let mut visiting: Vec<&str> = Vec::new();
    let mut current = start_key;

    let final_rgb = loop {
        if let Some(&cached) = resolved.get(current) {
            break cached;
        }
        if visiting.contains(&current) {
            return Err(ThemeError::InvalidColor {
                key: sanitize_single_line(current),
                value: "circular var reference".to_owned(),
            });
        }
        if visiting.len() >= MAX_THEME_VAR_DEPTH {
            return Err(ThemeError::InvalidColor {
                key: sanitize_single_line(current),
                value: format!("var reference depth exceeds {MAX_THEME_VAR_DEPTH}"),
            });
        }
        let Some(val) = raw_vars.get(current) else {
            return Err(ThemeError::InvalidColor {
                key: sanitize_single_line(current),
                value: "missing var reference".to_owned(),
            });
        };
        visiting.push(current);

        match val {
            Value::String(text) => {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    break fallback;
                }
                if let Some((next_key, _)) = raw_vars.get_key_value(trimmed) {
                    current = next_key.as_str();
                } else {
                    break RgbColor::from_hex(trimmed).ok_or_else(|| ThemeError::InvalidColor {
                        key: sanitize_single_line(current),
                        value: sanitize_single_line(text),
                    })?;
                }
            }
            other => break resolve_raw_color(current, other, resolved, fallback)?,
        }
    };

    for seen in visiting {
        resolved.insert(seen.to_owned(), final_rgb);
    }
    Ok(final_rgb)
}

fn resolve_raw_color(
    key: &str,
    val: &Value,
    vars: &BTreeMap<String, RgbColor>,
    empty_fallback: RgbColor,
) -> Result<RgbColor, ThemeError> {
    match val {
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return Ok(empty_fallback);
            }
            if let Some(&var_rgb) = vars.get(trimmed) {
                return Ok(var_rgb);
            }
            RgbColor::from_hex(trimmed).ok_or_else(|| ThemeError::InvalidColor {
                key: sanitize_single_line(key),
                value: sanitize_single_line(text),
            })
        }
        Value::Number(number) => {
            let idx = number
                .as_u64()
                .and_then(|wide| u8::try_from(wide).ok())
                .ok_or_else(|| ThemeError::InvalidColor {
                    key: sanitize_single_line(key),
                    value: sanitize_single_line(&number.to_string()),
                })?;
            Ok(xterm_256_to_rgb(idx))
        }
        other => Err(ThemeError::InvalidColor {
            key: sanitize_single_line(key),
            value: sanitize_single_line(&other.to_string()),
        }),
    }
}
