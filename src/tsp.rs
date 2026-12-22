//! Tern Surface Protocol (TSP) APC framing codec, escape-injection sanitizer,
//! semantic surface regions, and credit-based flow control (RFC-0001 §4.4 Slot 6).
//!
//! Wire format over PTY APC strings:
//!
//! ```text
//! ESC _ tsp ; <verb> ; <json_body> ESC \
//! ```

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use thiserror::Error;

/// Protocol version spoken by this codec.
pub const TSP_VERSION: u32 = 1;

/// APC prefix introducing every TSP frame (`ESC _ tsp ;`).
pub const TSP_APC_PREFIX: &str = "\x1b_tsp;";

/// String Terminator (`ESC \`) closing every TSP frame.
pub const TSP_ST_SUFFIX: &str = "\x1b\\";

/// Default maximum APC JSON body size in bytes (64 KiB) before chunking/rejection.
pub const TSP_DEFAULT_APC_LIMIT: usize = 65_536;

/// Default initial frame credits in flight unless negotiated otherwise in `hello`.
pub const TSP_DEFAULT_CREDITS: usize = 2;

/// Default maximum bounded pending frame queue when credits are exhausted.
pub const TSP_DEFAULT_MAX_PENDING: usize = 64;

/// Errors returned by the Tern Surface Protocol codec and credit flow-control gate.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum TspError {
    #[error("missing TSP APC prefix (`ESC _ tsp ;`)")]
    MissingApcPrefix,

    #[error("missing TSP ST terminator (`ESC \\`)")]
    MissingStTerminator,

    #[error("malformed TSP frame: {0}")]
    MalformedFrame(String),

    #[error("unknown TSP verb `{0}`")]
    UnknownVerb(String),

    #[error("TSP payload size {size} bytes exceeds limit {limit} bytes")]
    PayloadTooLarge { size: usize, limit: usize },

    #[error("unsafe raw control or escape sequence detected inside TSP frame")]
    UnsafeControlSequence,

    #[error("invalid TSP JSON body: {0}")]
    Json(String),

    #[error("no TSP flow-control credits available")]
    NoCreditsAvailable,
}

/// Supported Tern Surface Protocol (TSP) frame verbs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TspVerb {
    Hello,
    Frame,
    Patch,
    Credits,
    Focus,
    Input,
    Close,
}

impl TspVerb {
    /// Canonical lowercase wire verb token used in `ESC _ tsp ; <verb> ; <body> ESC \`.
    pub const fn as_wire(self) -> &'static str {
        match self {
            Self::Hello => "hello",
            Self::Frame => "frame",
            Self::Patch => "patch",
            Self::Credits => "credits",
            Self::Focus => "focus",
            Self::Input => "input",
            Self::Close => "close",
        }
    }

    /// Parse a wire verb token (canonical names plus 1-letter TSP shorthand aliases).
    pub fn parse_wire(raw: &str) -> Result<Self, TspError> {
        match raw {
            "hello" | "q" | "r" => Ok(Self::Hello),
            "frame" | "f" => Ok(Self::Frame),
            "patch" | "p" => Ok(Self::Patch),
            "credits" | "c" => Ok(Self::Credits),
            "focus" => Ok(Self::Focus),
            "input" | "e" => Ok(Self::Input),
            "close" | "x" => Ok(Self::Close),
            other => Err(TspError::UnknownVerb(other.to_owned())),
        }
    }
}

/// The three semantic Tern surface regions (`Main`, `Dock`, `Layer`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceRegion {
    /// Primary scrollable transcript / document surface.
    Main,
    /// Persistent bottom status bar & composer dock.
    Dock,
    /// Modal / overlay layer (approval prompt, dialogs, toasts).
    Layer,
}

/// Decoded or outbound Tern Surface Protocol frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TspFrame {
    pub verb: TspVerb,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<SurfaceRegion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
    pub body: Value,
}

impl TspFrame {
    /// Construct a new TSP frame without explicit region or sequence number.
    pub fn new(verb: TspVerb, body: Value) -> Self {
        Self {
            verb,
            region: None,
            seq: None,
            body,
        }
    }

