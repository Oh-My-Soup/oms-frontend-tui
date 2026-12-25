//! Pasted-secret detection and redaction (RFC-0002 `CS-54`, `CS-56`).
//!
//! Secret payloads are NEVER exposed in `Debug` or `Display` representations.

use std::fmt;

/// A detected credential pattern inside pasted text, storing only safe span metadata.
#[derive(Clone, PartialEq, Eq)]
pub struct PastedSecretMatch {
    pub kind: &'static str,
    pub byte_start: usize,
    pub byte_end: usize,
}

impl fmt::Debug for PastedSecretMatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PastedSecretMatch")
            .field("kind", &self.kind)
            .field("byte_start", &self.byte_start)
            .field("byte_end", &self.byte_end)
            .field("value", &"[REDACTED]")
            .finish()
    }
}

impl fmt::Display for PastedSecretMatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ([REDACTED])", self.kind)
    }
}

/// Pending pasted payload awaiting operator decision after secret detection.
///
/// Redacts raw payload bytes from `Debug` and `Display` (`CS-54`, `CS-56`).
#[derive(Clone, PartialEq, Eq)]
pub struct PendingSecretPaste {
    raw_text: String,
    pub raw_mode: bool,
    pub matches: Vec<PastedSecretMatch>,
}

impl PendingSecretPaste {
    /// Construct a pending secret paste wrapper around `raw_text` and its detected matches.
    pub fn new(raw_text: String, raw_mode: bool, matches: Vec<PastedSecretMatch>) -> Self {
        Self {
            raw_text,
            raw_mode,
            matches,
        }
    }

    /// Distinct secret kinds detected in this paste.
    pub fn detected_kinds(&self) -> Vec<&'static str> {
        let mut kinds = Vec::new();
        for hit in &self.matches {
            if !kinds.contains(&hit.kind) {
                kinds.push(hit.kind);
            }
        }
        kinds
    }

    /// Number of bytes in the pending paste (without disclosing its content).
    pub fn byte_len(&self) -> usize {
        self.raw_text.len()
    }

    /// Consume and return the unredacted paste text (only after explicit operator opt-in).
    pub fn into_raw_text(self) -> String {
        self.raw_text
    }

    /// Produce a copy of the paste with every detected secret span replaced by `[REDACTED:<kind>]`.
    pub fn redacted_text(&self) -> String {
        redact_detected_secrets(&self.raw_text, &self.matches)
    }
}

impl fmt::Debug for PendingSecretPaste {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PendingSecretPaste")
            .field("raw_text", &"[REDACTED]")
            .field("byte_len", &self.raw_text.len())
            .field("raw_mode", &self.raw_mode)
            .field("matches", &self.matches)
            .finish()
    }
}

impl fmt::Display for PendingSecretPaste {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "PendingSecretPaste({} matches, [REDACTED])",
            self.matches.len()
        )
    }
}

/// Where the first `needle` ends that starts at `from` or later.
fn find_after(text: &str, from: usize, needle: &str) -> Option<usize> {
    let start = text.get(from..)?.find(needle)?;
    Some(from + start + needle.len())
}

/// Scan `text` for common API keys, cloud credentials, personal access tokens, and PEM private keys.
pub fn scan_pasted_secrets(text: &str) -> Vec<PastedSecretMatch> {
    const PEM_PREFIX: &str = "-----BEGIN ";
    const PEM_KEY_SUFFIX: &str = "PRIVATE KEY-----";
    let mut hits = Vec::new();

    // 1. PEM private key blocks
    let mut search_from = 0usize;
    while let Some(rel) = text
        .get(search_from..)
        .and_then(|slice| slice.find(PEM_PREFIX))
    {
        let start = search_from.saturating_add(rel);
        let header_end = text
            .get(start..)
            .and_then(|slice| slice.find('\n'))
            .map_or(text.len(), |off| start.saturating_add(off));
        let header = text.get(start..header_end).unwrap_or("");
        if header.contains(PEM_KEY_SUFFIX) {
            // A key can be cut off before its end, so the next header is no end.
            let end = find_after(text, header_end, "-----END ")
                .and_then(|footer| find_after(text, footer, PEM_KEY_SUFFIX))
                .unwrap_or(text.len());
            hits.push(PastedSecretMatch {
                kind: "PEM private key",
                byte_start: start,
                byte_end: end,
            });
            search_from = end;
        } else {
            search_from = start.saturating_add(PEM_PREFIX.len());
        }
    }

    // 2. Token-level prefix scanners
    let mut offset = 0usize;
    while offset < text.len() {
        let Some(rest) = text.get(offset..) else {
            break;
        };
        let Some(ch) = rest.chars().next() else {
            break;
        };
        if !is_token_char(ch) {
            offset = offset.saturating_add(ch.len_utf8());
            continue;
        }
        let token_len = rest
            .char_indices()
            .find(|(_, candidate)| !is_token_char(*candidate))
            .map_or(rest.len(), |(idx, _)| idx);
        let token = rest.get(..token_len).unwrap_or("");
        let token_start = offset;
        let token_end = offset.saturating_add(token_len);
        offset = token_end;

        let already_covered = hits
            .iter()
            .any(|hit| token_start >= hit.byte_start && token_end <= hit.byte_end);
        if already_covered {
            continue;
        }
        if let Some(kind) = classify_secret_token(token) {
            hits.push(PastedSecretMatch {
                kind,
                byte_start: token_start,
                byte_end: token_end,
            });
        }
    }

    hits.sort_by_key(|hit| hit.byte_start);
    hits
}

