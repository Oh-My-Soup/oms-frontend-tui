//! Live Tern Surface Protocol (TSP) backend coordinating APC framing, credits, incremental
//! patch reconciliation, chunked SHA-256 blob transfers, and strict `R16` approval isolation.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde_json::{Value, json};

use super::{
    TspBlobChunk, TspBlobTransfer, TspHelloCapabilities, TspHelloHandshake, TspLiveError,
    TspLiveLimits, TspNode, TspPatchBatch, TspPatchReconciler,
};
use crate::{
    approval::{ApprovalChannelError, UntrustedFrontendUiHandle, UntrustedUiEvent},
    tsp::{
        CreditGate, SurfaceRegion, TSP_APC_PREFIX, TSP_ST_SUFFIX, TspError, TspFrame, TspVerb,
        decode_tsp_frame_with_limit, encode_tsp_frame_with_limit, sanitize_single_line,
        sanitize_terminal_text,
    },
};

/// Maximum APC chunks tolerated per oversized single frame (`CS-37`).
const MAX_APC_CHUNKS_PER_FRAME: usize = 256;

/// Maximum concurrent partial chunked APC messages held in memory (`CS-37`).
const MAX_IN_FLIGHT_APC_MESSAGES: usize = 8;

/// Maximum frames released by flow-control acks/credits buffered pending `drain_ready_apc` (`CS-37`).
const MAX_READY_TO_SEND_FRAMES: usize = 128;

/// Safe, non-security inbound events emitted by [`TspLiveBackend`].
///
/// **Security Invariant (`R16`)**: None of these variants can represent, synthesize, or resolve
/// a [`crate::approval::TrustedKeyDecision`] or [`crate::approval::TrustedTuiApprovalChannel`]
/// approval.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TspLiveInputEvent {
    HelloConfirmed(TspHelloCapabilities),
    Ack {
        seq: u64,
    },
    CreditsGranted {
        grant: usize,
    },
    Resize {
        cols: u16,
        dark: Option<bool>,
        reduce_motion: Option<bool>,
    },
    Focus {
        node_id: String,
    },
    UiAction {
        node_id: String,
        action: String,
        value: Option<String>,
    },
    TextEdit {
        node_id: String,
        text: String,
    },
    BlobReceived {
        blob_id: String,
        byte_len: usize,
    },
    Close,
}

#[derive(Debug, Clone)]
struct PendingApcChunks {
    verb: TspVerb,
    body: String,
    chunk_count: usize,
}

#[derive(Debug, Clone)]
struct LiveApcStreamDecoder {
    buffer: String,
    max_apc_body_bytes: usize,
    max_frame_bytes: usize,
    pending_chunks: BTreeMap<String, PendingApcChunks>,
}

impl LiveApcStreamDecoder {
    fn new(max_apc_body_bytes: usize, max_frame_bytes: usize) -> Self {
        Self {
            buffer: String::new(),
            max_apc_body_bytes,
            max_frame_bytes,
            pending_chunks: BTreeMap::new(),
        }
    }

    fn push(&mut self, chunk: &str) -> Result<Vec<TspFrame>, TspLiveError> {
        let max_buffer = self.max_apc_body_bytes.saturating_add(128);
        let projected = self.buffer.len().saturating_add(chunk.len());
        if projected > max_buffer {
            self.buffer.clear();
            return Err(TspLiveError::FrameLimitExceeded {
                size: projected,
                limit: max_buffer,
            });
        }
        self.buffer.push_str(chunk);

        let mut frames = Vec::new();
        loop {
            let Some(start) = self.buffer.find(TSP_APC_PREFIX) else {
                let keep = TSP_APC_PREFIX.len().saturating_sub(1);
                if self.buffer.len() > keep {
                    let mut drain_to = self.buffer.len().saturating_sub(keep);
                    while drain_to < self.buffer.len() && !self.buffer.is_char_boundary(drain_to) {
                        drain_to = drain_to.saturating_add(1);
                    }
                    self.buffer.drain(..drain_to);
                }
                break;
            };
            if start > 0 {
                self.buffer.drain(..start);
            }

            let search_from = TSP_APC_PREFIX.len();
            let Some(after_prefix) = self.buffer.get(search_from..) else {
                break;
            };
            let Some(rel_end) = after_prefix.find(TSP_ST_SUFFIX) else {
                if let Some(nested_rel) = after_prefix.rfind(TSP_APC_PREFIX) {
                    self.buffer.drain(..search_from.saturating_add(nested_rel));
                }
                break;
            };

            let st_pos = search_from.saturating_add(rel_end);
            if let Some(prefix_window) = self.buffer.get(search_from..st_pos) {
                if let Some(nested_rel) = prefix_window.rfind(TSP_APC_PREFIX) {
                    self.buffer.drain(..search_from.saturating_add(nested_rel));
                    continue;
                }
            }

            let end = st_pos.saturating_add(TSP_ST_SUFFIX.len());
            let raw_frame = self.buffer.get(..end).unwrap_or("").to_owned();
            self.buffer.drain(..end);

            if let Some(frame) = self.decode_or_reassemble(&raw_frame)? {
                frames.push(frame);
            }
        }
        Ok(frames)
    }