    /// Construct a region-targeted TSP frame (e.g. `Frame` or `Patch` targeting `Main`/`Dock`/`Layer`).
    pub fn for_region(verb: TspVerb, region: SurfaceRegion, body: Value) -> Self {
        Self {
            verb,
            region: Some(region),
            seq: None,
            body,
        }
    }

    /// Attach a monotonic flow-control sequence number.
    pub fn with_seq(mut self, seq: u64) -> Self {
        self.seq = Some(seq);
        self
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct WireFrameEnvelope {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    region: Option<SurfaceRegion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    seq: Option<u64>,
    payload: Value,
}

/// Strip ANSI escape sequences (CSI, OSC, APC, DCS, PM, SOS, 2-byte ESC),
/// Unicode bidirectional override/isolate/control codepoints, and unsafe C0/C1
/// control characters so untrusted tool/model/user text can NEVER inject terminal
/// control, APC breakout, or Trojan Source / approval-spoofing sequences.
///
/// Preserves printable UTF-8 text plus horizontal tab (`\t`) and newline (`\n`).
pub fn sanitize_terminal_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        match ch {
            // 7-bit ESC (`0x1b`)
            '\x1b' => {
                match chars.peek().copied() {
                    // CSI: ESC [ ... <final 0x40..=0x7e>
                    Some('[') => {
                        chars.next();
                        for scalar in chars.by_ref() {
                            if ('@'..='~').contains(&scalar) {
                                break;
                            }
                        }
                    }
                    // OSC: ESC ] ... (BEL | ESC \)
                    Some(']') => {
                        chars.next();
                        consume_string_sequence(&mut chars, true);
                    }
                    // APC (`_`), DCS (`P`), PM (`^`), SOS (`X`): terminated by ST (`ESC \`)
                    Some('_' | 'P' | '^' | 'X') => {
                        chars.next();
                        consume_string_sequence(&mut chars, false);
                    }
                    // Other 2-byte escape sequence (e.g. `ESC \`, `ESC c`, `ESC 7`)
                    Some(next) if (' '..='~').contains(&next) => {
                        chars.next();
                    }
                    _ => {}
                }
            }
            // C1 8-bit CSI (`0x9b`)
            '\u{009B}' => {
                for scalar in chars.by_ref() {
                    if ('@'..='~').contains(&scalar) {
                        break;
                    }
                }
            }
            // C1 8-bit OSC/APC/DCS/PM/SOS (`0x9d`, `0x9f`, `0x90`, `0x9e`, `0x98`)
            '\u{009D}' | '\u{009F}' | '\u{0090}' | '\u{009E}' | '\u{0098}' => {
                let allow_bel = ch == '\u{009D}';
                consume_string_sequence(&mut chars, allow_bel);
            }
            // Safe whitespace
            '\n' | '\t' => out.push(ch),
            // Drop Unicode bidirectional override/isolate/mark controls
            control if is_bidi_control(control) => {}
            // Drop remaining C0 controls (`0x00..=0x1f`), DEL (`0x7f`), and C1 controls (`0x80..=0x9f`)
            control if control.is_control() => {}
            // Safe Unicode scalar
            other => out.push(other),
        }
    }

    out
}

#[inline]
fn is_bidi_control(scalar: char) -> bool {
    matches!(
        scalar,
        '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{061C}'
    )
}

fn consume_string_sequence<I: Iterator<Item = char>>(
    chars: &mut std::iter::Peekable<I>,
    allow_bel: bool,
) {
    while let Some(scalar) = chars.next() {
        if allow_bel && scalar == '\x07' {
            break;
        }
        if scalar == '\u{009C}' {
            // C1 String Terminator
            break;
        }
        if scalar == '\x1b' && chars.peek() == Some(&'\\') {
            chars.next();
            break;
        }
    }
}