/// Replace all matched secret spans with `[REDACTED:<kind>]`.
pub fn redact_detected_secrets(text: &str, matches: &[PastedSecretMatch]) -> String {
    if matches.is_empty() {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    for hit in matches {
        if hit.byte_end <= cursor || hit.byte_end > text.len() {
            continue;
        }
        // A match can begin inside the one before. Then only its rest is still to be replaced.
        if let Some(before) = text.get(cursor..hit.byte_start) {
            out.push_str(before);
        }
        out.push_str("[REDACTED:");
        out.push_str(hit.kind);
        out.push(']');
        cursor = hit.byte_end;
    }
    if let Some(tail) = text.get(cursor..) {
        out.push_str(tail);
    }
    out
}

fn is_token_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-')
}

fn classify_secret_token(token: &str) -> Option<&'static str> {
    if token.starts_with("sk-ant-") && token.len() >= 24 {
        return Some("Anthropic API key");
    }
    if token.starts_with("sk-proj-") && token.len() >= 24 {
        return Some("OpenAI API key");
    }
    if token.starts_with("sk_live_") && token.len() >= 24 {
        return Some("Stripe live key");
    }
    if token.starts_with("sk-") && token.len() >= 32 {
        return Some("API secret key");
    }
    if token.starts_with("xai-") && token.len() >= 24 {
        return Some("xAI API key");
    }
    if (token.starts_with("ghp_") || token.starts_with("gho_") || token.starts_with("ghu_"))
        && token.len() >= 24
    {
        return Some("GitHub token");
    }
    if token.starts_with("github_pat_") && token.len() >= 30 {
        return Some("GitHub fine-grained token");
    }
    if token.starts_with("AKIA")
        && token.len() == 20
        && token
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
    {
        return Some("AWS access key");
    }
    if (token.starts_with("xoxb-") || token.starts_with("xoxp-")) && token.len() >= 24 {
        return Some("Slack token");
    }
    if token.starts_with("AIza") && token.len() >= 32 {
        return Some("Google API key");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_and_redacts_common_secret_patterns_without_leaking_in_debug() {
        let fake_key = "sk-proj-1234567890abcdef1234567890abcdef";
        let payload = format!("export OPENAI_API_KEY={fake_key}\n");
        let hits = scan_pasted_secrets(&payload);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].kind, "OpenAI API key");

        let pending = PendingSecretPaste::new(payload, false, hits);
        let debug_text = format!("{pending:?}");
        assert!(!debug_text.contains(fake_key), "{debug_text}");
        assert!(debug_text.contains("[REDACTED]"), "{debug_text}");
        assert_eq!(
            pending.redacted_text(),
            "export OPENAI_API_KEY=[REDACTED:OpenAI API key]\n"
        );
    }

    #[test]
    fn the_key_behind_a_private_key_without_an_end_is_redacted_too() {
        let header = "-----BEGIN PRIVATE KEY-----";
        let footer = "-----END PRIVATE KEY-----";
        let payload = format!("{header}\nFIRST\n{header}\nSECOND\n{footer}\nbye");
        let hits = scan_pasted_secrets(&payload);
        let redacted = redact_detected_secrets(&payload, &hits);
        assert_eq!(redacted, "[REDACTED:PEM private key]\nbye");
    }

    #[test]
    fn a_private_key_right_behind_another_secret_is_redacted_too() {
        let token = "sk-proj-1234567890abcdef1234567890abcdef";
        let key = "-----BEGIN PRIVATE KEY-----\nBODY\n-----END PRIVATE KEY-----";
        let payload = format!("{token}{key}\nbye");
        let redacted = redact_detected_secrets(&payload, &scan_pasted_secrets(&payload));
        assert_eq!(
            redacted,
            "[REDACTED:OpenAI API key][REDACTED:PEM private key]\nbye"
        );
    }

    #[test]
    fn ordinary_code_and_prose_trigger_no_false_positives() {
        let normal = "first line\nsecond line\nfn main() { println!(\"hello\"); }";
        assert_eq!(scan_pasted_secrets(normal), []);
    }
}
