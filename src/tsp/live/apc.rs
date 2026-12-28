//! Bounded chunked APC streaming decoder and staged APC encoder for live TSP frames (`CS-37`).

use std::collections::BTreeMap;

use super::TspLiveError;
use crate::tsp::{
    TSP_APC_PREFIX, TSP_ST_SUFFIX, TspError, TspFrame, TspVerb, decode_tsp_frame_with_limit,
    encode_tsp_frame_with_limit,
};

/// Maximum APC chunks tolerated per oversized single frame (`CS-37`).
const MAX_APC_CHUNKS_PER_FRAME: usize = 256;

/// Maximum concurrent partial chunked APC messages held in memory (`CS-37`).
const MAX_IN_FLIGHT_APC_MESSAGES: usize = 8;

#[derive(Debug, Clone)]
struct PendingApcChunks {
    verb: TspVerb,
    body: String,
    chunk_count: usize,
}

#[derive(Debug, Clone)]
pub(crate) struct LiveApcStreamDecoder {
    buffer: String,
    max_apc_body_bytes: usize,
    max_frame_bytes: usize,
    pending_chunks: BTreeMap<String, PendingApcChunks>,
}

impl LiveApcStreamDecoder {
    pub(crate) fn new(max_apc_body_bytes: usize, max_frame_bytes: usize) -> Self {
        Self {
            buffer: String::new(),
            max_apc_body_bytes,
            max_frame_bytes,
            pending_chunks: BTreeMap::new(),
        }
    }

    pub(crate) const fn set_max_apc_body_bytes(&mut self, max_apc_body_bytes: usize) {
        self.max_apc_body_bytes = max_apc_body_bytes;
    }

    pub(crate) fn push(&mut self, chunk: &str) -> Result<Vec<TspFrame>, TspLiveError> {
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

/// Encode `frame` into one or more APC strings without mutating caller state on error.
///
/// Only advances `next_chunk_group` when multi-chunk APC framing succeeds completely.
pub(crate) fn encode_frame_apc_staged(
    frame: &TspFrame,
    apc_limit: usize,
    max_frame_bytes: usize,
    next_chunk_group: &mut u64,
) -> Result<Vec<String>, TspLiveError> {
    let single_limit = apc_limit.min(max_frame_bytes);
    match encode_tsp_frame_with_limit(frame, single_limit) {
        Ok(single) => Ok(vec![single]),
        Err(TspError::PayloadTooLarge { size, .. }) => {
            if size > max_frame_bytes {
                return Err(TspLiveError::FrameLimitExceeded {
                    size,
                    limit: max_frame_bytes,
                });
            }
            encode_chunked_apc_staged(frame, apc_limit, max_frame_bytes, next_chunk_group)
        }
        Err(err) => Err(TspLiveError::Codec(err)),
    }
}

fn encode_chunked_apc_staged(
    frame: &TspFrame,
    apc_limit: usize,
    max_frame_bytes: usize,
    next_chunk_group: &mut u64,
) -> Result<Vec<String>, TspLiveError> {
    let full = encode_tsp_frame_with_limit(frame, max_frame_bytes).map_err(|err| match err {
        TspError::PayloadTooLarge { size, limit } => {
            TspLiveError::FrameLimitExceeded { size, limit }
        }
        other => TspLiveError::Codec(other),
    })?;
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

    let group_id = *next_chunk_group;
    let step = apc_limit.saturating_sub(32).max(64);
    let max_chunked_bytes = step
        .saturating_mul(MAX_APC_CHUNKS_PER_FRAME)
        .min(max_frame_bytes);
    let min_chunks = body.len().div_ceil(step);
    if min_chunks > MAX_APC_CHUNKS_PER_FRAME {
        return Err(TspLiveError::FrameLimitExceeded {
            size: body.len(),
            limit: max_chunked_bytes,
        });
    }

    let mut chunks = Vec::with_capacity(min_chunks);
    let mut rest = body;

    while !rest.is_empty() {
        if chunks.len() >= MAX_APC_CHUNKS_PER_FRAME {
            return Err(TspLiveError::FrameLimitExceeded {
                size: body.len(),
                limit: max_chunked_bytes,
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

    *next_chunk_group = group_id.saturating_add(1);
    Ok(chunks)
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
