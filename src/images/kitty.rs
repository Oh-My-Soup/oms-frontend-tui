//! Pure-Rust Kitty graphics APC encoder supporting chunked transmission, direct placement,
//! Unicode virtual placeholder rows, placement deletion, and tmux DCS passthrough (`CS-37`, `CS-55`).

use std::fmt::Write as _;

use super::{InlineImageError, InlineImageLimits, KITTY_MAX_ID, wrap_for_multiplexer};
use crate::{base64_codec::encode_base64, terminal_caps::MultiplexerKind};

/// Kitty Unicode placeholder base character (`U+10EEEE`).
pub const KITTY_PLACEHOLDER_CHAR: char = '\u{10EEEE}';

/// Combining diacritics numbering 0-based rows and columns for Kitty Unicode placeholders.
const PLACEHOLDER_DIACRITICS: &[u32] = &[
    0x0305, 0x030d, 0x030e, 0x0310, 0x0312, 0x033d, 0x033e, 0x033f, 0x0346, 0x034a, 0x034b, 0x034c,
    0x0350, 0x0351, 0x0352, 0x0357, 0x035b, 0x0363, 0x0364, 0x0365, 0x0366, 0x0367, 0x0368, 0x0369,
    0x036a, 0x036b, 0x036c, 0x036d, 0x036e, 0x036f, 0x0483, 0x0484, 0x0485, 0x0486, 0x0487, 0x0592,
    0x0593, 0x0594, 0x0595, 0x0597, 0x0598, 0x0599, 0x059c, 0x059d, 0x059e, 0x059f, 0x05a0, 0x05a1,
    0x05a8, 0x05a9, 0x05ab, 0x05ac, 0x05af, 0x05c4, 0x0610, 0x0611, 0x0612, 0x0613, 0x0614, 0x0615,
    0x0616, 0x0617, 0x0657, 0x0658, 0x0659, 0x065a, 0x065b, 0x065d, 0x065e, 0x06d6, 0x06d7, 0x06d8,
    0x06d9, 0x06da, 0x06db, 0x06dc, 0x06df, 0x06e0, 0x06e1, 0x06e2, 0x06e4, 0x06e7, 0x06e8, 0x06eb,
    0x06ec,
];

/// Validate a Kitty 24-bit image or placement ID (`1..=KITTY_MAX_ID`).
pub(crate) fn validate_kitty_id(id: u32) -> Result<u32, InlineImageError> {
    if id == 0 || id > KITTY_MAX_ID {
        return Err(InlineImageError::InvalidImageId {
            id,
            max: KITTY_MAX_ID,
        });
    }
    Ok(id)
}

/// Encode a PNG payload as a chunked Kitty graphics transmit-and-display APC sequence (`a=T,f=100`).
pub(crate) fn encode_kitty_png(
    png_bytes: &[u8],
    image_id: u32,
    columns: u16,
    rows: u16,
    limits: &InlineImageLimits,
    multiplexer: MultiplexerKind,
) -> Result<(String, usize), InlineImageError> {
    let valid_id = validate_kitty_id(image_id)?;
    limits.validate_payload(png_bytes.len())?;
    if columns == 0 || rows == 0 {
        return Err(InlineImageError::InvalidCellBounds { columns, rows });
    }
    let encoded_b64 = encode_base64(png_bytes);
    let control = format!("a=T,f=100,q=2,C=1,i={valid_id},c={columns},r={rows}");
    encode_chunked_apc(&control, &encoded_b64, limits, multiplexer)
}

/// Internal parameters for RGBA8888 Kitty graphics encoding.
pub(crate) struct KittyRgbaParams<'a> {
    pub(crate) rgba: &'a [u8],
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) image_id: u32,
    pub(crate) columns: u16,
    pub(crate) rows: u16,
}

/// Encode raw RGBA8888 pixels as a chunked Kitty graphics transmit-and-display APC sequence (`a=T,f=32`).
pub(crate) fn encode_kitty_rgba(
    params: &KittyRgbaParams<'_>,
    limits: &InlineImageLimits,
    multiplexer: MultiplexerKind,
) -> Result<(String, usize), InlineImageError> {
    let valid_id = validate_kitty_id(params.image_id)?;
    limits.validate_rgba(params.width, params.height, params.rgba.len())?;
    limits.validate_payload(params.rgba.len())?;
    if params.columns == 0 || params.rows == 0 {
        return Err(InlineImageError::InvalidCellBounds {
            columns: params.columns,
            rows: params.rows,
        });
    }
    let encoded_b64 = encode_base64(params.rgba);
    let control = format!(
        "a=T,f=32,s={},v={},q=2,C=1,i={valid_id},c={},r={}",
        params.width, params.height, params.columns, params.rows
    );
    encode_chunked_apc(&control, &encoded_b64, limits, multiplexer)
}

/// Encode a Kitty placement command (`a=p`) for a previously transmitted `image_id`.
pub fn encode_kitty_place(
    image_id: u32,
    placement_id: Option<u32>,
    columns: u16,
    rows: u16,
    multiplexer: MultiplexerKind,
) -> Result<String, InlineImageError> {
    let valid_id = validate_kitty_id(image_id)?;
    if columns == 0 || rows == 0 {
        return Err(InlineImageError::InvalidCellBounds { columns, rows });
    }
    let mut control = format!("a=p,q=2,C=1,i={valid_id}");
    if let Some(pid) = placement_id {
        let checked_placement = validate_kitty_id(pid)?;
        if write!(&mut control, ",p={checked_placement}").is_err() {
            return Err(InlineImageError::EncodingFailed(
                "failed formatting Kitty placement id".to_owned(),
            ));
        }
    }
    if write!(&mut control, ",c={columns},r={rows}").is_err() {
        return Err(InlineImageError::EncodingFailed(
            "failed formatting Kitty placement size".to_owned(),
        ));
    }
    Ok(wrap_for_multiplexer(
        &format!("\x1b_G{control}\x1b\\"),
        multiplexer,
    ))
}

