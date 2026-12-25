//! Pure-Rust bounded YAML & legacy JSON parser for `keybindings.yml`.
//!
//! Supports flat YAML mappings (`action: "ctrl+q"`, `action: ["ctrl+q", "ctrl+enter"]`,
//! block sequence lists `- ctrl+q`, `#` comments, quoted strings, and legacy JSON files),
//! migrating pre-namespace upstream action identifiers to canonical namespaced IDs.

use std::collections::BTreeMap;

use serde_json::Value;
use thiserror::Error;

use super::chord::{KeyChord, KeyChordParseError};
use crate::tsp::sanitize_single_line;

/// Maximum `keybindings.yml` file size accepted before failing closed (`CS-37`).
pub const MAX_KEYBINDINGS_FILE_BYTES: usize = 128 * 1024;

/// Maximum distinct action bindings parsed from a single file (`CS-37`).
pub const MAX_KEYBINDING_ENTRIES: usize = 256;

/// Maximum chords bound to any single action (`CS-37`).
const MAX_CHORDS_PER_ACTION: usize = 8;

/// Errors returned while loading or parsing a user `keybindings.yml` file.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum KeybindingLoadError {
    #[error("keybindings file exceeds {MAX_KEYBINDINGS_FILE_BYTES} byte safety limit")]
    FileTooLarge,
    #[error("keybindings file contains more than {MAX_KEYBINDING_ENTRIES} entries")]
    TooManyEntries,
    #[error("keybindings I/O error: {0}")]
    Io(String),
    #[error("keybindings syntax error at line {line}: {detail}")]
    Syntax { line: usize, detail: String },
    #[error("invalid chord for action `{action}`: {source}")]
    InvalidChord {
        action: String,
        source: KeyChordParseError,
    },
}

/// Parsed raw entries mapping canonical action ID -> list of parsed chords (empty list = unbound).
pub(super) fn parse_keybindings_yaml_or_json(
    raw: &str,
) -> Result<BTreeMap<String, Vec<KeyChord>>, KeybindingLoadError> {
    if raw.len() > MAX_KEYBINDINGS_FILE_BYTES {
        return Err(KeybindingLoadError::FileTooLarge);
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(BTreeMap::new());
    }
    if trimmed.starts_with('{') {
        return parse_json_keybindings(trimmed);
    }
    parse_yaml_keybindings(raw)
}

fn parse_json_keybindings(
    raw: &str,
) -> Result<BTreeMap<String, Vec<KeyChord>>, KeybindingLoadError> {
    let parsed: Value = serde_json::from_str(raw).map_err(|err| KeybindingLoadError::Syntax {
        line: 1,
        detail: sanitize_single_line(&err.to_string()),
    })?;
    let Some(obj) = parsed.as_object() else {
        return Err(KeybindingLoadError::Syntax {
            line: 1,
            detail: "expected top-level JSON object".to_owned(),
        });
    };
    if obj.len() > MAX_KEYBINDING_ENTRIES {
        return Err(KeybindingLoadError::TooManyEntries);
    }

    let mut out = BTreeMap::new();
    for (raw_key, val) in obj {
        let action = migrate_legacy_action_name(raw_key).to_owned();
        let chords = match val {
            Value::Null => continue,
            Value::String(chord_str) => vec![parse_chord_for(&action, chord_str)?],
            Value::Array(items) => {
                let mut list = Vec::with_capacity(items.len().min(MAX_CHORDS_PER_ACTION));
                for item in items.iter().take(MAX_CHORDS_PER_ACTION) {
                    let Some(chord_str) = item.as_str() else {
                        let safe_action = sanitize_single_line(&action);
                        return Err(KeybindingLoadError::Syntax {
                            line: 1,
                            detail: format!(
                                "action `{safe_action}` array elements must be strings"
                            ),
                        });
                    };
                    list.push(parse_chord_for(&action, chord_str)?);
                }
                list
            }
            _ => {
                let safe_action = sanitize_single_line(&action);
                return Err(KeybindingLoadError::Syntax {
                    line: 1,
                    detail: format!(
                        "action `{safe_action}` must be a chord string or array of strings"
                    ),
                });
            }
        };
        out.insert(action, chords);
    }
    Ok(out)
}