    fn decode_or_reassemble(&mut self, raw_frame: &str) -> Result<Option<TspFrame>, TspLiveError> {
        let Some(inner) = raw_frame
            .strip_prefix(TSP_APC_PREFIX)
            .and_then(|rest| rest.strip_suffix(TSP_ST_SUFFIX))
        else {
            return Err(TspLiveError::Codec(TspError::MissingApcPrefix));
        };
        let Some((verb_raw, rest_after_verb)) = inner.split_once(';') else {
            return Err(TspLiveError::Codec(TspError::MalformedFrame(
                "missing `;` separator between verb and body".to_owned(),
            )));
        };
        let parsed_verb = TspVerb::parse_wire(verb_raw)?;

        let (chunk_id, has_more, payload) = parse_chunk_headers(rest_after_verb);
        let Some(group_id) = chunk_id else {
            let frame = decode_tsp_frame_with_limit(raw_frame, self.max_apc_body_bytes)?;
            return Ok(Some(frame));
        };

        if payload.len() > self.max_apc_body_bytes {
            self.pending_chunks.remove(group_id);
            return Err(TspLiveError::FrameLimitExceeded {
                size: payload.len(),
                limit: self.max_apc_body_bytes,
            });
        }

        if let Some(expected_verb) = self.pending_chunks.get(group_id).map(|entry| entry.verb) {
            if expected_verb != parsed_verb {
                self.pending_chunks.remove(group_id);
                return Err(TspLiveError::Codec(TspError::MalformedFrame(format!(
                    "chunked APC verb mismatch for group `{group_id}` (expected `{}`, got `{}`)",
                    expected_verb.as_wire(),
                    parsed_verb.as_wire(),
                ))));
            }
        } else {
            if self.pending_chunks.len() >= MAX_IN_FLIGHT_APC_MESSAGES {
                return Err(TspLiveError::FrameLimitExceeded {
                    size: self.pending_chunks.len().saturating_add(1),
                    limit: MAX_IN_FLIGHT_APC_MESSAGES,
                });
            }
            self.pending_chunks.insert(
                group_id.to_owned(),
                PendingApcChunks {
                    verb: parsed_verb,
                    body: String::new(),
                    chunk_count: 0,
                },
            );
        }

        let Some(entry) = self.pending_chunks.get_mut(group_id) else {
            return Ok(None);
        };
        let next_chunks = entry.chunk_count.saturating_add(1);
        let projected_len = entry.body.len().checked_add(payload.len()).ok_or(
            TspLiveError::FrameLimitExceeded {
                size: usize::MAX,
                limit: self.max_frame_bytes,
            },
        )?;
        if next_chunks > MAX_APC_CHUNKS_PER_FRAME || projected_len > self.max_frame_bytes {
            self.pending_chunks.remove(group_id);
            return Err(TspLiveError::FrameLimitExceeded {
                size: projected_len,
                limit: self.max_frame_bytes,
            });
        }

        entry.body.push_str(payload);
        entry.chunk_count = next_chunks;

        if has_more {
            return Ok(None);
        }

        let Some(done) = self.pending_chunks.remove(group_id) else {
            return Ok(None);
        };
        let combined = format!(
            "{TSP_APC_PREFIX}{};{}{TSP_ST_SUFFIX}",
            done.verb.as_wire(),
            done.body
        );
        let frame = decode_tsp_frame_with_limit(&combined, self.max_frame_bytes)?;
        Ok(Some(frame))
    }
}