/// Encode a Kitty delete command (`a=d,d=I,i=<id>,q=2`) freeing an image and all its placements.
pub fn encode_kitty_delete(
    image_id: u32,
    multiplexer: MultiplexerKind,
) -> Result<String, InlineImageError> {
    let valid_id = validate_kitty_id(image_id)?;
    Ok(wrap_for_multiplexer(
        &format!("\x1b_Ga=d,d=I,i={valid_id},q=2\x1b\\"),
        multiplexer,
    ))
}

/// Encode Kitty Unicode placeholder rows referencing a virtual placement (`U=1`).
pub fn encode_kitty_placeholder_rows(
    image_id: u32,
    placement_id: Option<u32>,
    columns: u16,
    rows: u16,
) -> Result<Vec<String>, InlineImageError> {
    let valid_id = validate_kitty_id(image_id)?;
    let max_cells = u16::try_from(PLACEHOLDER_DIACRITICS.len()).unwrap_or(u16::MAX);
    if columns == 0 || rows == 0 || columns > max_cells || rows > max_cells {
        return Err(InlineImageError::InvalidCellBounds { columns, rows });
    }

    let (img_r, img_g, img_b) = split_24bit_rgb(valid_id);
    let mut style = format!("\x1b[38;2;{img_r};{img_g};{img_b}m");
    if let Some(pid) = placement_id {
        let checked_placement = validate_kitty_id(pid)?;
        let (plc_r, plc_g, plc_b) = split_24bit_rgb(checked_placement);
        if write!(&mut style, "\x1b[58:2::{plc_r}:{plc_g}:{plc_b}m").is_err() {
            return Err(InlineImageError::EncodingFailed(
                "failed formatting Kitty underline placement style".to_owned(),
            ));
        }
    }

    let mut out = Vec::with_capacity(usize::from(rows));
    for row_idx in 0..usize::from(rows) {
        let Some(row_mark) = PLACEHOLDER_DIACRITICS
            .get(row_idx)
            .copied()
            .and_then(char::from_u32)
        else {
            return Err(InlineImageError::InvalidCellBounds { columns, rows });
        };
        let mut line = String::with_capacity(style.len() + usize::from(columns) * 8 + 8);
        line.push_str(&style);
        for col_idx in 0..usize::from(columns) {
            let Some(col_mark) = PLACEHOLDER_DIACRITICS
                .get(col_idx)
                .copied()
                .and_then(char::from_u32)
            else {
                return Err(InlineImageError::InvalidCellBounds { columns, rows });
            };
            line.push(KITTY_PLACEHOLDER_CHAR);
            line.push(row_mark);
            line.push(col_mark);
        }
        line.push_str("\x1b[39;59m");
        out.push(line);
    }
    Ok(out)
}

fn encode_chunked_apc(
    first_control: &str,
    base64_payload: &str,
    limits: &InlineImageLimits,
    multiplexer: MultiplexerKind,
) -> Result<(String, usize), InlineImageError> {
    let chunk_size = limits.max_kitty_chunk_bytes.max(64);
    let bytes = base64_payload.as_bytes();
    if bytes.len() <= chunk_size {
        let single = wrap_for_multiplexer(
            &format!("\x1b_G{first_control};{base64_payload}\x1b\\"),
            multiplexer,
        );
        if single.len() > limits.max_output_bytes {
            return Err(InlineImageError::OutputLimitExceeded {
                size: single.len(),
                limit: limits.max_output_bytes,
            });
        }
        return Ok((single, 1));
    }

    let total_chunks = bytes.len().div_ceil(chunk_size);
    let estimated_output = base64_payload
        .len()
        .saturating_add(total_chunks.saturating_mul(first_control.len().saturating_add(32)));
    if estimated_output > limits.max_output_bytes {
        return Err(InlineImageError::OutputLimitExceeded {
            size: estimated_output,
            limit: limits.max_output_bytes,
        });
    }

    let mut out = String::with_capacity(estimated_output);
    let mut chunk_count = 0usize;
    for (idx, slice) in bytes.chunks(chunk_size).enumerate() {
        let chunk_str = std::str::from_utf8(slice).map_err(|_| {
            InlineImageError::EncodingFailed("non-ASCII byte in Base64 payload".to_owned())
        })?;
        let more = u8::from(idx.saturating_add(1) < total_chunks);
        let raw_apc = if idx == 0 {
            format!("\x1b_G{first_control},m={more};{chunk_str}\x1b\\")
        } else {
            format!("\x1b_Gq=2,m={more};{chunk_str}\x1b\\")
        };
        let wrapped = wrap_for_multiplexer(&raw_apc, multiplexer);
        let projected =
            out.len()
                .checked_add(wrapped.len())
                .ok_or(InlineImageError::OutputLimitExceeded {
                    size: usize::MAX,
                    limit: limits.max_output_bytes,
                })?;
        if projected > limits.max_output_bytes {
            return Err(InlineImageError::OutputLimitExceeded {
                size: projected,
                limit: limits.max_output_bytes,
            });
        }
        out.push_str(&wrapped);
        chunk_count = chunk_count.saturating_add(1);
    }

    Ok((out, chunk_count))
}

const fn split_24bit_rgb(value: u32) -> (u8, u8, u8) {
    let red = ((value >> 16) & 0xff) as u8;
    let green = ((value >> 8) & 0xff) as u8;
    let blue = (value & 0xff) as u8;
    (red, green, blue)
}