fn parse_yaml_keybindings(
    raw: &str,
) -> Result<BTreeMap<String, Vec<KeyChord>>, KeybindingLoadError> {
    let mut raw_entries: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut current_list_key: Option<String> = None;

    for (zero_idx, full_line) in raw.lines().enumerate() {
        let line_no = zero_idx.saturating_add(1);
        let stripped = strip_yaml_comment(full_line);
        let trimmed = stripped.trim();
        if trimmed.is_empty() || trimmed == "---" || trimmed == "..." {
            continue;
        }

        if let Some(item_rest) = trimmed.strip_prefix('-') {
            let is_seq_item = item_rest.is_empty() || item_rest.starts_with(char::is_whitespace);
            if is_seq_item {
                let Some(active_key) = current_list_key.as_ref() else {
                    return Err(KeybindingLoadError::Syntax {
                        line: line_no,
                        detail: "unexpected YAML sequence item without preceding action key"
                            .to_owned(),
                    });
                };
                let scalar = unquote_scalar(item_rest.trim(), line_no)?;
                if let Some(list) = raw_entries.get_mut(active_key) {
                    if list.len() < MAX_CHORDS_PER_ACTION {
                        list.push(scalar);
                    }
                }
                continue;
            }
        }

        current_list_key = None;
        let Some((lhs, rhs)) = split_yaml_key_value(trimmed) else {
            return Err(KeybindingLoadError::Syntax {
                line: line_no,
                detail: "expected `action: chord` mapping".to_owned(),
            });
        };

        let raw_key = unquote_scalar(lhs.trim(), line_no)?;
        if raw_key.is_empty() {
            return Err(KeybindingLoadError::Syntax {
                line: line_no,
                detail: "empty action name".to_owned(),
            });
        }
        let action = migrate_legacy_action_name(&raw_key).to_owned();
        if !raw_entries.contains_key(&action) && raw_entries.len() >= MAX_KEYBINDING_ENTRIES {
            return Err(KeybindingLoadError::TooManyEntries);
        }

        let val = rhs.trim();
        if val.is_empty() {
            raw_entries.entry(action.clone()).or_default();
            current_list_key = Some(action);
        } else if val == "~" || val.eq_ignore_ascii_case("null") {
            // Explicit null keeps default binding.
        } else if val.starts_with('[') {
            let items = parse_flow_sequence(val, line_no)?;
            raw_entries.insert(action, items);
        } else {
            let scalar = unquote_scalar(val, line_no)?;
            raw_entries.insert(action, vec![scalar]);
        }
    }

    let mut parsed = BTreeMap::new();
    for (action, chord_strs) in raw_entries {
        let mut chords = Vec::with_capacity(chord_strs.len());
        for chord_str in chord_strs {
            chords.push(parse_chord_for(&action, &chord_str)?);
        }
        parsed.insert(action, chords);
    }
    Ok(parsed)
}

fn parse_chord_for(action: &str, raw: &str) -> Result<KeyChord, KeybindingLoadError> {
    KeyChord::parse(raw).map_err(|source| KeybindingLoadError::InvalidChord {
        action: sanitize_single_line(action),
        source,
    })
}

fn strip_yaml_comment(line: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    for (byte_idx, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_double && ch == '\\' {
            escaped = true;
            continue;
        }
        if !in_double && ch == '\'' {
            in_single = !in_single;
            continue;
        }
        if !in_single && ch == '"' {
            in_double = !in_double;
            continue;
        }
        if !in_single && !in_double && ch == '#' {
            return line.get(..byte_idx).unwrap_or(line);
        }
    }
    line
}

