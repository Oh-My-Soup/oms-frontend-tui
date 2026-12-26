//! Pure-Rust RFC 4648 Base64 encoder and decoder shared by optional TUI modules.

const ENCODE_TABLE: [u8; 64] = *b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Compute the exact RFC 4648 padded Base64 byte length for `raw_len` input bytes,
/// returning `None` on arithmetic overflow.
pub(crate) fn encoded_len(raw_len: usize) -> Option<usize> {
    raw_len.div_ceil(3).checked_mul(4)
}

/// Encode `bytes` as standard RFC 4648 Base64 with `=` padding.
pub(crate) fn encode_base64(bytes: &[u8]) -> String {
    let cap = encoded_len(bytes.len()).unwrap_or(bytes.len());
    let mut out = String::with_capacity(cap);
    let (chunks, rem) = bytes.as_chunks::<3>();

    for &[first, second, third] in chunks {
        let triple = (u32::from(first) << 16) | (u32::from(second) << 8) | u32::from(third);
        push_sextet(&mut out, (triple >> 18) & 0x3f);
        push_sextet(&mut out, (triple >> 12) & 0x3f);
        push_sextet(&mut out, (triple >> 6) & 0x3f);
        push_sextet(&mut out, triple & 0x3f);
    }

    match rem {
        [first] => {
            let triple = u32::from(*first) << 16;
            push_sextet(&mut out, (triple >> 18) & 0x3f);
            push_sextet(&mut out, (triple >> 12) & 0x3f);
            out.push('=');
            out.push('=');
        }
        [first, second] => {
            let triple = (u32::from(*first) << 16) | (u32::from(*second) << 8);
            push_sextet(&mut out, (triple >> 18) & 0x3f);
            push_sextet(&mut out, (triple >> 12) & 0x3f);
            push_sextet(&mut out, (triple >> 6) & 0x3f);
            out.push('=');
        }
        _ => {}
    }

    out
}

fn push_sextet(out: &mut String, index: u32) {
    if let Ok(idx) = usize::try_from(index) {
        if let Some(&ch) = ENCODE_TABLE.get(idx) {
            out.push(char::from(ch));
        }
    }
}

/// Strictly decode standard RFC 4648 padded Base64 into bytes, enforcing `max_decoded_bytes`
/// prior to allocation.
#[cfg(feature = "tui-tsp-live")]
pub(crate) fn decode_base64_bounded(
    encoded: &str,
    max_decoded_bytes: usize,
) -> Result<Vec<u8>, Base64DecodeError> {
    let raw = encoded.as_bytes();
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    if !raw.len().is_multiple_of(4) {
        return Err(Base64DecodeError::InvalidLength);
    }
    let padding = match raw.get(raw.len().saturating_sub(2)..) {
        Some(b"==") => 2,
        Some([_, b'=']) => 1,
        _ => 0,
    };
    let expected_len = (raw.len() / 4)
        .checked_mul(3)
        .and_then(|total| total.checked_sub(padding))
        .ok_or(Base64DecodeError::InvalidLength)?;
    if expected_len > max_decoded_bytes {
        return Err(Base64DecodeError::OutputLimitExceeded {
            size: expected_len,
            limit: max_decoded_bytes,
        });
    }

    let mut out = Vec::with_capacity(expected_len);
    let (quads, _) = raw.as_chunks::<4>();
    let total_quads = quads.len();
    for (quad_idx, &[b0, b1, b2, b3]) in quads.iter().enumerate() {
        let is_last = quad_idx + 1 == total_quads;

        let v0 = decode_sextet(b0).ok_or(Base64DecodeError::InvalidCharacter)?;
        let v1 = decode_sextet(b1).ok_or(Base64DecodeError::InvalidCharacter)?;

        if b2 == b'=' {
            if !is_last || b3 != b'=' || (v1 & 0x0f) != 0 {
                return Err(Base64DecodeError::InvalidPadding);
            }
            out.push((v0 << 2) | (v1 >> 4));
        } else if b3 == b'=' {
            if !is_last {
                return Err(Base64DecodeError::InvalidPadding);
            }
            let v2 = decode_sextet(b2).ok_or(Base64DecodeError::InvalidCharacter)?;
            if (v2 & 0x03) != 0 {
                return Err(Base64DecodeError::InvalidPadding);
            }
            out.push((v0 << 2) | (v1 >> 4));
            out.push((v1 << 4) | (v2 >> 2));
        } else {
            let v2 = decode_sextet(b2).ok_or(Base64DecodeError::InvalidCharacter)?;
            let v3 = decode_sextet(b3).ok_or(Base64DecodeError::InvalidCharacter)?;
            out.push((v0 << 2) | (v1 >> 4));
            out.push((v1 << 4) | (v2 >> 2));
            out.push((v2 << 6) | v3);
        }
    }

    Ok(out)
}

#[cfg(feature = "tui-tsp-live")]
const fn decode_sextet(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

/// Errors returned by bounded Base64 decoding.
#[cfg(feature = "tui-tsp-live")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Base64DecodeError {
    InvalidLength,
    InvalidCharacter,
    InvalidPadding,
    OutputLimitExceeded { size: usize, limit: usize },
}
