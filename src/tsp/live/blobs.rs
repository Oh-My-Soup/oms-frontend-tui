//! Chunked, SHA-256-verified, byte-bounded blob transfers for live TSP surfaces (`CS-37`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{
    TspLiveError, TspLiveLimits,
    sha256::{is_valid_sha256_hex, sha256_hex},
};
use crate::{
    base64_codec::{Base64DecodeError, decode_base64_bounded, encode_base64},
    tsp::{TspFrame, TspVerb, sanitize_single_line},
};

/// Maximum UTF-8 bytes accepted for a blob MIME type label (`CS-37`).
const MAX_BLOB_MIME_BYTES: usize = 128;

/// Hard ceiling on chunk count permitted per single blob transfer (`CS-37`).
pub const MAX_CHUNKS_PER_BLOB: u32 = 4_096;

/// Stored content-addressed blob whose bytes match its lowercase SHA-256 hex `blob_id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TspBlobEntry {
    pub blob_id: String,
    pub mime: String,
    pub bytes: Vec<u8>,
}

/// Wire representation of one chunk belonging to a chunked TSP blob transfer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TspBlobChunk {
    pub blob_id: String,
    pub mime: String,
    pub chunk_index: u32,
    pub total_chunks: u32,
    pub total_bytes: usize,
    pub payload_base64: String,
    pub is_final: bool,
}

#[derive(Debug, Clone)]
struct PendingBlobAssembly {
    mime: String,
    total_chunks: u32,
    total_bytes: usize,
    next_chunk_index: u32,
    bytes: Vec<u8>,
}

/// Bounded registry and chunked SHA-256 reassembler for Tern Surface Protocol blobs.
#[derive(Debug, Clone)]
pub struct TspBlobTransfer {
    limits: TspLiveLimits,
    stored: BTreeMap<String, TspBlobEntry>,
    in_flight: BTreeMap<String, PendingBlobAssembly>,
}

impl Default for TspBlobTransfer {
    fn default() -> Self {
        Self::new(TspLiveLimits::default())
    }
}

impl TspBlobTransfer {
    /// Construct a blob transfer manager enforcing `limits`.
    pub fn new(limits: TspLiveLimits) -> Self {
        Self {
            limits: limits.sanitized(),
            stored: BTreeMap::new(),
            in_flight: BTreeMap::new(),
        }
    }

    /// Number of complete SHA-256-verified blobs currently retained.
    pub fn stored_count(&self) -> usize {
        self.stored.len()
    }

    /// Number of partially reassembled inbound blob transfers currently in flight.
    pub fn in_flight_count(&self) -> usize {
        self.in_flight.len()
    }

    /// Compute the canonical content address (lowercase SHA-256 hex) for `bytes`.
    pub fn content_address(bytes: &[u8]) -> String {
        sha256_hex(bytes)
    }

    /// Register `bytes` under their SHA-256 content address, enforcing `max_blob_bytes` and
    /// `max_stored_blobs` (`CS-37`) and sanitizing `mime` (`CS-55`).
    pub fn register_blob(&mut self, mime: &str, bytes: Vec<u8>) -> Result<String, TspLiveError> {
        if bytes.len() > self.limits.max_blob_bytes {
            return Err(TspLiveError::BlobTooLarge {
                size: bytes.len(),
                limit: self.limits.max_blob_bytes,
            });
        }
        let blob_id = sha256_hex(&bytes);
        if self.stored.contains_key(&blob_id) {
            return Ok(blob_id);
        }
        if self.stored.len() >= self.limits.max_stored_blobs {
            return Err(TspLiveError::BlobCountLimitExceeded {
                count: self.stored.len().saturating_add(1),
                limit: self.limits.max_stored_blobs,
            });
        }
        let clean_mime = sanitize_blob_mime(mime);
        self.stored.insert(
            blob_id.clone(),
            TspBlobEntry {
                blob_id: blob_id.clone(),
                mime: clean_mime,
                bytes,
            },
        );
        Ok(blob_id)
    }