/// Sanitize the text of an approval request without hiding any printable part of it.
///
/// [`sanitize_terminal_text`] drops the payload of a control sequence, and an unterminated
/// sequence runs to the end of the text, so a command could hide its own tail. Removing the
/// control characters first leaves that payload as harmless plain text.
pub(crate) fn sanitize_approval_text(input: &str) -> String {
    let printable: String = input
        .chars()
        .filter(|&scalar| !scalar.is_control() || matches!(scalar, '\n' | '\t'))
        .collect();
    sanitize_terminal_text(&printable)
}

/// Recursively sanitize every string value and object key in a JSON value with
/// [`sanitize_terminal_text`].
pub fn sanitize_json_value(value: &Value) -> Value {
    match value {
        Value::Null | Value::Bool(_) | Value::Number(_) => value.clone(),
        Value::String(text) => Value::String(sanitize_terminal_text(text)),
        Value::Array(arr) => Value::Array(arr.iter().map(sanitize_json_value).collect()),
        Value::Object(map) => {
            let mut clean = Map::with_capacity(map.len());
            for (key, entry) in map {
                clean.insert(sanitize_terminal_text(key), sanitize_json_value(entry));
            }
            Value::Object(clean)
        }
    }
}

fn contains_unsafe_raw_control(text: &str) -> bool {
    text.chars().any(|scalar| {
        matches!(scalar, '\x1b' | '\x07' | '\x00' | '\x7f')
            || ('\u{0080}'..='\u{009F}').contains(&scalar)
            || (scalar.is_control() && scalar != '\n' && scalar != '\t' && scalar != '\r')
    })
}

/// Stateless Tern Surface Protocol (TSP) APC framing codec namespace.
#[derive(Debug, Clone, Copy, Default)]
pub struct TspCodec;

impl TspCodec {
    /// Encode a [`TspFrame`] into a sanitized PTY APC string using [`TSP_DEFAULT_APC_LIMIT`].
    pub fn encode(frame: &TspFrame) -> Result<String, TspError> {
        encode_tsp_frame(frame)
    }

    /// Decode a single PTY APC TSP string using [`TSP_DEFAULT_APC_LIMIT`].
    pub fn decode(raw: &str) -> Result<TspFrame, TspError> {
        decode_tsp_frame(raw)
    }
}

/// Encode a [`TspFrame`] into a sanitized PTY APC frame using [`TSP_DEFAULT_APC_LIMIT`].
pub fn encode_tsp_frame(frame: &TspFrame) -> Result<String, TspError> {
    encode_tsp_frame_with_limit(frame, TSP_DEFAULT_APC_LIMIT)
}

/// Encode a [`TspFrame`] into `\x1b_tsp;<verb>;<json_body>\x1b\\`, enforcing `max_body_bytes`
/// and stripping all unsafe terminal control/escape sequences from JSON content.
pub fn encode_tsp_frame_with_limit(
    frame: &TspFrame,
    max_body_bytes: usize,
) -> Result<String, TspError> {
    let sanitized_payload = sanitize_json_value(&frame.body);
    let envelope = WireFrameEnvelope {
        region: frame.region,
        seq: frame.seq,
        payload: sanitized_payload,
    };
    let json_body =
        serde_json::to_string(&envelope).map_err(|error| TspError::Json(error.to_string()))?;

    if json_body.len() > max_body_bytes {
        return Err(TspError::PayloadTooLarge {
            size: json_body.len(),
            limit: max_body_bytes,
        });
    }
    if contains_unsafe_raw_control(&json_body) {
        return Err(TspError::UnsafeControlSequence);
    }

    let verb = frame.verb.as_wire();
    let mut encoded = String::with_capacity(
        TSP_APC_PREFIX.len() + verb.len() + 1 + json_body.len() + TSP_ST_SUFFIX.len(),
    );
    encoded.push_str(TSP_APC_PREFIX);
    encoded.push_str(verb);
    encoded.push(';');
    encoded.push_str(&json_body);
    encoded.push_str(TSP_ST_SUFFIX);
    Ok(encoded)
}

