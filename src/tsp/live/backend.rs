//! Live Tern Surface Protocol (TSP) backend coordinating APC framing, credits, incremental
//! patch reconciliation, chunked SHA-256 blob transfers, and strict `R16` approval isolation.

use std::collections::{BTreeSet, VecDeque};

use serde_json::{Value, json};

use super::{
    TspBlobChunk, TspBlobTransfer, TspHelloCapabilities, TspHelloHandshake, TspLiveError,
    TspLiveLimits, TspNode, TspPatchBatch, TspPatchReconciler,
    apc::{LiveApcStreamDecoder, encode_frame_apc_staged},
    reconciler::StagedReconcile,
};
use crate::{
    approval::{ApprovalChannelError, UntrustedFrontendUiHandle, UntrustedUiEvent},
    tsp::{
        CreditGate, SurfaceRegion, TspError, TspFrame, TspVerb, encode_tsp_frame_with_limit,
        sanitize_single_line, sanitize_terminal_text,
    },
};

/// Default bounded outbound pending queue capacity (accommodates a full `MAX_CHUNKS_PER_BLOB`
/// transfer plus follow-up patches without evicting ordered frames, `CS-37`).
pub const DEFAULT_MAX_PENDING_FRAMES: usize = 4_096 + 64;

/// Hard ceiling on configurable pending outbound frames (`CS-37`).
pub const MAX_LIVE_PENDING_FRAMES: usize = 4_096 + 64;

/// Hard ceiling on total serialized APC bytes buffered in the outbound pending queue (`CS-37`).
pub const MAX_LIVE_PENDING_BYTES: usize = 32 * 1024 * 1024;