    /// Retrieve a stored blob by its SHA-256 content address.
    pub fn get_blob(&self, blob_id: &str) -> Option<&TspBlobEntry> {
        self.stored.get(blob_id)
    }

    /// Remove a stored blob from memory. Returns `true` if it existed.
    pub fn release_blob(&mut self, blob_id: &str) -> bool {
        self.stored.remove(blob_id).is_some()
    }

    /// Discard any partial in-flight reassembly state for `blob_id`.
    pub fn abort_in_flight(&mut self, blob_id: &str) -> bool {
        self.in_flight.remove(blob_id).is_some()
    }

    /// Split a stored blob into bounded Base64 [`TspBlobChunk`]s whose encoded payloads never
    /// exceed `limits.max_blob_chunk_bytes` (`CS-37`).
    pub fn encode_blob_chunks(&self, blob_id: &str) -> Result<Vec<TspBlobChunk>, TspLiveError> {
        let entry = self
            .stored
            .get(blob_id)
            .ok_or_else(|| TspLiveError::UnknownBlobTransfer(sanitize_single_line(blob_id)))?;

        // Base64 expands every 3 raw bytes into 4 ASCII bytes; size raw chunks accordingly.
        let raw_chunk_cap = ((self.limits.max_blob_chunk_bytes / 4) * 3).max(3);
        let total_bytes = entry.bytes.len();

        if entry.bytes.is_empty() {
            return Ok(vec![TspBlobChunk {
                blob_id: entry.blob_id.clone(),
                mime: entry.mime.clone(),
                chunk_index: 0,
                total_chunks: 1,
                total_bytes: 0,
                payload_base64: String::new(),
                is_final: true,
            }]);
        }

        let chunk_count = total_bytes.div_ceil(raw_chunk_cap);
        let max_chunks = usize::try_from(MAX_CHUNKS_PER_BLOB).unwrap_or(usize::MAX);
        if chunk_count > max_chunks {
            return Err(TspLiveError::BlobChunkCountExceeded {
                count: chunk_count,
                limit: MAX_CHUNKS_PER_BLOB,
            });
        }
        let total_chunks =
            u32::try_from(chunk_count).map_err(|_| TspLiveError::BlobChunkCountExceeded {
                count: chunk_count,
                limit: MAX_CHUNKS_PER_BLOB,
            })?;

        let mut chunks = Vec::with_capacity(chunk_count);
        for (idx, slice) in entry.bytes.chunks(raw_chunk_cap).enumerate() {
            let chunk_index =
                u32::try_from(idx).map_err(|_| TspLiveError::BlobChunkCountExceeded {
                    count: chunk_count,
                    limit: MAX_CHUNKS_PER_BLOB,
                })?;
            let payload_base64 = encode_base64(slice);
            if payload_base64.len() > self.limits.max_blob_chunk_bytes {
                return Err(TspLiveError::BlobChunkLimitExceeded {
                    size: payload_base64.len(),
                    limit: self.limits.max_blob_chunk_bytes,
                });
            }
            chunks.push(TspBlobChunk {
                blob_id: entry.blob_id.clone(),
                mime: entry.mime.clone(),
                chunk_index,
                total_chunks,
                total_bytes,
                payload_base64,
                is_final: chunk_index.saturating_add(1) == total_chunks,
            });
        }

        Ok(chunks)
    }

    /// Encode a stored blob into TSP frames ready for APC framing.
    pub fn encode_blob_frames(
        &self,
        surface_id: &str,
        blob_id: &str,
    ) -> Result<Vec<TspFrame>, TspLiveError> {
        let clean_surface = sanitize_single_line(surface_id);
        let chunks = self.encode_blob_chunks(blob_id)?;
        let mut frames = Vec::with_capacity(chunks.len());
        for chunk in chunks {
            let body = json!({
                "surface_id": clean_surface,
                "blob_chunk": chunk,
            });
            frames.push(TspFrame::new(TspVerb::Frame, body));
        }
        Ok(frames)
    }