/// Decode a single PTY APC TSP frame using [`TSP_DEFAULT_APC_LIMIT`].
pub fn decode_tsp_frame(raw: &str) -> Result<TspFrame, TspError> {
    decode_tsp_frame_with_limit(raw, TSP_DEFAULT_APC_LIMIT)
}

/// Decode a single PTY APC TSP frame `\x1b_tsp;<verb>;<json_body>\x1b\\`.
///
/// Rejects:
/// - Missing APC prefix or ST terminator
/// - Embedded raw ESC/BEL/NUL/C1 control sequences (preventing split-APC injection)
/// - Unknown verbs or oversized payloads
/// - And sanitizes decoded string fields to neutralize JSON `\u001b` escape smuggling.
pub fn decode_tsp_frame_with_limit(raw: &str, max_body_bytes: usize) -> Result<TspFrame, TspError> {
    let without_prefix = raw
        .strip_prefix(TSP_APC_PREFIX)
        .ok_or(TspError::MissingApcPrefix)?;
    let inner = without_prefix
        .strip_suffix(TSP_ST_SUFFIX)
        .ok_or(TspError::MissingStTerminator)?;

    if contains_unsafe_raw_control(inner) {
        return Err(TspError::UnsafeControlSequence);
    }

    let (verb_raw, json_raw) = inner.split_once(';').ok_or_else(|| {
        TspError::MalformedFrame("missing `;` separator between verb and body".to_owned())
    })?;

    let verb = TspVerb::parse_wire(verb_raw)?;
    if json_raw.len() > max_body_bytes {
        return Err(TspError::PayloadTooLarge {
            size: json_raw.len(),
            limit: max_body_bytes,
        });
    }

    let raw_val: Value =
        serde_json::from_str(json_raw).map_err(|error| TspError::Json(error.to_string()))?;
    let clean_val = sanitize_json_value(&raw_val);

    if let Some(obj) = clean_val.as_object() {
        if obj.contains_key("payload")
            && obj
                .keys()
                .all(|key| matches!(key.as_str(), "region" | "seq" | "payload"))
        {
            let env: WireFrameEnvelope = serde_json::from_value(clean_val)
                .map_err(|error| TspError::Json(error.to_string()))?;
            return Ok(TspFrame {
                verb,
                region: env.region,
                seq: env.seq,
                body: env.payload,
            });
        }
    }

    let region = clean_val
        .get("region")
        .and_then(|field| serde_json::from_value::<SurfaceRegion>(field.clone()).ok());
    let seq = clean_val.get("seq").and_then(Value::as_u64);
    Ok(TspFrame {
        verb,
        region,
        seq,
        body: clean_val,
    })
}

/// Incremental streaming decoder that extracts complete APC-framed TSP messages from a PTY byte stream.
#[derive(Debug, Clone)]
pub struct TspFrameDecoder {
    buffer: String,
    max_body_bytes: usize,
    max_buffer_bytes: usize,
}

impl Default for TspFrameDecoder {
    fn default() -> Self {
        Self::new(TSP_DEFAULT_APC_LIMIT)
    }
}

impl TspFrameDecoder {
    /// Create a streaming decoder enforcing `max_body_bytes` per frame.
    pub fn new(max_body_bytes: usize) -> Self {
        Self {
            buffer: String::new(),
            max_body_bytes,
            max_buffer_bytes: max_body_bytes.saturating_add(64),
        }
    }

    /// Override the maximum internal buffer capacity (at least `max_body_bytes + 64`).
    pub fn with_max_buffer_bytes(mut self, max_buffer_bytes: usize) -> Self {
        self.max_buffer_bytes = max_buffer_bytes.max(self.max_body_bytes.saturating_add(64));
        self
    }

    /// Maximum buffered bytes accepted before failing closed.
    pub fn max_buffer_bytes(&self) -> usize {
        self.max_buffer_bytes
    }

    /// Current buffered bytes retained across partial chunks.
    pub fn buffered_len(&self) -> usize {
        self.buffer.len()
    }