#[derive(Debug, Clone)]
struct QueuedEncodedFrame {
    apc_chunks: Vec<String>,
    encoded_apc_limit: usize,
    total_bytes: usize,
}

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
    max_pending_frames: usize,
    max_pending_bytes: usize,
    pending_apc: VecDeque<QueuedEncodedFrame>,
    pending_apc_bytes: usize,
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
        let max_pending_frames = DEFAULT_MAX_PENDING_FRAMES;
        let max_pending_bytes = sanitized_limits
            .max_blob_bytes
            .saturating_mul(2)
            .max(sanitized_limits.max_frame_bytes.saturating_mul(4))
            .clamp(2 * 1024 * 1024, MAX_LIVE_PENDING_BYTES);
        Self {
            surface_id,
            limits: sanitized_limits,
            handshake,
            reconciler: TspPatchReconciler::new(sanitized_limits),
            blobs: TspBlobTransfer::new(sanitized_limits),
            uploaded_blobs: BTreeSet::new(),
            credit_gate: CreditGate::new(credits).with_max_pending(max_pending_frames),
            max_pending_frames,
            max_pending_bytes,
            pending_apc: VecDeque::new(),
            pending_apc_bytes: 0,
            decoder: LiveApcStreamDecoder::new(apc_limit, frame_limit),
            untrusted_ui: None,
            next_chunk_group: 1,
            closed: false,
        }
    }

    /// Override the bounded outbound pending frame queue capacity (clamped to
    /// `1..=MAX_LIVE_PENDING_FRAMES`, `CS-37`).
    ///
    /// Ordered frames are never evicted; commits that would exceed this capacity fail closed
    /// atomically with [`TspLiveError::OutboundQueueFull`].
    pub fn with_max_pending_frames(mut self, max_pending_frames: usize) -> Self {
        let cap = max_pending_frames.clamp(1, MAX_LIVE_PENDING_FRAMES);
        self.max_pending_frames = cap;
        self.credit_gate.set_max_pending(cap);
        self
    }

    /// Configured maximum pending outbound frames allowed before failing closed with backpressure.
    pub const fn max_pending_frames(&self) -> usize {
        self.max_pending_frames
    }

    /// Total serialized APC bytes currently buffered in the pending outbound queue.
    pub const fn pending_apc_bytes(&self) -> usize {
        self.pending_apc_bytes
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
    /// strict ordered credit flow control and hard byte limits (`CS-37`).
    ///
    /// Fully atomic: reconciler snapshot, flow-control credits, pending queue, and blob upload
    /// bookkeeping are committed only after queue capacity and APC encoding succeed for every
    /// frame in the commit. Ordered frames are never evicted.
    pub fn commit_region(
        &mut self,
        region: SurfaceRegion,
        roots: &[TspNode],
    ) -> Result<Vec<String>, TspLiveError> {
        if self.closed {
            return Err(TspLiveError::SurfaceClosed);
        }
        let mut staged =
            self.reconciler
                .stage_reconcile_to_frame(&self.surface_id, region, roots)?;
        let Some(patch_frame) = staged.take_frame() else {
            self.reconciler.commit_staged(staged);
            return Ok(Vec::new());
        };
        let referenced_blobs = staged.referenced_blobs().to_vec();
        self.stage_and_commit_outbound(Some(staged), &referenced_blobs, patch_frame)
    }

    /// Emit APC frames for a previously computed [`TspPatchBatch`].
    ///
    /// Fully atomic: flow-control credits, pending queue, and blob upload bookkeeping are
    /// committed only after queue capacity and APC encoding succeed for every frame.
    pub fn emit_patch_batch(&mut self, batch: &TspPatchBatch) -> Result<Vec<String>, TspLiveError> {
        if self.closed {
            return Err(TspLiveError::SurfaceClosed);
        }
        if batch.is_empty() {
            return Ok(Vec::new());
        }
        let patch_frame = self.reconciler.to_patch_frame(&self.surface_id, batch)?;
        self.stage_and_commit_outbound(None, &batch.referenced_blobs, patch_frame)
    }

    fn stage_and_commit_outbound(
        &mut self,
        staged_reconcile: Option<StagedReconcile>,
        referenced_blobs: &[String],
        patch_frame: TspFrame,
    ) -> Result<Vec<String>, TspLiveError> {
        let mut outbound_frames = Vec::new();
        let mut staged_uploaded_blobs = Vec::new();
        let mut staged_blob_set = BTreeSet::new();
        for blob_id in referenced_blobs {
            if !self.uploaded_blobs.contains(blob_id)
                && !staged_blob_set.contains(blob_id)
                && self.blobs.get_blob(blob_id).is_some()
            {
                let blob_frames = self.blobs.encode_blob_frames(&self.surface_id, blob_id)?;
                outbound_frames.extend(blob_frames);
                staged_blob_set.insert(blob_id.clone());
                staged_uploaded_blobs.push(blob_id.clone());
            }
        }
        outbound_frames.push(patch_frame);

        let immediate_count = if self.credit_gate.pending_len() == 0 {
            outbound_frames
                .len()
                .min(self.credit_gate.available_credits())
        } else {
            0
        };
        let queued_count = outbound_frames.len().saturating_sub(immediate_count);
        let projected_pending = self.credit_gate.pending_len().saturating_add(queued_count);
        if projected_pending > self.credit_gate.max_pending() {
            return Err(TspLiveError::OutboundQueueFull {
                queued: self.credit_gate.pending_len(),
                incoming: queued_count,
                limit: self.credit_gate.max_pending(),
            });
        }

        let pending_u64 = u64::try_from(self.credit_gate.pending_len()).map_err(|_| {
            TspLiveError::Codec(TspError::MalformedFrame(
                "TSP pending queue length overflow".to_owned(),
            ))
        })?;
        let base_seq = self
            .credit_gate
            .next_seq()
            .checked_add(pending_u64)
            .ok_or_else(|| {
                TspLiveError::Codec(TspError::MalformedFrame(
                    "TSP sequence counter overflow".to_owned(),
                ))
            })?;
        let batch_len_u64 = u64::try_from(outbound_frames.len()).map_err(|_| {
            TspLiveError::Codec(TspError::MalformedFrame(
                "TSP batch length overflow".to_owned(),
            ))
        })?;
        if base_seq.checked_add(batch_len_u64).is_none() {
            return Err(TspLiveError::Codec(TspError::MalformedFrame(
                "TSP sequence counter overflow".to_owned(),
            )));
        }

        let apc_limit = self.handshake.effective_apc_limit();
        let mut staged_chunk_group = self.next_chunk_group;
        let mut immediate_apc = Vec::new();
        let mut staged_pending_apc = Vec::with_capacity(queued_count);
        let mut added_pending_bytes = 0usize;

        for (idx, frame) in outbound_frames.iter().enumerate() {
            let offset = u64::try_from(idx).map_err(|_| {
                TspLiveError::Codec(TspError::MalformedFrame(
                    "TSP batch index overflow".to_owned(),
                ))
            })?;
            let seq = base_seq.checked_add(offset).ok_or_else(|| {
                TspLiveError::Codec(TspError::MalformedFrame(
                    "TSP sequence counter overflow".to_owned(),
                ))
            })?;
            let stamped = frame.clone().with_seq(seq);
            let chunks = encode_frame_apc_staged(
                &stamped,
                apc_limit,
                self.limits.max_frame_bytes,
                &mut staged_chunk_group,
            )?;
            if idx < immediate_count {
                immediate_apc.extend(chunks);
            } else {
                let total_bytes: usize = chunks.iter().map(String::len).sum();
                added_pending_bytes = added_pending_bytes.saturating_add(total_bytes);
                let projected_bytes = self.pending_apc_bytes.saturating_add(added_pending_bytes);
                if projected_bytes > self.max_pending_bytes {
                    return Err(TspLiveError::OutboundQueueBytesExceeded {
                        queued_bytes: self.pending_apc_bytes,
                        incoming_bytes: added_pending_bytes,
                        limit_bytes: self.max_pending_bytes,
                    });
                }
                staged_pending_apc.push(QueuedEncodedFrame {
                    apc_chunks: chunks,
                    encoded_apc_limit: apc_limit,
                    total_bytes,
                });
            }
        }

        // Every frame is representable and fits within bounded capacity; commit atomically.
        let _sent = self.credit_gate.submit_batch_strict(outbound_frames)?;
        if let Some(staged) = staged_reconcile {
            self.reconciler.commit_staged(staged);
        }
        for blob_id in staged_uploaded_blobs {
            self.uploaded_blobs.insert(blob_id);
        }
        self.next_chunk_group = staged_chunk_group;
        self.pending_apc_bytes = self.pending_apc_bytes.saturating_add(added_pending_bytes);
        self.pending_apc.extend(staged_pending_apc);

        Ok(immediate_apc)
    }

    /// Drain frames newly released after receiving credits or an ack, returning their APC strings
    /// in strict FIFO order.
    ///
    /// Atomic against mid-stream APC limit reductions: if a peer lowered its negotiated APC limit
    /// after a frame was queued and re-encoding fails, no queued frames are popped or lost.
    pub fn drain_ready_apc(&mut self) -> Result<Vec<String>, TspLiveError> {
        if self.closed {
            return Err(TspLiveError::SurfaceClosed);
        }
        let sendable_count = self
            .credit_gate
            .available_credits()
            .min(self.credit_gate.pending_len());
        if sendable_count == 0 {
            return Ok(Vec::new());
        }

        let current_apc_limit = self.handshake.effective_apc_limit();
        let mut staged_group = self.next_chunk_group;
        let mut reencoded_overrides: Vec<Option<Vec<String>>> = Vec::with_capacity(sendable_count);

        for idx in 0..sendable_count {
            let needs_reencode = self
                .pending_apc
                .get(idx)
                .is_none_or(|entry| current_apc_limit < entry.encoded_apc_limit);
            if needs_reencode {
                let Some(frame) = self.credit_gate.peek_pending_at(idx) else {
                    break;
                };
                let offset = u64::try_from(idx).map_err(|_| {
                    TspLiveError::Codec(TspError::MalformedFrame(
                        "TSP drain index overflow".to_owned(),
                    ))
                })?;
                let seq = self
                    .credit_gate
                    .next_seq()
                    .checked_add(offset)
                    .ok_or_else(|| {
                        TspLiveError::Codec(TspError::MalformedFrame(
                            "TSP sequence counter overflow".to_owned(),
                        ))
                    })?;
                let stamped = frame.clone().with_seq(seq);
                let encoded = encode_frame_apc_staged(
                    &stamped,
                    current_apc_limit,
                    self.limits.max_frame_bytes,
                    &mut staged_group,
                )?;
                reencoded_overrides.push(Some(encoded));
            } else {
                reencoded_overrides.push(None);
            }
        }

        let mut out = Vec::new();
        for override_chunks in reencoded_overrides {
            if self.credit_gate.pop_one_sendable().is_none() {
                break;
            }
            let popped_entry = self.pending_apc.pop_front();
            if let Some(entry) = popped_entry {
                self.pending_apc_bytes = self.pending_apc_bytes.saturating_sub(entry.total_bytes);
                if let Some(fresh_chunks) = override_chunks {
                    out.extend(fresh_chunks);
                } else {
                    out.extend(entry.apc_chunks);
                }
            } else if let Some(fresh_chunks) = override_chunks {
                out.extend(fresh_chunks);
            }
        }
        self.next_chunk_group = staged_group;
        Ok(out)
    }

    /// Encode a single [`TspFrame`] into one or more bounded APC strings respecting the negotiated
    /// APC limit and overall `max_frame_bytes` cap (`CS-37`).
    pub fn encode_frame_apc(&mut self, frame: &TspFrame) -> Result<Vec<String>, TspLiveError> {
        let mut staged_group = self.next_chunk_group;
        let encoded = encode_frame_apc_staged(
            frame,
            self.handshake.effective_apc_limit(),
            self.limits.max_frame_bytes,
            &mut staged_group,
        )?;
        self.next_chunk_group = staged_group;
        Ok(encoded)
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
                    self.credit_gate =
                        CreditGate::new(caps.credits).with_max_pending(self.max_pending_frames);
                }
                // Update APC limit in place so any trailing partial frame already buffered in the
                // current stream chunk is preserved.
                self.decoder.set_max_apc_body_bytes(caps.apc_limit);
                Ok(Some(TspLiveInputEvent::HelloConfirmed(caps)))
            }
            TspVerb::Credits => {
                if let Some(ack_seq) = frame.body.get("ack").and_then(Value::as_u64) {
                    self.credit_gate.record_ack(ack_seq);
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
                self.credit_gate.record_credits_granted(grant);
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
                self.credit_gate.record_ack(seq);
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
        let frame = TspFrame::new(TspVerb::Close, json!({ "surface_id": self.surface_id }));
        let encoded = encode_tsp_frame_with_limit(&frame, self.handshake.effective_apc_limit())?;
        self.closed = true;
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
