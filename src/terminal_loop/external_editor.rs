//! External `$VISUAL` / `$EDITOR` draft invocation with bounded file reads, signal shielding,
//! and RAII cleanup.

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read as _, Write as _},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

/// RAII guard marking an external editor invocation active in a shared [`AtomicBool`].
///
/// Sets the flag to `true` before leaving raw mode and unconditionally resets it to `false`
/// when dropped after raw mode is restored (or on error / unwind).
pub(super) struct ExternalEditorActiveGuard {
    flag: Arc<AtomicBool>,
}

impl ExternalEditorActiveGuard {
    pub(super) fn enter(flag: &Arc<AtomicBool>) -> Self {
        flag.store(true, Ordering::SeqCst);
        Self {
            flag: Arc::clone(flag),
        }
    }
}

impl Drop for ExternalEditorActiveGuard {
    fn drop(&mut self) {
        self.flag.store(false, Ordering::SeqCst);
    }
}

/// Signal shield catching `SIGINT` (`Ctrl+C`) and `SIGQUIT` (`Ctrl+\`) on Unix while a foreground
/// external editor shares the controlling terminal's process group so editor interrupts never
/// terminate the parent TUI process.
#[cfg(unix)]
pub(super) struct EditorSignalShield {
    sigint: Option<tokio::signal::unix::Signal>,
    sigquit: Option<tokio::signal::unix::Signal>,
}

#[cfg(not(unix))]
pub(super) struct EditorSignalShield;

impl EditorSignalShield {
    #[cfg(unix)]
    pub(super) fn arm() -> Self {
        use tokio::signal::unix::{SignalKind, signal};

        Self {
            sigint: signal(SignalKind::interrupt()).ok(),
            sigquit: signal(SignalKind::quit()).ok(),
        }
    }

    #[cfg(not(unix))]
    pub(super) const fn arm() -> Self {
        Self
    }
}

#[cfg(unix)]
async fn recv_optional_signal(listener: &mut Option<tokio::signal::unix::Signal>) {
    match listener {
        Some(sig) => {
            let _ = sig.recv().await;
        }
        None => std::future::pending().await,
    }
}

/// Run the external editor on a blocking thread while draining `SIGINT` / `SIGQUIT` on Unix so
/// `Ctrl+C` or `Ctrl+\` inside the editor never terminates the parent TUI process.
#[cfg(unix)]
pub(super) async fn run_external_editor_with_shield(
    editor_cmd: String,
    draft: String,
    shield: &mut EditorSignalShield,
) -> io::Result<String> {
    let mut task =
        tokio::task::spawn_blocking(move || run_external_editor_blocking(&editor_cmd, &draft));
    let joined = loop {
        tokio::select! {
            res = &mut task => break res,
            () = recv_optional_signal(&mut shield.sigint) => {}
            () = recv_optional_signal(&mut shield.sigquit) => {}
        }
    };
    joined.map_err(|err| io::Error::other(format!("external editor task failed: {err}")))?
}

/// Run the external editor on a blocking thread (non-Unix platforms).
#[cfg(not(unix))]
pub(super) async fn run_external_editor_with_shield(
    editor_cmd: String,
    draft: String,
    _shield: &mut EditorSignalShield,
) -> io::Result<String> {
    tokio::task::spawn_blocking(move || run_external_editor_blocking(&editor_cmd, &draft))
        .await
        .map_err(|err| io::Error::other(format!("external editor task failed: {err}")))?
}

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
///
/// Uses Win32 argv rules on Windows (preserving `\` path separators) and POSIX shell quoting
/// rules on Unix.
pub(super) fn split_editor_command(raw: &str) -> Option<(String, Vec<String>)> {
    if cfg!(windows) {
        split_editor_command_windows(raw)
    } else {
        split_editor_command_unix(raw)
    }
}

/// Split a Windows `$VISUAL` / `$EDITOR` command line using Win32 argv rules:
/// backslashes are preserved as literal path separators unless immediately preceding `"` (where
/// `2n` backslashes emit `n` literal backslashes and toggle quoting, and `2n + 1` emit `n`
/// literal backslashes plus a literal `"`). Single quotes are ordinary filename characters.
fn split_editor_command_windows(raw: &str) -> Option<(String, Vec<String>)> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut in_quotes = false;
    let mut chars = raw.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch == '\\' {
            in_token = true;
            let mut slash_count: usize = 1;
            while chars.next_if_eq(&'\\').is_some() {
                slash_count = slash_count.saturating_add(1);
            }
            if chars.next_if_eq(&'"').is_some() {
                for _ in 0..(slash_count / 2) {
                    current.push('\\');
                }
                if slash_count.is_multiple_of(2) {
                    in_quotes = !in_quotes;
                } else {
                    current.push('"');
                }
            } else {
                for _ in 0..slash_count {
                    current.push('\\');
                }
            }
            continue;
        }
        if ch == '"' {
            in_token = true;
            in_quotes = !in_quotes;
            continue;
        }
        if !in_quotes && ch.is_whitespace() {
            if in_token {
                parts.push(std::mem::take(&mut current));
                in_token = false;
            }
            continue;
        }
        in_token = true;
        current.push(ch);
    }

    if in_quotes {
        return None;
    }
    if in_token {
        parts.push(current);
    }
    finalize_command_parts(parts)
}