fn parse_chunk_headers(mut rest: &str) -> (Option<&str>, bool, &str) {
    let mut chunk_id: Option<&str> = None;
    let mut has_more = false;
    loop {
        if let Some(after_c) = rest.strip_prefix("c=") {
            if let Some((id_val, tail)) = after_c.split_once(';') {
                if !id_val.is_empty()
                    && id_val.len() <= 32
                    && id_val
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
                {
                    chunk_id = Some(id_val);
                    rest = tail;
                    continue;
                }
            }
        }
        if let Some(after_m) = rest.strip_prefix("m=1;") {
            has_more = true;
            rest = after_m;
            continue;
        }
        if let Some(after_m) = rest.strip_prefix("m=0;") {
            has_more = false;
            rest = after_m;
            continue;
        }
        break;
    }
    (chunk_id, has_more, rest)
}

/// Live Tern Surface Protocol (TSP) backend engine.
///
/// **Security Invariant (`R16`)**:
/// - By construction, `TspLiveBackend` holds NO handle to [`crate::approval::TrustedApprovalDriver`]
///   or [`crate::approval::TrustedTuiApprovalChannel`].
/// - Any inbound TSP frame attempting to synthesize, forge, or trigger an approval decision is
///   rejected immediately with [`TspLiveError::ApprovalInjectionRejected`].
#[derive(Debug, Clone)]
pub struct TspLiveBackend {
    surface_id: String,
    limits: TspLiveLimits,
    handshake: TspHelloHandshake,
    reconciler: TspPatchReconciler,
    blobs: TspBlobTransfer,
    uploaded_blobs: BTreeSet<String>,
    credit_gate: CreditGate,
    ready_to_send: VecDeque<TspFrame>,
    decoder: LiveApcStreamDecoder,
    untrusted_ui: Option<UntrustedFrontendUiHandle>,
    next_chunk_group: u64,
    closed: bool,
}

impl TspLiveBackend {
    /// Construct a new live TSP backend for `surface_id` with bounded `limits`.
    pub fn new(surface_id: &str, limits: TspLiveLimits) -> Self {
        let sanitized_limits = limits.sanitized();
        let clean_surface = sanitize_single_line(surface_id);
        let surface_id = if clean_surface.is_empty() {
            "surface-1".to_owned()
        } else {
            clean_surface
        };
        let handshake = TspHelloHandshake::new(
            "oms",
            None,
            vec![
                "edit".to_owned(),
                "undo".to_owned(),
                "send".to_owned(),
                "blobs".to_owned(),
            ],
            sanitized_limits,
        );
        let credits = handshake.effective_credits();
        let apc_limit = sanitized_limits.max_apc_body_bytes;
        let frame_limit = sanitized_limits.max_frame_bytes;
        Self {
            surface_id,
            limits: sanitized_limits,
            handshake,
            reconciler: TspPatchReconciler::new(sanitized_limits),
            blobs: TspBlobTransfer::new(sanitized_limits),
            uploaded_blobs: BTreeSet::new(),
            credit_gate: CreditGate::new(credits),
            ready_to_send: VecDeque::new(),
            decoder: LiveApcStreamDecoder::new(apc_limit, frame_limit),
            untrusted_ui: None,
            next_chunk_group: 1,
            closed: false,
        }
    }

    /// Attach an unprivileged [`UntrustedFrontendUiHandle`] for non-security host UI notifications.
    ///
    /// This handle cannot access or answer [`crate::approval::TrustedTuiApprovalChannel`] (`R16`).
    pub fn with_untrusted_ui_handle(mut self, handle: UntrustedFrontendUiHandle) -> Self {
        self.untrusted_ui = Some(handle);
        self
    }

    /// Sanitized surface identifier.
    pub fn surface_id(&self) -> &str {
        &self.surface_id
    }

    /// Active safety limits enforced by this backend.
    pub const fn limits(&self) -> TspLiveLimits {
        self.limits
    }

    /// Whether the backend surface has been closed.
    pub const fn is_closed(&self) -> bool {
        self.closed
    }

    /// Access the `hello` handshake state machine.
    pub const fn handshake(&self) -> &TspHelloHandshake {
        &self.handshake
    }