    /// Push incoming UTF-8 stream text and extract all complete TSP frames.
    #[expect(
        clippy::string_slice,
        reason = "every bound is the length of an ASCII delimiter the buffer starts with, or comes from find on the same string, so it is a char boundary"
    )]
    pub fn push(&mut self, chunk: &str) -> Result<Vec<TspFrame>, TspError> {
        let projected_len = self.buffer.len().saturating_add(chunk.len());
        if projected_len > self.max_buffer_bytes {
            self.buffer.clear();
            return Err(TspError::PayloadTooLarge {
                size: projected_len,
                limit: self.max_buffer_bytes,
            });
        }
        self.buffer.push_str(chunk);
        let mut frames = Vec::new();

        loop {
            let Some(start) = self.buffer.find(TSP_APC_PREFIX) else {
                // Keep a tiny suffix in case `ESC _ tsp ;` is split across chunk boundaries.
                let keep = TSP_APC_PREFIX.len().saturating_sub(1);
                if self.buffer.len() > keep {
                    let drain_to = self.buffer.len() - keep;
                    // Align to UTF-8 char boundary.
                    let mut idx = drain_to;
                    while idx < self.buffer.len() && !self.buffer.is_char_boundary(idx) {
                        idx += 1;
                    }
                    self.buffer.drain(..idx);
                }
                break;
            };

            if start > 0 {
                self.buffer.drain(..start);
            }

            let search_from = TSP_APC_PREFIX.len();
            let Some(rel_end) = self.buffer[search_from..].find(TSP_ST_SUFFIX) else {
                // If another `TSP_APC_PREFIX` arrived after a stray unclosed prefix,
                // resync immediately to the latest prefix so stray bytes do not consume budget.
                if let Some(nested_rel) = self.buffer[search_from..].rfind(TSP_APC_PREFIX) {
                    let resync_start = search_from + nested_rel;
                    self.buffer.drain(..resync_start);
                }
                break;
            };

            let st_pos = search_from + rel_end;
            let end = st_pos + TSP_ST_SUFFIX.len();
            // If a stray unclosed `TSP_APC_PREFIX` precedes a valid frame before `ST`,
            // resync to the last `TSP_APC_PREFIX` before `end` so valid frames are not lost.
            if let Some(nested_rel) = self.buffer[search_from..st_pos].rfind(TSP_APC_PREFIX) {
                let resync_start = search_from + nested_rel;
                self.buffer.drain(..resync_start);
                continue;
            }

            let raw_frame = self.buffer[..end].to_owned();
            self.buffer.drain(..end);
            frames.push(decode_tsp_frame_with_limit(
                &raw_frame,
                self.max_body_bytes,
            )?);
        }

        Ok(frames)
    }
}

/// Credit-based flow-control gate preventing unbounded frame flooding to a Tern GUI.
///
/// Tracks in-flight frames against a bounded credit window (`max_credits`) and buffers
/// excess frames in a bounded queue (coalescing/evicting oldest pending frames when full).
#[derive(Debug, Clone)]
pub struct CreditGate {
    max_credits: usize,
    available: usize,
    in_flight: usize,
    next_seq: u64,
    last_acked_seq: u64,
    pending: VecDeque<TspFrame>,
    max_pending: usize,
    dropped_frames: u64,
}

impl Default for CreditGate {
    fn default() -> Self {
        Self::new(TSP_DEFAULT_CREDITS)
    }
}

impl CreditGate {
    /// Construct a new credit gate with `max_credits` initial available credits (minimum 1).
    pub fn new(max_credits: usize) -> Self {
        let cap = max_credits.max(1);
        Self {
            max_credits: cap,
            available: cap,
            in_flight: 0,
            next_seq: 1,
            last_acked_seq: 0,
            pending: VecDeque::new(),
            max_pending: TSP_DEFAULT_MAX_PENDING,
            dropped_frames: 0,
        }
    }

    /// Override the bounded pending queue capacity (minimum 1).
    pub fn with_max_pending(mut self, max_pending: usize) -> Self {
        self.max_pending = max_pending.max(1);
        self
    }

    /// Number of credits currently available to send immediately.
    pub fn available_credits(&self) -> usize {
        self.available
    }