/// Split a Unix `$VISUAL` / `$EDITOR` command line using POSIX shell quoting rules without
/// invoking a shell:
/// - Single quotes preserve every character literally.
/// - Double quotes treat `\` as an escape only before `"`, `\`, `$`, `` ` ``, or newline; all
///   other `\x` sequences keep the backslash verbatim.
/// - Outside quotes, `\` escapes the following character (or joins a `\<newline>` continuation).
fn split_editor_command_unix(raw: &str) -> Option<(String, Vec<String>)> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut quote: Option<char> = None;
    let mut chars = raw.chars().peekable();

    while let Some(ch) = chars.next() {
        match quote {
            Some('\'') => {
                if ch == '\'' {
                    quote = None;
                } else {
                    current.push(ch);
                }
            }
            Some('"') => {
                if ch == '"' {
                    quote = None;
                } else if ch == '\\' {
                    if let Some(escaped) =
                        chars.next_if(|next| matches!(next, '"' | '\\' | '$' | '`'))
                    {
                        current.push(escaped);
                    } else if chars.next_if_eq(&'\n').is_some() {
                        // POSIX line continuation inside double quotes.
                    } else {
                        current.push('\\');
                    }
                } else {
                    current.push(ch);
                }
            }
            _ => {
                if ch == '\\' {
                    if chars.next_if_eq(&'\n').is_some() {
                        continue;
                    }
                    in_token = true;
                    if let Some(escaped) = chars.next() {
                        current.push(escaped);
                    } else {
                        current.push('\\');
                    }
                } else if ch == '"' || ch == '\'' {
                    quote = Some(ch);
                    in_token = true;
                } else if ch.is_whitespace() {
                    if in_token {
                        parts.push(std::mem::take(&mut current));
                        in_token = false;
                    }
                } else {
                    in_token = true;
                    current.push(ch);
                }
            }
        }
    }

    if quote.is_some() {
        return None;
    }
    if in_token {
        parts.push(current);
    }
    finalize_command_parts(parts)
}