    /// Mutably access the `hello` handshake state machine.
    pub const fn handshake_mut(&mut self) -> &mut TspHelloHandshake {
        &mut self.handshake
    }

    /// Access the incremental tree patch reconciler.
    pub const fn reconciler(&self) -> &TspPatchReconciler {
        &self.reconciler
    }

    /// Access the SHA-256 blob transfer registry.
    pub const fn blobs(&self) -> &TspBlobTransfer {
        &self.blobs
    }

    /// Mutably access the SHA-256 blob transfer registry.
    pub const fn blobs_mut(&mut self) -> &mut TspBlobTransfer {
        &mut self.blobs
    }

    /// Access the flow-control credit gate.
    pub const fn credit_gate(&self) -> &CreditGate {
        &self.credit_gate
    }

    /// Emit the initial `hello` APC query frame.
    pub fn start_handshake(&mut self) -> Result<String, TspLiveError> {
        if self.closed {
            return Err(TspLiveError::SurfaceClosed);
        }
        self.handshake.encode_query_apc()
    }

    /// Reconcile `roots` for `region` and emit APC-encoded frames (uploading any referenced local
    /// blobs that have not yet been sent, followed by the incremental patch frame) subject to
    /// credit flow control and hard byte limits (`CS-37`).
    ///
    /// Atomic against frame byte limit errors: if the serialized patch exceeds `max_frame_bytes`,
    /// the reconciler's committed snapshot for `region` is left unchanged.
    pub fn commit_region(
        &mut self,
        region: SurfaceRegion,
        roots: &[TspNode],
    ) -> Result<Vec<String>, TspLiveError> {
        if self.closed {
            return Err(TspLiveError::SurfaceClosed);
        }
        let (batch, maybe_patch_frame) =
            self.reconciler
                .reconcile_to_frame(&self.surface_id, region, roots)?;
        let Some(patch_frame) = maybe_patch_frame else {
            return Ok(Vec::new());
        };
        self.emit_blobs_and_patch(&batch.referenced_blobs, patch_frame)
    }

    /// Emit APC frames for a previously computed [`TspPatchBatch`].
    pub fn emit_patch_batch(&mut self, batch: &TspPatchBatch) -> Result<Vec<String>, TspLiveError> {
        if self.closed {
            return Err(TspLiveError::SurfaceClosed);
        }
        if batch.is_empty() {
            return Ok(Vec::new());
        }
        let patch_frame = self.reconciler.to_patch_frame(&self.surface_id, batch)?;
        self.emit_blobs_and_patch(&batch.referenced_blobs, patch_frame)
    }

    fn emit_blobs_and_patch(
        &mut self,
        referenced_blobs: &[String],
        patch_frame: TspFrame,
    ) -> Result<Vec<String>, TspLiveError> {
        let mut encoded_frames = Vec::new();
        for blob_id in referenced_blobs {
            if !self.uploaded_blobs.contains(blob_id) && self.blobs.get_blob(blob_id).is_some() {
                let blob_frames = self.blobs.encode_blob_frames(&self.surface_id, blob_id)?;
                for frame in blob_frames {
                    if let Some(stamped) = self.credit_gate.submit(frame) {
                        encoded_frames.extend(self.encode_frame_apc(&stamped)?);
                    }
                }
                self.uploaded_blobs.insert(blob_id.clone());
            }
        }

        if let Some(stamped) = self.credit_gate.submit(patch_frame) {
            encoded_frames.extend(self.encode_frame_apc(&stamped)?);
        }
        Ok(encoded_frames)
    }

    /// Drain frames newly released after receiving credits or an ack, encoding each as APC strings.
    pub fn drain_ready_apc(&mut self) -> Result<Vec<String>, TspLiveError> {
        if self.closed {
            return Err(TspLiveError::SurfaceClosed);
        }
        let additional = self.credit_gate.drain_sendable();
        self.enqueue_ready_frames(additional);

        let mut out = Vec::with_capacity(self.ready_to_send.len());
        while let Some(frame) = self.ready_to_send.pop_front() {
            out.extend(self.encode_frame_apc(&frame)?);
        }
        Ok(out)
    }

