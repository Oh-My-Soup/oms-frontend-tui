//! Live Tern Surface Protocol (TSP) runtime support: `hello` capability handshake,
//! incremental tree patch reconciliation, chunked SHA-256-verified blob transfers with hard
//! byte caps (`CS-37`), and strict `R16` approval isolation.

mod apc;
mod backend;
mod blobs;
mod handshake;
mod reconciler;
mod sha256;

use thiserror::Error;

pub use self::{
    backend::{
        DEFAULT_MAX_PENDING_FRAMES, MAX_LIVE_PENDING_BYTES, MAX_LIVE_PENDING_FRAMES,
        TspLiveBackend, TspLiveInputEvent, enforce_r16_non_approval_boundary,
    },
    blobs::{MAX_CHUNKS_PER_BLOB, TspBlobChunk, TspBlobEntry, TspBlobTransfer},
    handshake::{
        HelloHandshakeState, MAX_HELLO_CAPABILITY_ITEMS, MAX_NEGOTIATED_CREDITS,
        TspHelloCapabilities, TspHelloHandshake,
    },
    reconciler::{TspNode, TspPatchBatch, TspPatchOp, TspPatchReconciler},
};
use crate::tsp::{TSP_DEFAULT_APC_LIMIT, TspError};

/// Hard ceiling on a single APC body size (`CS-37`).
pub const MAX_LIVE_APC_BODY_BYTES: usize = 262_144;

/// Hard ceiling on total serialized size of a single live TSP frame (`CS-37`).
pub const MAX_LIVE_FRAME_BYTES: usize = 4 * 1024 * 1024;

/// Hard ceiling on operations allowed inside a single patch batch (`CS-37`).
pub const MAX_LIVE_PATCH_OPS: usize = 8_192;

/// Hard ceiling on nodes retained inside a single surface region tree (`CS-37`).
pub const MAX_LIVE_TREE_NODES: usize = 16_384;

/// Hard ceiling on virtual DOM nesting depth (`CS-37`).
pub const MAX_LIVE_TREE_DEPTH: usize = 128;

/// Hard ceiling on a single content-addressed blob payload in bytes (`CS-37`).
pub const MAX_LIVE_BLOB_BYTES: usize = 16 * 1024 * 1024;

/// Hard ceiling on a single Base64-encoded blob chunk payload in bytes (`CS-37`).
pub const MAX_LIVE_BLOB_CHUNK_BYTES: usize = 65_536;

/// Hard ceiling on simultaneously open inbound blob reassemblies (`CS-37`).
pub const MAX_LIVE_IN_FLIGHT_BLOBS: usize = 64;

/// Hard ceiling on completed blobs retained in memory (`CS-37`).
pub const MAX_LIVE_STORED_BLOBS: usize = 256;

/// Configurable hard resource caps enforced by the live TSP subsystem (`CS-37`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TspLiveLimits {
    pub max_apc_body_bytes: usize,
    pub max_frame_bytes: usize,
    pub max_patch_ops: usize,
    pub max_tree_nodes: usize,
    pub max_tree_depth: usize,
    pub max_blob_bytes: usize,
    pub max_blob_chunk_bytes: usize,
    pub max_in_flight_blobs: usize,
    pub max_stored_blobs: usize,
}

impl Default for TspLiveLimits {
    fn default() -> Self {
        Self {
            max_apc_body_bytes: TSP_DEFAULT_APC_LIMIT,
            max_frame_bytes: 1_048_576,
            max_patch_ops: 1_024,
            max_tree_nodes: 4_096,
            max_tree_depth: 64,
            max_blob_bytes: 4 * 1024 * 1024,
            max_blob_chunk_bytes: 32_768,
            max_in_flight_blobs: 16,
            max_stored_blobs: 64,
        }
    }
}

