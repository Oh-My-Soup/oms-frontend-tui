//! Pure-Rust iTerm2 OSC 1337 inline image encoder with terminal-escape filename sanitization
//! (`CS-55`) and strict pre-allocation byte bounds (`CS-37`).

use std::fmt::Write as _;

use super::{InlineImageError, InlineImageLimits, sanitize_image_filename, wrap_for_multiplexer};
use crate::{base64_codec::encode_base64, terminal_caps::MultiplexerKind};

/// Encode `payload_bytes` (PNG/JPEG/GIF/etc.) into an iTerm2 OSC 1337 inline image escape sequence:
///
/// ```text
/// ESC ] 1337 ; File=inline=1;size=<bytes>;width=<cols>;height=<rows>;preserveAspectRatio=1[;name=<b64>] : <b64_payload> BEL
/// ```
///
/// Any supplied `filename` is strictly sanitized (`CS-55`) before being Base64-encoded so untrusted
/// filenames can never inject OSC terminators or terminal control sequences.
pub(crate) fn encode_iterm2(
    payload_bytes: &[u8],
    filename: Option<&str>,
    columns: u16,
    rows: u16,
    limits: &InlineImageLimits,
    multiplexer: MultiplexerKind,
) -> Result<String, InlineImageError> {
    limits.validate_payload(payload_bytes.len())?;
    if columns == 0 || rows == 0 {
        return Err(InlineImageError::InvalidCellBounds { columns, rows });
    }

    let clean_name = filename
        .map(|raw| sanitize_image_filename(raw, limits.max_filename_bytes))
        .filter(|name| !name.is_empty());
    let encoded_name = clean_name
        .as_deref()
        .map(|name| encode_base64(name.as_bytes()));
    let encoded_payload = encode_base64(payload_bytes);

    let header_overhead = 96usize.saturating_add(encoded_name.as_ref().map_or(0, String::len));
    let estimated_len = encoded_payload.len().checked_add(header_overhead).ok_or(
        InlineImageError::OutputLimitExceeded {
            size: usize::MAX,
            limit: limits.max_output_bytes,
        },
    )?;
    if estimated_len > limits.max_output_bytes {
        return Err(InlineImageError::OutputLimitExceeded {
            size: estimated_len,
            limit: limits.max_output_bytes,
        });
    }

    let mut raw = String::with_capacity(estimated_len);
    if write!(
        &mut raw,
        "\x1b]1337;File=inline=1;size={};width={columns};height={rows};preserveAspectRatio=1",
        payload_bytes.len()
    )
    .is_err()
    {
        return Err(InlineImageError::EncodingFailed(
            "failed formatting iTerm2 OSC 1337 header".to_owned(),
        ));
    }
    if let Some(name_b64) = encoded_name {
        raw.push_str(";name=");
        raw.push_str(&name_b64);
    }
    raw.push(':');
    raw.push_str(&encoded_payload);
    raw.push('\x07');

    let wrapped = wrap_for_multiplexer(&raw, multiplexer);
    if wrapped.len() > limits.max_output_bytes {
        return Err(InlineImageError::OutputLimitExceeded {
            size: wrapped.len(),
            limit: limits.max_output_bytes,
        });
    }
    Ok(wrapped)
}