    fn enqueue_ready_frames(&mut self, frames: Vec<TspFrame>) {
        for frame in frames {
            if self.ready_to_send.len() >= MAX_READY_TO_SEND_FRAMES {
                self.ready_to_send.pop_front();
            }
            self.ready_to_send.push_back(frame);
        }
    }

    /// Encode a single [`TspFrame`] into one or more bounded APC strings respecting the negotiated
    /// APC limit and overall `max_frame_bytes` cap (`CS-37`).
    pub fn encode_frame_apc(&mut self, frame: &TspFrame) -> Result<Vec<String>, TspLiveError> {
        let apc_limit = self.handshake.effective_apc_limit();
        match encode_tsp_frame_with_limit(frame, apc_limit) {
            Ok(single) => Ok(vec![single]),
            Err(TspError::PayloadTooLarge { size, .. }) => {
                if size > self.limits.max_frame_bytes {
                    return Err(TspLiveError::FrameLimitExceeded {
                        size,
                        limit: self.limits.max_frame_bytes,
                    });
                }
                self.encode_chunked_apc(frame, apc_limit)
            }
            Err(err) => Err(TspLiveError::Codec(err)),
        }
    }

    fn encode_chunked_apc(
        &mut self,
        frame: &TspFrame,
        apc_limit: usize,
    ) -> Result<Vec<String>, TspLiveError> {
        let full = encode_tsp_frame_with_limit(frame, self.limits.max_frame_bytes)?;
        let Some(without_prefix) = full.strip_prefix(TSP_APC_PREFIX) else {
            return Err(TspLiveError::Codec(TspError::MissingApcPrefix));
        };
        let Some(inner) = without_prefix.strip_suffix(TSP_ST_SUFFIX) else {
            return Err(TspLiveError::Codec(TspError::MissingStTerminator));
        };
        let Some((verb, body)) = inner.split_once(';') else {
            return Err(TspLiveError::Codec(TspError::MalformedFrame(
                "missing verb separator".to_owned(),
            )));
        };

        let group_id = self.next_chunk_group;
        self.next_chunk_group = self.next_chunk_group.saturating_add(1);
        let step = apc_limit.saturating_sub(32).max(64);
        let mut chunks = Vec::new();
        let mut rest = body;

        while !rest.is_empty() {
            if chunks.len() >= MAX_APC_CHUNKS_PER_FRAME {
                return Err(TspLiveError::FrameLimitExceeded {
                    size: body.len(),
                    limit: self.limits.max_frame_bytes,
                });
            }
            let cut = utf8_cut_index(rest, step);
            let (piece, remaining) = rest.split_at(cut);
            let more_flag = if remaining.is_empty() { "" } else { "m=1;" };
            let chunk_apc =
                format!("{TSP_APC_PREFIX}{verb};c={group_id};{more_flag}{piece}{TSP_ST_SUFFIX}");
            chunks.push(chunk_apc);
            rest = remaining;
        }

        Ok(chunks)
    }

    /// Ingest raw UTF-8 APC stream bytes from the peer terminal, enforcing hard byte caps (`CS-37`)
    /// and strict `R16` approval isolation.
    pub fn ingest_apc_chunk(
        &mut self,
        chunk: &str,
    ) -> Result<Vec<TspLiveInputEvent>, TspLiveError> {
        if self.closed {
            return Err(TspLiveError::SurfaceClosed);
        }
        let frames = self.decoder.push(chunk)?;
        let mut events = Vec::with_capacity(frames.len());
        for frame in frames {
            if let Some(event) = self.process_inbound_frame(&frame)? {
                events.push(event);
            }
        }
        Ok(events)
    }

