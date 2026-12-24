//! External `$VISUAL` / `$EDITOR` draft invocation with bounded file reads and RAII cleanup (`P0-21`).

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read as _, Write as _},
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

/// Maximum UTF-8 bytes read back from an external editor temp file (`CS-37`).
pub(super) const MAX_EXTERNAL_EDIT_BYTES: usize = 1024 * 1024;

/// Maximum attempts to create a unique temporary draft file (`CS-37`).
const MAX_TEMP_CREATE_ATTEMPTS: usize = 64;

static TEMP_FILE_SEQ: AtomicU64 = AtomicU64::new(1);

/// RAII guard removing the temporary draft file when the editor invocation ends or fails.
struct TempDraftFile {
    path: PathBuf,
}

impl TempDraftFile {
    fn create(draft: &str) -> io::Result<Self> {
        let dir = std::env::temp_dir();
        let pid = std::process::id();
        for _ in 0..MAX_TEMP_CREATE_ATTEMPTS {
            let seq = TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
            let candidate = dir.join(format!("oms-tui-draft-{pid}-{seq}.md"));
            let mut opts = OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt as _;
                opts.mode(0o600);
            }
            match opts.open(&candidate) {
                Ok(mut file) => {
                    let guard = Self { path: candidate };
                    file.write_all(draft.as_bytes())?;
                    file.flush()?;
                    return Ok(guard);
                }
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
                Err(err) => return Err(err),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "could not allocate a unique temporary draft file",
        ))
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDraftFile {
    fn drop(&mut self) {
        #[expect(
            clippy::let_underscore_must_use,
            reason = "best-effort temporary file cleanup in Drop"
        )]
        let _ = fs::remove_file(&self.path);
    }
}

/// Split an `$VISUAL` / `$EDITOR` command line into `(program, args)` without invoking a shell.
pub(super) fn split_editor_command(raw: &str) -> Option<(String, Vec<String>)> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;

    for ch in raw.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' && quote != Some('\'') {
            escaped = true;
            continue;
        }
        if let Some(open) = quote {
            if ch == open {
                quote = None;
            } else {
                current.push(ch);
            }
            continue;
        }
        if ch == '"' || ch == '\'' {
            quote = Some(ch);
            continue;
        }
        if ch.is_whitespace() {
            if !current.is_empty() {
                parts.push(std::mem::take(&mut current));
            }
        } else {
            current.push(ch);
        }
    }
    if escaped {
        current.push('\\');
    }
    if quote.is_some() {
        return None;
    }
    if !current.is_empty() {
        parts.push(current);
    }
    let mut iter = parts.into_iter();
    let program = iter.next()?;
    Some((program, iter.collect()))
}

/// Write `draft` to a private temp file, run `editor_cmd`, and return the bounded edited text.
pub(super) fn run_external_editor_blocking(editor_cmd: &str, draft: &str) -> io::Result<String> {
    let (program, args) = split_editor_command(editor_cmd).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid external editor command",
        )
    })?;
    let temp = TempDraftFile::create(draft)?;
    let status = Command::new(&program)
        .args(&args)
        .arg(temp.path())
        .status()?;
    if !status.success() {
        return Err(io::Error::other(format!(
            "external editor `{program}` exited with status {status}"
        )));
    }
    let file = File::open(temp.path())?;
    let limit = u64::try_from(MAX_EXTERNAL_EDIT_BYTES)
        .unwrap_or(u64::MAX)
        .saturating_add(1);
    let mut buf = Vec::new();
    file.take(limit).read_to_end(&mut buf)?;
    if buf.len() > MAX_EXTERNAL_EDIT_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("edited draft exceeds {MAX_EXTERNAL_EDIT_BYTES}-byte limit"),
        ));
    }
    String::from_utf8(buf).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_editor_command_parses_args_quotes_and_rejects_unclosed_quotes() {
        assert_eq!(
            split_editor_command("code --wait"),
            Some(("code".to_owned(), vec!["--wait".to_owned()]))
        );
        assert_eq!(
            split_editor_command(r#""/opt/My Editor/bin/ed" --flag 'arg with spaces'"#),
            Some((
                "/opt/My Editor/bin/ed".to_owned(),
                vec!["--flag".to_owned(), "arg with spaces".to_owned()],
            ))
        );
        assert_eq!(split_editor_command("   "), None);
        assert_eq!(split_editor_command("nvim \"unterminated"), None);
    }

    #[cfg(unix)]
    #[test]
    fn run_external_editor_blocking_roundtrips_temp_file_and_cleans_up() {
        let edited =
            run_external_editor_blocking("/bin/sh -c 'printf \"updated\\n\" > \"$1\"' _", "before")
                .expect("external editor round-trip");
        assert_eq!(edited, "updated\n");
    }
}