fn finalize_command_parts(parts: Vec<String>) -> Option<(String, Vec<String>)> {
    let mut iter = parts.into_iter();
    let program = iter.next()?;
    if program.is_empty() {
        return None;
    }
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
    fn split_editor_command_parses_common_flags_and_rejects_invalid_quotes() {
        assert_eq!(
            split_editor_command("code --wait"),
            Some(("code".to_owned(), vec!["--wait".to_owned()]))
        );
        assert_eq!(split_editor_command("   "), None);
        assert_eq!(split_editor_command("\"\" --wait"), None);
        assert_eq!(split_editor_command("nvim \"unterminated"), None);

        #[cfg(windows)]
        assert_eq!(
            split_editor_command(r#""C:\Program Files\Microsoft VS Code\bin\code.cmd" --wait"#),
            Some((
                r"C:\Program Files\Microsoft VS Code\bin\code.cmd".to_owned(),
                vec!["--wait".to_owned()],
            ))
        );

        #[cfg(not(windows))]
        assert_eq!(
            split_editor_command(r#""/opt/My Editor/bin/ed" --flag 'arg with spaces'"#),
            Some((
                "/opt/My Editor/bin/ed".to_owned(),
                vec!["--flag".to_owned(), "arg with spaces".to_owned()],
            ))
        );
    }

    #[test]
    fn split_editor_command_windows_preserves_backslashes_and_applies_win32_quote_rules() {
        assert_eq!(
            split_editor_command_windows(r"C:\Windows\System32\notepad.exe"),
            Some((r"C:\Windows\System32\notepad.exe".to_owned(), Vec::new()))
        );
        assert_eq!(
            split_editor_command_windows(
                r#""C:\Program Files\Microsoft VS Code\bin\code.cmd" --wait"#
            ),
            Some((
                r"C:\Program Files\Microsoft VS Code\bin\code.cmd".to_owned(),
                vec!["--wait".to_owned()],
            ))
        );
        assert_eq!(
            split_editor_command_windows(r"\\fileserver\tools\nvim.exe --clean"),
            Some((
                r"\\fileserver\tools\nvim.exe".to_owned(),
                vec!["--clean".to_owned()],
            ))
        );
        assert_eq!(
            split_editor_command_windows(
                r"C:\Users\O'Connor\AppData\Local\Programs\nvim\bin\nvim.exe --wait"
            ),
            Some((
                r"C:\Users\O'Connor\AppData\Local\Programs\nvim\bin\nvim.exe".to_owned(),
                vec!["--wait".to_owned()],
            ))
        );
        assert_eq!(
            split_editor_command_windows(
                r#""C:\Program Files\Editor\ed.exe" --title "hello \"world\"" --dir "C:\Temp\\""#
            ),
            Some((
                r"C:\Program Files\Editor\ed.exe".to_owned(),
                vec![
                    "--title".to_owned(),
                    r#"hello "world""#.to_owned(),
                    "--dir".to_owned(),
                    r"C:\Temp\".to_owned(),
                ],
            ))
        );
        assert_eq!(
            split_editor_command_windows(
                r#""C:\Program Files\Editor\ed.exe" --arg "a\\\"b" --empty """#
            ),
            Some((
                r"C:\Program Files\Editor\ed.exe".to_owned(),
                vec![
                    "--arg".to_owned(),
                    r#"a\"b"#.to_owned(),
                    "--empty".to_owned(),
                    String::new(),
                ],
            ))
        );
        assert_eq!(
            split_editor_command_windows(r#""C:\Program Files\unterminated"#),
            None
        );
        assert_eq!(split_editor_command_windows(r#""C:\dir\" --wait"#), None);
        assert_eq!(split_editor_command_windows(r#""" --wait"#), None);
        assert_eq!(split_editor_command_windows("   "), None);
    }

    #[test]
    fn split_editor_command_unix_applies_posix_single_and_double_quote_escaping() {
        assert_eq!(
            split_editor_command_unix(r#""/opt/My Editor/bin/ed" --flag 'arg with spaces'"#),
            Some((
                "/opt/My Editor/bin/ed".to_owned(),
                vec!["--flag".to_owned(), "arg with spaces".to_owned()],
            ))
        );
        assert_eq!(
            split_editor_command_unix(r"/opt/My\ Editor/bin/ed --wait"),
            Some((
                "/opt/My Editor/bin/ed".to_owned(),
                vec!["--wait".to_owned()],
            ))
        );
        assert_eq!(
            split_editor_command_unix(r#"/bin/sh -c "printf \"updated\n\" > \"\$1\"" _"#),
            Some((
                "/bin/sh".to_owned(),
                vec![
                    "-c".to_owned(),
                    r#"printf "updated\n" > "$1""#.to_owned(),
                    "_".to_owned(),
                ],
            ))
        );
        assert_eq!(
            split_editor_command_unix(r#"nvim --cmd "echo \"a\\b\tc \`cmd\` \$HOME\"""#),
            Some((
                "nvim".to_owned(),
                vec![
                    "--cmd".to_owned(),
                    r#"echo "a\b\tc `cmd` $HOME""#.to_owned(),
                ],
            ))
        );
        assert_eq!(
            split_editor_command_unix(r#"emacsclient -c -a """#),
            Some((
                "emacsclient".to_owned(),
                vec!["-c".to_owned(), "-a".to_owned(), String::new()],
            ))
        );
        assert_eq!(split_editor_command_unix(r#""" --wait"#), None);
        assert_eq!(split_editor_command_unix("'' --wait"), None);
        assert_eq!(split_editor_command_unix("nvim \"unterminated"), None);
        assert_eq!(split_editor_command_unix("nvim 'unterminated"), None);
        assert_eq!(split_editor_command_unix("   "), None);
    }

    #[cfg(unix)]
    #[test]
    fn run_external_editor_blocking_roundtrips_temp_file_and_cleans_up() {
        let edited =
            run_external_editor_blocking("/bin/sh -c 'printf \"updated\\n\" > \"$1\"' _", "before")
                .expect("external editor round-trip");
        assert_eq!(edited, "updated\n");

        let double_quoted = run_external_editor_blocking(
            r#"/bin/sh -c "printf \"updated\n\" > \"\$1\"" _"#,
            "before",
        )
        .expect("double-quoted POSIX editor round-trip");
        assert_eq!(double_quoted, "updated\n");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn external_editor_signal_shield_survives_sigint_and_sigquit_from_editor() {
        let mut shield = EditorSignalShield::arm();
        assert!(shield.sigint.is_some());
        assert!(shield.sigquit.is_some());
        let edited = run_external_editor_with_shield(
            "/bin/sh -c 'kill -INT $PPID; kill -QUIT $PPID; printf \"survived\\n\" > \"$1\"' _"
                .to_owned(),
            "initial draft".to_owned(),
            &mut shield,
        )
        .await
        .expect("parent process must survive SIGINT and SIGQUIT sent while editor runs");
        assert_eq!(edited, "survived\n");
    }
}