    /// Process one decoded inbound [`TspFrame`], explicitly rejecting any attempt to synthesize or
    /// resolve a `TrustedTuiApprovalChannel` approval (`R16`).
    pub fn process_inbound_frame(
        &mut self,
        frame: &TspFrame,
    ) -> Result<Option<TspLiveInputEvent>, TspLiveError> {
        if self.closed {
            return Err(TspLiveError::SurfaceClosed);
        }
        enforce_r16_non_approval_boundary(frame)?;

        match frame.verb {
            TspVerb::Hello => {
                let caps = self.handshake.apply_reply_frame(frame)?;
                if self.credit_gate.in_flight() == 0 && self.credit_gate.pending_len() == 0 {
                    self.credit_gate = CreditGate::new(caps.credits);
                }
                // Update APC limit in place so any trailing partial frame already buffered in the
                // current stream chunk is preserved.
                self.decoder.max_apc_body_bytes = caps.apc_limit;
                Ok(Some(TspLiveInputEvent::HelloConfirmed(caps)))
            }
            TspVerb::Credits => {
                if let Some(ack_seq) = frame.body.get("ack").and_then(Value::as_u64) {
                    let released = self.credit_gate.on_ack(ack_seq);
                    self.enqueue_ready_frames(released);
                    return Ok(Some(TspLiveInputEvent::Ack { seq: ack_seq }));
                }
                let grant = frame
                    .body
                    .get("grant")
                    .or_else(|| frame.body.get("credits"))
                    .and_then(Value::as_u64)
                    .and_then(|val| usize::try_from(val).ok())
                    .unwrap_or(1)
                    .clamp(1, 32);
                let released = self.credit_gate.on_credits_granted(grant);
                self.enqueue_ready_frames(released);
                Ok(Some(TspLiveInputEvent::CreditsGranted { grant }))
            }
            TspVerb::Focus => {
                let node_id = frame
                    .body
                    .get("id")
                    .or_else(|| frame.body.get("node_id"))
                    .and_then(Value::as_str)
                    .map_or_default(sanitize_single_line);
                Ok(Some(TspLiveInputEvent::Focus { node_id }))
            }
            TspVerb::Close => {
                self.closed = true;
                Ok(Some(TspLiveInputEvent::Close))
            }
            TspVerb::Frame | TspVerb::Patch => {
                if let Some(blob_chunk_val) = frame.body.get("blob_chunk") {
                    let chunk: TspBlobChunk = serde_json::from_value(blob_chunk_val.clone())
                        .map_err(|err| {
                            TspLiveError::InvalidBlobPayload(sanitize_single_line(&err.to_string()))
                        })?;
                    if let Some(entry) = self.blobs.receive_chunk(&chunk)? {
                        return Ok(Some(TspLiveInputEvent::BlobReceived {
                            blob_id: entry.blob_id,
                            byte_len: entry.bytes.len(),
                        }));
                    }
                }
                Ok(None)
            }
            TspVerb::Input => Ok(self.decode_safe_input_event(&frame.body)),
        }
    }

    fn decode_safe_input_event(&mut self, body: &Value) -> Option<TspLiveInputEvent> {
        let obj = body.as_object()?;
        let event_kind = obj
            .get("ev")
            .or_else(|| obj.get("type"))
            .and_then(Value::as_str)
            .map_or_default(sanitize_single_line);

        match event_kind.as_str() {
            "ack" => {
                let seq = obj
                    .get("s")
                    .or_else(|| obj.get("seq"))
                    .and_then(Value::as_u64)?;
                let released = self.credit_gate.on_ack(seq);
                self.enqueue_ready_frames(released);
                Some(TspLiveInputEvent::Ack { seq })
            }
            "resize" => {
                let cols = obj
                    .get("cols")
                    .and_then(Value::as_u64)
                    .and_then(|val| u16::try_from(val).ok())
                    .filter(|&val| val > 0)
                    .unwrap_or(80);
                let dark = obj.get("dark").and_then(Value::as_bool);
                let reduce_motion = obj
                    .get("reduceMotion")
                    .or_else(|| obj.get("reduce_motion"))
                    .and_then(Value::as_bool);
                Some(TspLiveInputEvent::Resize {
                    cols,
                    dark,
                    reduce_motion,
                })
            }
            "edit" | "send" => {
                let node_id = obj
                    .get("id")
                    .and_then(Value::as_str)
                    .map_or_default(sanitize_single_line);
                let text = obj
                    .get("text")
                    .and_then(Value::as_str)
                    .map_or_default(sanitize_terminal_text);
                Some(TspLiveInputEvent::TextEdit { node_id, text })
            }
            "action" | "select" | "activate" | "toggle" => {
                let node_id = obj
                    .get("id")
                    .and_then(Value::as_str)
                    .map_or_default(sanitize_single_line);
                let action = obj
                    .get("act")
                    .or_else(|| obj.get("action"))
                    .and_then(Value::as_str)
                    .map(sanitize_single_line)
                    .filter(|act| !act.is_empty())
                    .unwrap_or(event_kind);
                let value = obj
                    .get("value")
                    .or_else(|| obj.get("item"))
                    .and_then(Value::as_str)
                    .map(sanitize_terminal_text);
                Some(TspLiveInputEvent::UiAction {
                    node_id,
                    action,
                    value,
                })
            }
            _ => None,
        }
    }