    /// Accept one inbound [`TspBlobChunk`], enforcing pre-allocation byte/chunk/count caps (`CS-37`)
    /// and verifying the full SHA-256 digest upon completion.
    ///
    /// Returns `Ok(None)` while additional chunks are still pending, or `Ok(Some(entry))` once the
    /// final chunk completes and passes SHA-256 verification.
    pub fn receive_chunk(
        &mut self,
        chunk: &TspBlobChunk,
    ) -> Result<Option<TspBlobEntry>, TspLiveError> {
        if !is_valid_sha256_hex(&chunk.blob_id) {
            return Err(TspLiveError::InvalidBlobId(sanitize_single_line(
                &chunk.blob_id,
            )));
        }
        if chunk.total_bytes > self.limits.max_blob_bytes {
            return Err(TspLiveError::BlobTooLarge {
                size: chunk.total_bytes,
                limit: self.limits.max_blob_bytes,
            });
        }
        if chunk.payload_base64.len() > self.limits.max_blob_chunk_bytes {
            return Err(TspLiveError::BlobChunkLimitExceeded {
                size: chunk.payload_base64.len(),
                limit: self.limits.max_blob_chunk_bytes,
            });
        }
        let max_chunks_for_size = u32::try_from(chunk.total_bytes.max(1))
            .unwrap_or(MAX_CHUNKS_PER_BLOB)
            .min(MAX_CHUNKS_PER_BLOB);
        if chunk.total_chunks == 0
            || chunk.total_chunks > max_chunks_for_size
            || chunk.chunk_index >= chunk.total_chunks
        {
            return Err(TspLiveError::DuplicateOrOutOfOrderChunk {
                blob_id: chunk.blob_id.clone(),
                expected_index: 0,
                received_index: chunk.chunk_index,
            });
        }

        let decoded = decode_base64_bounded(&chunk.payload_base64, self.limits.max_blob_bytes)
            .map_err(|err| match err {
                Base64DecodeError::OutputLimitExceeded { size, limit } => {
                    TspLiveError::BlobTooLarge { size, limit }
                }
                Base64DecodeError::InvalidLength
                | Base64DecodeError::InvalidCharacter
                | Base64DecodeError::InvalidPadding => TspLiveError::InvalidBlobPayload(
                    "invalid RFC 4648 base64 blob chunk payload".to_owned(),
                ),
            })?;

        let is_last_chunk = chunk.chunk_index.saturating_add(1) == chunk.total_chunks;
        if decoded.is_empty() && !is_last_chunk {
            self.in_flight.remove(&chunk.blob_id);
            return Err(TspLiveError::InvalidBlobPayload(
                "non-final blob chunk must not be empty".to_owned(),
            ));
        }
        if is_last_chunk && !chunk.is_final {
            self.in_flight.remove(&chunk.blob_id);
            return Err(TspLiveError::InvalidBlobPayload(
                "final blob chunk must set is_final = true".to_owned(),
            ));
        }

        if !self.in_flight.contains_key(&chunk.blob_id) {
            if chunk.chunk_index != 0 {
                return Err(TspLiveError::DuplicateOrOutOfOrderChunk {
                    blob_id: chunk.blob_id.clone(),
                    expected_index: 0,
                    received_index: chunk.chunk_index,
                });
            }
            if self.in_flight.len() >= self.limits.max_in_flight_blobs {
                return Err(TspLiveError::BlobCountLimitExceeded {
                    count: self.in_flight.len().saturating_add(1),
                    limit: self.limits.max_in_flight_blobs,
                });
            }
            self.in_flight.insert(
                chunk.blob_id.clone(),
                PendingBlobAssembly {
                    mime: sanitize_blob_mime(&chunk.mime),
                    total_chunks: chunk.total_chunks,
                    total_bytes: chunk.total_bytes,
                    next_chunk_index: 0,
                    bytes: Vec::with_capacity(
                        chunk.total_bytes.min(self.limits.max_blob_chunk_bytes),
                    ),
                },
            );
        }

        let Some(pending) = self.in_flight.get_mut(&chunk.blob_id) else {
            return Err(TspLiveError::UnknownBlobTransfer(chunk.blob_id.clone()));
        };

        if chunk.chunk_index != pending.next_chunk_index
            || chunk.total_chunks != pending.total_chunks
            || chunk.total_bytes != pending.total_bytes
        {
            let expected_index = pending.next_chunk_index;
            self.in_flight.remove(&chunk.blob_id);
            return Err(TspLiveError::DuplicateOrOutOfOrderChunk {
                blob_id: chunk.blob_id.clone(),
                expected_index,
                received_index: chunk.chunk_index,
            });
        }

        let projected_len =
            pending
                .bytes
                .len()
                .checked_add(decoded.len())
                .ok_or(TspLiveError::BlobTooLarge {
                    size: usize::MAX,
                    limit: self.limits.max_blob_bytes,
                })?;
        if projected_len > pending.total_bytes || projected_len > self.limits.max_blob_bytes {
            let limit = pending.total_bytes.min(self.limits.max_blob_bytes);
            self.in_flight.remove(&chunk.blob_id);
            return Err(TspLiveError::BlobTooLarge {
                size: projected_len,
                limit,
            });
        }

        pending.bytes.extend_from_slice(&decoded);
        pending.next_chunk_index = pending.next_chunk_index.saturating_add(1);

        let reached_last = pending.next_chunk_index == pending.total_chunks;
        if !reached_last {
            if chunk.is_final {
                let received_bytes = pending.bytes.len();
                let expected_bytes = pending.total_bytes;
                self.in_flight.remove(&chunk.blob_id);
                return Err(TspLiveError::IncompleteBlob {
                    blob_id: chunk.blob_id.clone(),
                    received_bytes,
                    expected_bytes,
                });
            }
            return Ok(None);
        }

        let Some(completed) = self.in_flight.remove(&chunk.blob_id) else {
            return Err(TspLiveError::UnknownBlobTransfer(chunk.blob_id.clone()));
        };
        if completed.bytes.len() != completed.total_bytes {
            return Err(TspLiveError::IncompleteBlob {
                blob_id: chunk.blob_id.clone(),
                received_bytes: completed.bytes.len(),
                expected_bytes: completed.total_bytes,
            });
        }

        let actual_hash = sha256_hex(&completed.bytes);
        if actual_hash != chunk.blob_id {
            return Err(TspLiveError::BlobHashMismatch {
                expected: chunk.blob_id.clone(),
                actual: actual_hash,
            });
        }

        if !self.stored.contains_key(&chunk.blob_id)
            && self.stored.len() >= self.limits.max_stored_blobs
        {
            return Err(TspLiveError::BlobCountLimitExceeded {
                count: self.stored.len().saturating_add(1),
                limit: self.limits.max_stored_blobs,
            });
        }

        let entry = TspBlobEntry {
            blob_id: chunk.blob_id.clone(),
            mime: completed.mime,
            bytes: completed.bytes,
        };
        self.stored.insert(entry.blob_id.clone(), entry.clone());
        Ok(Some(entry))
    }
}

fn sanitize_blob_mime(raw: &str) -> String {
    let cleaned = sanitize_single_line(raw);
    let safe: String = cleaned
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '/' | '-' | '.' | '+'))
        .take(MAX_BLOB_MIME_BYTES)
        .collect();
    if safe.is_empty() {
        "application/octet-stream".to_owned()
    } else {
        safe
    }
}