    /// Maximum credit window size.
    pub fn max_credits(&self) -> usize {
        self.max_credits
    }

    /// Number of unacknowledged frames currently in flight.
    pub fn in_flight(&self) -> usize {
        self.in_flight
    }

    /// Number of queued frames waiting for credits.
    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }

    /// Count of coalesced/evicted frames due to pending queue saturation.
    pub fn dropped_frames(&self) -> u64 {
        self.dropped_frames
    }

    /// Last acknowledged frame sequence number.
    pub fn last_acked_seq(&self) -> u64 {
        self.last_acked_seq
    }

    /// Attempt to acquire a single credit immediately, returning the assigned sequence number.
    /// Returns [`TspError::NoCreditsAvailable`] when the credit window is exhausted.
    pub fn try_acquire(&mut self) -> Result<u64, TspError> {
        if self.available == 0 {
            return Err(TspError::NoCreditsAvailable);
        }
        let seq = self.next_seq;
        self.next_seq = self
            .next_seq
            .checked_add(1)
            .ok_or_else(|| TspError::MalformedFrame("TSP sequence counter overflow".to_owned()))?;
        self.available -= 1;
        self.in_flight += 1;
        Ok(seq)
    }

    /// Try to emit a frame immediately; fails with [`TspError::NoCreditsAvailable`] if gated.
    pub fn try_emit(&mut self, frame: TspFrame) -> Result<TspFrame, TspError> {
        let seq = self.try_acquire()?;
        Ok(frame.with_seq(seq))
    }

    /// Submit a frame through the gate:
    /// - Returns `Some(stamped_frame)` immediately if a credit is available and no older frames wait.
    /// - Otherwise buffers the frame in the bounded pending queue (evicting the oldest pending
    ///   frame on saturation so memory cannot grow unboundedly) and returns `None`.
    #[expect(
        clippy::unreachable,
        reason = "a credit is available, so try_emit fails only after u64::MAX sequence numbers"
    )]
    pub fn submit(&mut self, frame: TspFrame) -> Option<TspFrame> {
        if self.pending.is_empty() && self.available > 0 {
            if let Ok(stamped) = self.try_emit(frame) {
                return Some(stamped);
            }
            unreachable!("available > 0 guarantees credit acquisition unless u64::MAX");
        }
        if self.pending.len() >= self.max_pending {
            self.pending.pop_front();
            self.dropped_frames = self.dropped_frames.saturating_add(1);
        }
        self.pending.push_back(frame);
        None
    }

    /// Process a terminal `ack` event for `ack_seq`, replenishing credits and draining sendable frames.
    pub fn on_ack(&mut self, ack_seq: u64) -> Vec<TspFrame> {
        if ack_seq > self.last_acked_seq {
            let released = usize::try_from(ack_seq - self.last_acked_seq)
                .map_or(self.in_flight, |newly_acked| {
                    newly_acked.min(self.in_flight)
                });
            self.last_acked_seq = ack_seq;
            self.in_flight = self.in_flight.saturating_sub(released);
            self.available = (self.available + released).min(self.max_credits);
        }
        self.drain_sendable()
    }

    /// Process an explicit `credits` grant from the terminal, replenishing credits up to `max_credits`
    /// and releasing queued frames.
    pub fn on_credits_granted(&mut self, grant: usize) -> Vec<TspFrame> {
        let released = grant.min(self.in_flight);
        self.in_flight = self.in_flight.saturating_sub(released);
        self.available = self.available.saturating_add(grant).min(self.max_credits);
        self.drain_sendable()
    }

    /// Drain as many queued pending frames as current credits permit.
    pub fn drain_sendable(&mut self) -> Vec<TspFrame> {
        let mut ready = Vec::new();
        while self.available > 0 && !self.pending.is_empty() {
            let Ok(seq) = self.try_acquire() else {
                break;
            };
            if let Some(frame) = self.pending.pop_front() {
                ready.push(frame.with_seq(seq));
            }
        }
        ready
    }
}