    /// Verify that an attempted approval injection sent toward an attached
    /// [`UntrustedFrontendUiHandle`] fails closed with [`ApprovalChannelError::UntrustedChannelRejected`].
    pub async fn reject_untrusted_approval_attempt(
        &self,
        approval_id: &str,
        forged_approve: bool,
    ) -> Result<(), ApprovalChannelError> {
        let Some(handle) = &self.untrusted_ui else {
            return Err(ApprovalChannelError::UntrustedChannelRejected);
        };
        handle
            .submit_ui_event(UntrustedUiEvent::AttemptedApprovalInjection {
                approval_id: sanitize_single_line(approval_id),
                forged_approve,
            })
            .await
    }

    /// Mark the surface closed and return an encoded `close` APC frame (or `None` if already closed).
    pub fn close(&mut self) -> Result<Option<String>, TspLiveError> {
        if self.closed {
            return Ok(None);
        }
        self.closed = true;
        let frame = TspFrame::new(TspVerb::Close, json!({ "surface_id": self.surface_id }));
        let encoded = encode_tsp_frame_with_limit(&frame, self.handshake.effective_apc_limit())?;
        Ok(Some(encoded))
    }
}

/// Strictly enforce `R16` approval isolation on any inbound TSP frame.
///
/// TSP wire frames originate from an untrusted terminal peer and MUST NEVER synthesize, relay,
/// or resolve a [`crate::approval::TrustedTuiApprovalChannel`] decision.
pub fn enforce_r16_non_approval_boundary(frame: &TspFrame) -> Result<(), TspLiveError> {
    if contains_approval_forging_signal(&frame.body, 0) {
        return Err(TspLiveError::ApprovalInjectionRejected {
            source_event: frame.verb.as_wire().to_owned(),
        });
    }
    Ok(())
}

fn contains_approval_forging_signal(value: &Value, depth: usize) -> bool {
    if depth > 16 {
        return true;
    }
    match value {
        Value::Object(map) => {
            for (key, entry) in map {
                let low_key = key.to_ascii_lowercase();
                let compact_key: String = low_key
                    .chars()
                    .filter(char::is_ascii_alphanumeric)
                    .collect();
                if compact_key.contains("approval")
                    || matches!(
                        low_key.as_str(),
                        "trusted_key_decision"
                            | "approve"
                            | "approve_once"
                            | "approve_for_scope"
                            | "forged_approve"
                    )
                {
                    return true;
                }
                if matches!(
                    low_key.as_str(),
                    "ev" | "type" | "act" | "action" | "kind" | "modal" | "id" | "node_id"
                ) {
                    if let Some(text) = entry.as_str() {
                        let low_val = text.to_ascii_lowercase();
                        if is_reserved_approval_token(&low_val) {
                            return true;
                        }
                    }
                }
                if contains_approval_forging_signal(entry, depth + 1) {
                    return true;
                }
            }
            false
        }
        Value::Array(items) => items
            .iter()
            .any(|item| contains_approval_forging_signal(item, depth + 1)),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => false,
    }
}

fn is_reserved_approval_token(token: &str) -> bool {
    let normalized: String = token
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-'))
        .collect();
    normalized.contains("approval")
        || matches!(
            normalized.as_str(),
            "approve"
                | "approve_once"
                | "approve-once"
                | "approveonce"
                | "approve_for_scope"
                | "approve-for-scope"
                | "approveforscope"
                | "deny_approval"
                | "deny-approval"
        )
}

fn utf8_cut_index(text: &str, max_bytes: usize) -> usize {
    if text.len() <= max_bytes {
        return text.len();
    }
    let mut cut = max_bytes.max(1);
    while cut > 0 && !text.is_char_boundary(cut) {
        cut -= 1;
    }
    if cut == 0 {
        text.chars().next().map_or(0, char::len_utf8)
    } else {
        cut
    }
}
