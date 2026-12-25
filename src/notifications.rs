//! Sanitized terminal notification emitter supporting OSC-9, Kitty OSC-99 (simple & rich),
//! BEL, and tmux DCS passthrough (`R16` escape-injection safe).

use std::io::{self, Write};

use crate::{
    terminal_caps::{MultiplexerKind, NotifyProtocol, TerminalCapabilities},
    tsp::sanitize_single_line,
};

/// Maximum UTF-8 bytes allowed in a notification title or body (`CS-37`).
pub const MAX_NOTIFICATION_TEXT_BYTES: usize = 1_024;

/// Maximum characters retained for an OSC-99 notification ID (`CS-37`).
pub const MAX_OSC99_ID_LEN: usize = 64;

/// Notification urgency level mapped to Kitty OSC-99 `u=` parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum NotificationUrgency {
    Low,
    #[default]
    Normal,
    Critical,
}

impl NotificationUrgency {
    const fn osc99_code(self) -> &'static str {
        match self {
            Self::Low => "0",
            Self::Normal => "1",
            Self::Critical => "2",
        }
    }
}

/// Structured terminal notification payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalNotification {
    pub title: String,
    pub body: Option<String>,
    pub id: Option<String>,
    pub urgency: NotificationUrgency,
    pub expires_ms: Option<u32>,
}

impl TerminalNotification {
    /// Construct a notification with a title and optional body.
    pub fn new(title: impl Into<String>, body: Option<String>) -> Self {
        Self {
            title: title.into(),
            body,
            id: None,
            urgency: NotificationUrgency::Normal,
            expires_ms: None,
        }
    }

    pub fn with_id(mut self, id: impl Into<String>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub const fn with_urgency(mut self, urgency: NotificationUrgency) -> Self {
        self.urgency = urgency;
        self
    }

    pub const fn with_expires_ms(mut self, expires_ms: u32) -> Self {
        self.expires_ms = Some(expires_ms);
        self
    }
}

/// Whether notifications are disabled by `OMS_NOTIFICATIONS` or `PI_NOTIFICATIONS`.
pub fn is_notification_suppressed(env_value: Option<&str>) -> bool {
    let Some(raw) = env_value else {
        return false;
    };
    matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "off" | "0" | "false" | "no"
    )
}

/// Sanitize arbitrary notification text strictly removing all ESC, BEL, C0/C1 control codes,
/// Unicode Bidi controls, and OSC terminators (`;` preserved only in payload, never metadata).
pub fn sanitize_notification_text(raw: &str) -> String {
    let cleaned = sanitize_single_line(raw);
    let filtered: String = cleaned
        .chars()
        .filter(|&ch| !ch.is_control() && ch != '\x1b' && ch != '\x07')
        .collect();
    truncate_utf8(filtered.trim(), MAX_NOTIFICATION_TEXT_BYTES)
}

/// Sanitize an OSC-99 notification identifier to `[A-Za-z0-9_+.-]`, returning `None` if empty.
pub fn sanitize_osc99_id(raw: &str) -> Option<String> {
    let safe: String = raw
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '+' | '-' | '.'))
        .take(MAX_OSC99_ID_LEN)
        .collect();
    (!safe.is_empty() && safe != "0").then_some(safe)
}

/// Encode `notification` into an escape-sanitized terminal sequence for `protocol`.
///
/// Guarantees that no untrusted input can terminate an OSC sequence early or inject
/// additional terminal escape sequences (`R16`).
pub fn format_terminal_notification(
    notification: &TerminalNotification,
    protocol: NotifyProtocol,
    rich_osc99: bool,
) -> Option<String> {
    match protocol {
        NotifyProtocol::None => None,
        NotifyProtocol::Bell => Some("\x07".to_owned()),
        NotifyProtocol::Osc9 => {
            let line = collapsed_line(notification);
            Some(format!("\x1b]9;{line}\x1b\\"))
        }
        NotifyProtocol::Osc99 => {
            if !rich_osc99 {
                let line = collapsed_line(notification);
                return Some(format!("\x1b]99;;{line}\x1b\\"));
            }
            let title = sanitize_notification_text(&notification.title);
            let body = notification
                .body
                .as_deref()
                .map(sanitize_notification_text)
                .filter(|text| !text.is_empty());
            let id = notification
                .id
                .as_deref()
                .and_then(sanitize_osc99_id)
                .unwrap_or_else(|| "oms-notify".to_owned());

            let mut meta = vec![
                format!("i={id}"),
                format!("u={}", notification.urgency.osc99_code()),
            ];
            if let Some(expires) = notification.expires_ms {
                meta.push(format!("w={expires}"));
            }

            if let Some(body_text) = body {
                meta.push("d=0".to_owned());
                let head = format!("\x1b]99;{};{title}\x1b\\", meta.join(":"));
                let tail = format!("\x1b]99;i={id}:p=body;{body_text}\x1b\\");
                Some(format!("{head}{tail}"))
            } else {
                Some(format!("\x1b]99;{};{title}\x1b\\", meta.join(":")))
            }
        }
    }
}

/// Wrap an escape sequence in tmux DCS passthrough (`ESC P tmux; ... ESC \`), doubling inner ESCs.
pub fn wrap_tmux_passthrough(sequence: &str) -> String {
    let doubled = sequence.replace('\x1b', "\x1b\x1b");
    format!("\x1bPtmux;{doubled}\x1b\\")
}

/// Format and write a terminal notification to `writer`, respecting capability protocol and tmux
/// passthrough. Returns `Ok(true)` if bytes were written.
pub fn emit_terminal_notification<W: Write>(
    writer: &mut W,
    notification: &TerminalNotification,
    caps: &TerminalCapabilities,
    suppressed: bool,
) -> io::Result<bool> {
    if suppressed {
        return Ok(false);
    }
    let Some(mut seq) =
        format_terminal_notification(notification, caps.notify_protocol, caps.rich_osc99)
    else {
        return Ok(false);
    };
    if caps.multiplexer == MultiplexerKind::Tmux && caps.notify_protocol != NotifyProtocol::Bell {
        seq = wrap_tmux_passthrough(&seq);
    }
    writer.write_all(seq.as_bytes())?;
    writer.flush()?;
    Ok(true)
}

fn collapsed_line(notification: &TerminalNotification) -> String {
    let title = sanitize_notification_text(&notification.title);
    let body = notification
        .body
        .as_deref()
        .map(sanitize_notification_text)
        .filter(|text| !text.is_empty());
    match (title.is_empty(), body) {
        (false, Some(body_text)) => truncate_utf8(
            &format!("{title}: {body_text}"),
            MAX_NOTIFICATION_TEXT_BYTES,
        ),
        (false, None) => title,
        (true, Some(body_text)) => body_text,
        (true, None) => String::new(),
    }
}

fn truncate_utf8(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text.get(..end).unwrap_or("").to_owned()
}