fn split_yaml_key_value(line: &str) -> Option<(&str, &str)> {
    let mut in_single = false;
    let mut in_double = false;
    for (byte_idx, ch) in line.char_indices() {
        if !in_double && ch == '\'' {
            in_single = !in_single;
        } else if !in_single && ch == '"' {
            in_double = !in_double;
        } else if !in_single && !in_double && ch == ':' {
            let after = line.get(byte_idx + 1..)?;
            if after.is_empty() || after.starts_with(char::is_whitespace) {
                return Some((line.get(..byte_idx)?, after));
            }
        }
    }
    None
}

fn parse_flow_sequence(raw: &str, line_no: usize) -> Result<Vec<String>, KeybindingLoadError> {
    let Some(inner) = raw
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
    else {
        return Err(KeybindingLoadError::Syntax {
            line: line_no,
            detail: "unclosed YAML flow sequence `[...]`".to_owned(),
        });
    };
    let trimmed = inner.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }

    let mut out = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;

    for ch in trimmed.chars() {
        if !in_double && ch == '\'' {
            in_single = !in_single;
            current.push(ch);
        } else if !in_single && ch == '"' {
            in_double = !in_double;
            current.push(ch);
        } else if !in_single && !in_double && ch == ',' {
            let item = unquote_scalar(current.trim(), line_no)?;
            if !item.is_empty() && out.len() < MAX_CHORDS_PER_ACTION {
                out.push(item);
            }
            current.clear();
        } else {
            current.push(ch);
        }
    }
    if in_single || in_double {
        return Err(KeybindingLoadError::Syntax {
            line: line_no,
            detail: "unterminated quoted string in sequence".to_owned(),
        });
    }
    let tail = current.trim();
    if !tail.is_empty() && out.len() < MAX_CHORDS_PER_ACTION {
        out.push(unquote_scalar(tail, line_no)?);
    }
    Ok(out)
}

fn unquote_scalar(raw: &str, line_no: usize) -> Result<String, KeybindingLoadError> {
    if let Some(rest) = raw.strip_prefix('"') {
        let Some(inner) = rest.strip_suffix('"') else {
            return Err(KeybindingLoadError::Syntax {
                line: line_no,
                detail: "unterminated double-quoted string".to_owned(),
            });
        };
        return Ok(inner.replace("\\\"", "\"").replace("\\\\", "\\"));
    }
    if let Some(rest) = raw.strip_prefix('\'') {
        let Some(inner) = rest.strip_suffix('\'') else {
            return Err(KeybindingLoadError::Syntax {
                line: line_no,
                detail: "unterminated single-quoted string".to_owned(),
            });
        };
        return Ok(inner.replace("''", "'"));
    }
    Ok(raw.to_owned())
}

/// Migrate pre-namespace upstream `oh-my-soup` action names to canonical namespaced identifiers.
pub(super) fn migrate_legacy_action_name(raw: &str) -> &str {
    match raw.trim() {
        "interrupt" => "app.interrupt",
        "clear" => "app.clear",
        "exit" => "app.exit",
        "suspend" => "app.suspend",
        "displayReset" => "app.display.reset",
        "cycleThinkingLevel" => "app.thinking.cycle",
        "toggleThinking" => "app.thinking.toggle",
        "selectModel" => "app.model.select",
        "selectModelTemporary" => "app.model.selectTemporary",
        "expandTools" => "app.tools.expand",
        "externalEditor" => "app.editor.external",
        "followUp" => "app.message.followUp",
        "steer" => "app.message.steer",
        "retry" => "app.retry",
        "dequeue" => "app.message.dequeue",
        "pasteTextRaw" => "app.clipboard.pasteTextRaw",
        "historySearch" => "app.history.search",
        "transcriptSearch" => "app.transcript.search",
        "pageUp" => "app.transcript.pageUp",
        "pageDown" => "app.transcript.pageDown",
        "branchGraph" => "app.tree.graph",
        other => other,
    }
}
