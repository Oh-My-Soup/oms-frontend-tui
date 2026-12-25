//! Custom JSON theme loader reading `~/.oms/themes/*.json` with path-traversal protection
//! (`CS-34`) and explicit file-size bounds (`CS-37`).

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

use super::{BUILTIN_THEME_NAMES, OmsTheme, ThemeError};

/// Maximum custom theme JSON file size accepted before failing closed (`CS-37`).
pub const MAX_THEME_JSON_BYTES: usize = 256 * 1024;

/// Default user custom themes directory (`~/.oms/themes` on Unix, `%USERPROFILE%\.oms\themes`
/// on Windows).
pub fn default_custom_themes_dir() -> Option<PathBuf> {
    let home_var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let home = std::env::var_os(home_var)?;
    if home.is_empty() {
        return None;
    }
    Some(PathBuf::from(home).join(".oms").join("themes"))
}

/// Validate a custom theme name, rejecting path separators, traversal segments, and control chars.
fn validate_theme_name(name: &str) -> Result<&str, ThemeError> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
        || trimmed.chars().any(char::is_control)
    {
        return Err(ThemeError::InvalidName(name.to_owned()));
    }
    Ok(trimmed)
}

/// Load a custom theme JSON file `<dir>/<name>.json` with strict traversal and size guards.
pub fn load_custom_theme_from_dir(dir: &Path, name: &str) -> Result<OmsTheme, ThemeError> {
    let safe_name = validate_theme_name(name)?;
    let path = dir.join(format!("{safe_name}.json"));
    let metadata = fs::metadata(&path).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            ThemeError::NotFound(safe_name.to_owned())
        } else {
            ThemeError::Io(err.to_string())
        }
    })?;
    if metadata.len() > MAX_THEME_JSON_BYTES as u64 {
        return Err(ThemeError::FileTooLarge {
            max_bytes: MAX_THEME_JSON_BYTES,
        });
    }
    let raw = fs::read_to_string(&path).map_err(|err| ThemeError::Io(err.to_string()))?;
    OmsTheme::from_json_str(&raw)
}

/// Resolve `name` from the 103 built-in themes first, then fall back to `<custom_dir>/<name>.json`
/// (built-ins win on collision, matching upstream `oh-my-soup` `loader.ts`).
pub fn load_theme_by_name(name: &str, custom_dir: Option<&Path>) -> Result<OmsTheme, ThemeError> {
    if let Some(builtin) = OmsTheme::builtin(name) {
        return Ok(builtin);
    }
    let Some(dir) = custom_dir else {
        return Err(ThemeError::NotFound(name.to_owned()));
    };
    load_custom_theme_from_dir(dir, name)
}

/// List every available theme name: all 103 built-ins plus any valid custom `*.json` stems in
/// `custom_dir`, sorted and deduplicated.
pub fn list_available_themes(custom_dir: Option<&Path>) -> Vec<String> {
    let mut names: BTreeSet<String> = BUILTIN_THEME_NAMES
        .iter()
        .map(|&name| name.to_owned())
        .collect();
    if let Some(dir) = custom_dir {
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|ext| ext.to_str()) == Some("json") {
                    if let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) {
                        if validate_theme_name(stem).is_ok() {
                            names.insert(stem.to_owned());
                        }
                    }
                }
            }
        }
    }
    names.into_iter().collect()
}