impl TspLiveLimits {
    /// Return a copy whose caps are clamped into safe positive bounds (`CS-37`).
    pub const fn sanitized(self) -> Self {
        Self {
            max_apc_body_bytes: clamp_usize(self.max_apc_body_bytes, 256, MAX_LIVE_APC_BODY_BYTES),
            max_frame_bytes: clamp_usize(self.max_frame_bytes, 256, MAX_LIVE_FRAME_BYTES),
            max_patch_ops: clamp_usize(self.max_patch_ops, 1, MAX_LIVE_PATCH_OPS),
            max_tree_nodes: clamp_usize(self.max_tree_nodes, 1, MAX_LIVE_TREE_NODES),
            max_tree_depth: clamp_usize(self.max_tree_depth, 1, MAX_LIVE_TREE_DEPTH),
            max_blob_bytes: clamp_usize(self.max_blob_bytes, 1, MAX_LIVE_BLOB_BYTES),
            max_blob_chunk_bytes: clamp_usize(
                self.max_blob_chunk_bytes,
                64,
                MAX_LIVE_BLOB_CHUNK_BYTES,
            ),
            max_in_flight_blobs: clamp_usize(self.max_in_flight_blobs, 1, MAX_LIVE_IN_FLIGHT_BLOBS),
            max_stored_blobs: clamp_usize(self.max_stored_blobs, 1, MAX_LIVE_STORED_BLOBS),
        }
    }
}

const fn clamp_usize(value: usize, min_val: usize, max_val: usize) -> usize {
    if value < min_val {
        min_val
    } else if value > max_val {
        max_val
    } else {
        value
    }
}

/// Typed error enum for live Tern Surface Protocol handshake, reconciliation, blobs, and `R16` guards.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum TspLiveError {
    #[error(transparent)]
    Codec(#[from] TspError),

    #[error("unsupported TSP protocol version {peer_version} (expected {expected})")]
    UnsupportedProtocolVersion { peer_version: u32, expected: u32 },

    #[error("invalid TSP hello handshake: {0}")]
    InvalidHandshake(String),

    #[error("TSP live frame size {size} bytes exceeds limit {limit} bytes")]
    FrameLimitExceeded { size: usize, limit: usize },

    #[error("TSP patch batch op count {count} exceeds limit {limit}")]
    PatchLimitExceeded { count: usize, limit: usize },

    #[error("TSP tree depth {depth} exceeds limit {limit}")]
    NodeDepthExceeded { depth: usize, limit: usize },

    #[error("TSP tree node count {count} exceeds limit {limit}")]
    NodeCountExceeded { count: usize, limit: usize },

    #[error("invalid TSP node identifier: {0}")]
    InvalidNodeId(String),

    #[error("duplicate TSP node identifier `{0}` within surface region")]
    DuplicateNodeId(String),

    #[error("TSP blob size {size} bytes exceeds limit {limit} bytes")]
    BlobTooLarge { size: usize, limit: usize },

    #[error("TSP blob chunk payload {size} bytes exceeds limit {limit} bytes")]
    BlobChunkLimitExceeded { size: usize, limit: usize },

    #[error("TSP blob chunk count {count} exceeds limit {limit}")]
    BlobChunkCountExceeded { count: usize, limit: u32 },

    #[error("TSP blob count {count} exceeds limit {limit}")]
    BlobCountLimitExceeded { count: usize, limit: usize },

    #[error(
        "TSP outbound queue full ({queued} queued + {incoming} incoming exceeds limit {limit})"
    )]
    OutboundQueueFull {
        queued: usize,
        incoming: usize,
        limit: usize,
    },

    #[error(
        "TSP outbound queue byte budget exceeded ({queued_bytes} queued + {incoming_bytes} incoming exceeds limit {limit_bytes} bytes)"
    )]
    OutboundQueueBytesExceeded {
        queued_bytes: usize,
        incoming_bytes: usize,
        limit_bytes: usize,
    },

    #[error("invalid TSP blob SHA-256 identifier `{0}`")]
    InvalidBlobId(String),

    #[error("invalid TSP blob payload: {0}")]
    InvalidBlobPayload(String),

    #[error("unknown TSP blob `{0}`")]
    UnknownBlobTransfer(String),

    #[error(
        "out-of-order or inconsistent chunk for blob `{blob_id}` (expected {expected_index}, received {received_index})"
    )]
    DuplicateOrOutOfOrderChunk {
        blob_id: String,
        expected_index: u32,
        received_index: u32,
    },

    #[error(
        "incomplete TSP blob `{blob_id}` (received {received_bytes} bytes, expected {expected_bytes} bytes)"
    )]
    IncompleteBlob {
        blob_id: String,
        received_bytes: usize,
        expected_bytes: usize,
    },

    #[error("TSP blob SHA-256 verification failed (expected `{expected}`, computed `{actual}`)")]
    BlobHashMismatch { expected: String, actual: String },

    #[error(
        "TSP live input `{source_event}` is forbidden from synthesizing or resolving trusted approvals (R16)"
    )]
    ApprovalInjectionRejected { source_event: String },

    #[error("TSP live surface is closed")]
    SurfaceClosed,
}
