//! Opt-in pure-Rust terminal inline image encoders (`Kitty`, `ITerm2`, `Sixel`) with strict
//! pre-allocation dimension/pixel/payload caps (`CS-37`), aspect-ratio viewport anchoring, and
//! terminal escape sanitization on filenames and IDs (`CS-55`).

mod iterm2;
mod kitty;
mod sixel;
mod viewport;

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use self::{
    kitty::{
        KITTY_PLACEHOLDER_CHAR, encode_kitty_delete, encode_kitty_place,
        encode_kitty_placeholder_rows,
    },
    viewport::{
        CellPixelSize, DEFAULT_CELL_PIXEL_SIZE, FittedImageBox, ImageFitBounds,
        InlineImageViewport, RESERVED_IMAGE_ROW, anchored_rise, row_holds_image,
    },
};
use crate::{
    base64_codec::encoded_len,
    notifications::wrap_tmux_passthrough,
    terminal_caps::{MultiplexerKind, TerminalCapabilities},
    theme::RgbColor,
    tsp::{is_unicode_bidi_control, sanitize_single_line},
};

/// Largest 24-bit Kitty graphics image or placement identifier (`0x00ff_ffff`).
pub const KITTY_MAX_ID: u32 = 0x00ff_ffff;

/// Default Kitty graphics transmission chunk size in Base64 bytes.
pub const DEFAULT_KITTY_CHUNK_BYTES: usize = 4_096;

/// Hard ceiling on image width or height in pixels (`CS-37`).
pub const MAX_IMAGE_DIMENSION_PX: u32 = 8_192;

/// Hard ceiling on total decoded pixels per image (`CS-37`).
pub const MAX_IMAGE_TOTAL_PIXELS: u64 = 33_554_432;

/// Hard ceiling on raw image payload bytes accepted for encoding (`CS-37`).
pub const MAX_IMAGE_PAYLOAD_BYTES: usize = 16 * 1024 * 1024;

/// Hard ceiling on encoded escape-sequence output bytes (`CS-37`).
pub const MAX_IMAGE_OUTPUT_BYTES: usize = 32 * 1024 * 1024;

/// Hard ceiling on sanitized filename length in bytes (`CS-37`).
pub const MAX_IMAGE_FILENAME_BYTES: usize = 1_024;

/// Supported terminal inline image graphics protocols.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InlineImageProtocol {
    /// Kitty graphics protocol (`ESC _G ... ESC \`).
    Kitty,
    /// iTerm2 OSC 1337 inline image protocol (`ESC ]1337;File=... BEL`).
    ITerm2,
    /// DEC Sixel DCS raster graphics protocol (`ESC P...q... ESC \`).
    Sixel,
}

impl InlineImageProtocol {
    /// Infer the preferred inline image protocol from probed [`TerminalCapabilities`], if any.
    pub fn detect(caps: &TerminalCapabilities) -> Option<Self> {
        match caps.terminal_name.to_ascii_lowercase().as_str() {
            "kitty" | "ghostty" | "tern" => Some(Self::Kitty),
            "iterm2" | "wezterm" => Some(Self::ITerm2),
            "foot" | "mlterm" | "xterm" => Some(Self::Sixel),
            _ => None,
        }
    }

    /// Canonical lowercase protocol identifier.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Kitty => "kitty",
            Self::ITerm2 => "iterm2",
            Self::Sixel => "sixel",
        }
    }
}

/// Pre-allocation dimension, pixel, payload, and output safety limits (`CS-37`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InlineImageLimits {
    pub max_width_px: u32,
    pub max_height_px: u32,
    pub max_total_pixels: u64,
    pub max_payload_bytes: usize,
    pub max_output_bytes: usize,
    pub max_kitty_chunk_bytes: usize,
    pub max_filename_bytes: usize,
}

impl Default for InlineImageLimits {
    fn default() -> Self {
        Self {
            max_width_px: 4_096,
            max_height_px: 4_096,
            max_total_pixels: 16_777_216,
            max_payload_bytes: 8 * 1024 * 1024,
            max_output_bytes: 16 * 1024 * 1024,
            max_kitty_chunk_bytes: DEFAULT_KITTY_CHUNK_BYTES,
            max_filename_bytes: 256,
        }
    }
}

impl InlineImageLimits {
    /// Clamp every field into safe positive ceilings (`CS-37`).
    pub const fn sanitized(self) -> Self {
        Self {
            max_width_px: clamp_u32(self.max_width_px, 1, MAX_IMAGE_DIMENSION_PX),
            max_height_px: clamp_u32(self.max_height_px, 1, MAX_IMAGE_DIMENSION_PX),
            max_total_pixels: clamp_u64(self.max_total_pixels, 1, MAX_IMAGE_TOTAL_PIXELS),
            max_payload_bytes: clamp_usize(self.max_payload_bytes, 1, MAX_IMAGE_PAYLOAD_BYTES),
            max_output_bytes: clamp_usize(self.max_output_bytes, 64, MAX_IMAGE_OUTPUT_BYTES),
            max_kitty_chunk_bytes: clamp_usize(
                self.max_kitty_chunk_bytes,
                64,
                DEFAULT_KITTY_CHUNK_BYTES,
            ),
            max_filename_bytes: clamp_usize(self.max_filename_bytes, 1, MAX_IMAGE_FILENAME_BYTES),
        }
    }

    /// Validate pixel dimensions and total pixel count prior to allocation (`CS-37`).
    pub fn validate_dimensions(&self, width: u32, height: u32) -> Result<u64, InlineImageError> {
        if width == 0 || height == 0 {
            return Err(InlineImageError::ZeroDimensions { width, height });
        }
        if width > self.max_width_px || height > self.max_height_px {
            return Err(InlineImageError::DimensionsExceeded {
                width,
                height,
                max_width: self.max_width_px,
                max_height: self.max_height_px,
            });
        }
        let pixels = u64::from(width).checked_mul(u64::from(height)).ok_or(
            InlineImageError::PixelCountExceeded {
                pixels: u64::MAX,
                max_pixels: self.max_total_pixels,
            },
        )?;
        if pixels > self.max_total_pixels {
            return Err(InlineImageError::PixelCountExceeded {
                pixels,
                max_pixels: self.max_total_pixels,
            });
        }
        Ok(pixels)
    }

    /// Validate an encoded binary image payload and its Base64 expansion prior to allocation (`CS-37`).
    pub fn validate_payload(&self, payload_bytes: usize) -> Result<(), InlineImageError> {
        if payload_bytes == 0 {
            return Err(InlineImageError::EmptyPayload);
        }
        if payload_bytes > self.max_payload_bytes {
            return Err(InlineImageError::PayloadTooLarge {
                size: payload_bytes,
                limit: self.max_payload_bytes,
            });
        }
        let b64_len = encoded_len(payload_bytes).ok_or(InlineImageError::OutputLimitExceeded {
            size: usize::MAX,
            limit: self.max_output_bytes,
        })?;
        if b64_len > self.max_output_bytes {
            return Err(InlineImageError::OutputLimitExceeded {
                size: b64_len,
                limit: self.max_output_bytes,
            });
        }
        Ok(())
    }

    /// Validate RGBA8888 buffer dimensions, pixel cap, exact `width * height * 4` byte length,
    /// and payload byte cap prior to allocation (`CS-37`).
    pub fn validate_rgba(
        &self,
        width: u32,
        height: u32,
        rgba_len: usize,
    ) -> Result<(), InlineImageError> {
        let pixels = self.validate_dimensions(width, height)?;
        let expected_u64 = pixels
            .checked_mul(4)
            .ok_or(InlineImageError::PayloadTooLarge {
                size: rgba_len,
                limit: self.max_payload_bytes,
            })?;
        let expected_bytes =
            usize::try_from(expected_u64).map_err(|_| InlineImageError::PayloadTooLarge {
                size: rgba_len,
                limit: self.max_payload_bytes,
            })?;
        if expected_bytes > self.max_payload_bytes || rgba_len > self.max_payload_bytes {
            return Err(InlineImageError::PayloadTooLarge {
                size: rgba_len.max(expected_bytes),
                limit: self.max_payload_bytes,
            });
        }
        if rgba_len != expected_bytes {
            return Err(InlineImageError::RgbaLengthMismatch {
                expected: expected_bytes,
                actual: rgba_len,
            });
        }
        Ok(())
    }
}

/// Typed error enum returned by inline image encoders and viewport fitting.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum InlineImageError {
    #[error("image dimensions must be non-zero (received {width}x{height})")]
    ZeroDimensions { width: u32, height: u32 },

    #[error("image dimensions {width}x{height} exceed limit {max_width}x{max_height}")]
    DimensionsExceeded {
        width: u32,
        height: u32,
        max_width: u32,
        max_height: u32,
    },

    #[error("image pixel count {pixels} exceeds limit {max_pixels}")]
    PixelCountExceeded { pixels: u64, max_pixels: u64 },

    #[error("image payload must not be empty")]
    EmptyPayload,

    #[error("image payload size {size} bytes exceeds limit {limit} bytes")]
    PayloadTooLarge { size: usize, limit: usize },

    #[error("encoded image output size {size} bytes exceeds limit {limit} bytes")]
    OutputLimitExceeded { size: usize, limit: usize },

    #[error(
        "RGBA byte buffer length mismatch (expected {expected} bytes, received {actual} bytes)"
    )]
    RgbaLengthMismatch { expected: usize, actual: usize },

    #[error("invalid Kitty image/placement ID {id} (valid range: 1..={max})")]
    InvalidImageId { id: u32, max: u32 },

    #[error("cell bounds must be non-zero and within protocol limits ({columns}x{rows})")]
    InvalidCellBounds { columns: u16, rows: u16 },

    #[error("Sixel encoder requires RGBA pixel input rather than pre-encoded binary data")]
    UnsupportedInputForProtocol,

    #[error("inline image encoding failed: {0}")]
    EncodingFailed(String),
}

/// Source image payload passed to [`InlineImageEncoder::encode`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InlineImageSource<'a> {
    /// Pre-encoded PNG (or iTerm2-compatible raster) bytes with known pixel dimensions.
    Png {
        bytes: &'a [u8],
        width_px: u32,
        height_px: u32,
    },
    /// Raw RGBA8888 pixel buffer (`width_px * height_px * 4` bytes).
    Rgba {
        bytes: &'a [u8],
        width_px: u32,
        height_px: u32,
    },
}

impl InlineImageSource<'_> {
    /// Source image dimensions in pixels.
    pub const fn dimensions_px(&self) -> (u32, u32) {
        match *self {
            Self::Png {
                width_px,
                height_px,
                ..
            }
            | Self::Rgba {
                width_px,
                height_px,
                ..
            } => (width_px, height_px),
        }
    }
}

/// Unified encoding request combining protocol, source pixels/bytes, optional metadata, and viewport fit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InlineImageRequest<'a> {
    pub protocol: InlineImageProtocol,
    pub source: InlineImageSource<'a>,
    pub image_id: u32,
    pub filename: Option<&'a str>,
    pub bounds: ImageFitBounds,
    pub background: RgbColor,
}

/// Result of encoding an inline terminal image with its fitted cell dimensions and anchored rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodedInlineImage {
    pub protocol: InlineImageProtocol,
    pub sequence: String,
    pub chunk_count: usize,
    pub fitted_box: FittedImageBox,
    pub anchored_rows: Vec<String>,
    pub sanitized_filename: Option<String>,
}

/// Pure-Rust inline image encoder supporting Kitty APC, iTerm2 OSC 1337, and Sixel DCS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InlineImageEncoder {
    limits: InlineImageLimits,
    multiplexer: MultiplexerKind,
}

impl Default for InlineImageEncoder {
    fn default() -> Self {
        Self::new(InlineImageLimits::default())
    }
}

impl InlineImageEncoder {
    /// Construct an encoder enforcing `limits` (`CS-37`).
    pub const fn new(limits: InlineImageLimits) -> Self {
        Self {
            limits: limits.sanitized(),
            multiplexer: MultiplexerKind::None,
        }
    }

    /// Configure terminal multiplexer passthrough wrapping (e.g., tmux DCS passthrough).
    pub const fn with_multiplexer(mut self, multiplexer: MultiplexerKind) -> Self {
        self.multiplexer = multiplexer;
        self
    }

    /// Active pre-allocation safety limits.
    pub const fn limits(&self) -> InlineImageLimits {
        self.limits
    }

    /// Active multiplexer passthrough setting.
    pub const fn multiplexer(&self) -> MultiplexerKind {
        self.multiplexer
    }

    /// Encode PNG bytes into a chunked Kitty graphics APC sequence.
    pub fn encode_kitty_png(
        &self,
        png_bytes: &[u8],
        image_id: u32,
        columns: u16,
        rows: u16,
    ) -> Result<(String, usize), InlineImageError> {
        kitty::encode_kitty_png(
            png_bytes,
            image_id,
            columns,
            rows,
            &self.limits,
            self.multiplexer,
        )
    }

    /// Encode RGBA8888 pixels into a chunked Kitty graphics APC sequence (`f=32`).
    pub fn encode_kitty_rgba(
        &self,
        rgba: &[u8],
        width: u32,
        height: u32,
        image_id: u32,
        columns: u16,
        rows: u16,
    ) -> Result<(String, usize), InlineImageError> {
        let params = kitty::KittyRgbaParams {
            rgba,
            width,
            height,
            image_id,
            columns,
            rows,
        };
        kitty::encode_kitty_rgba(&params, &self.limits, self.multiplexer)
    }

    /// Encode image bytes into an iTerm2 OSC 1337 sequence with sanitized `name=` metadata.
    pub fn encode_iterm2(
        &self,
        payload_bytes: &[u8],
        filename: Option<&str>,
        columns: u16,
        rows: u16,
    ) -> Result<String, InlineImageError> {
        iterm2::encode_iterm2(
            payload_bytes,
            filename,
            columns,
            rows,
            &self.limits,
            self.multiplexer,
        )
    }

    /// Encode RGBA8888 pixels into a pure-Rust Sixel DCS sequence.
    pub fn encode_sixel_rgba(
        &self,
        rgba: &[u8],
        width: u32,
        height: u32,
        background: RgbColor,
    ) -> Result<String, InlineImageError> {
        sixel::encode_sixel_rgba(
            rgba,
            width,
            height,
            background,
            &self.limits,
            self.multiplexer,
        )
    }

    /// Fit and encode `request` against `viewport`, returning both the raw protocol sequence and
    /// cursor-anchored terminal rows ready for viewport compositing.
    pub fn encode(
        &self,
        request: &InlineImageRequest<'_>,
        viewport: &InlineImageViewport,
    ) -> Result<EncodedInlineImage, InlineImageError> {
        let (width_px, height_px) = request.source.dimensions_px();
        let fitted_box = viewport.fit_image(width_px, height_px, request.bounds, &self.limits)?;
        let sanitized_filename = request
            .filename
            .map(|raw| sanitize_image_filename(raw, self.limits.max_filename_bytes))
            .filter(|name| !name.is_empty());

        let (sequence, chunk_count) = match (request.protocol, request.source) {
            (InlineImageProtocol::Kitty, InlineImageSource::Png { bytes, .. }) => {
                self.encode_kitty_png(bytes, request.image_id, fitted_box.columns, fitted_box.rows)?
            }
            (
                InlineImageProtocol::Kitty,
                InlineImageSource::Rgba {
                    bytes,
                    width_px,
                    height_px,
                },
            ) => self.encode_kitty_rgba(
                bytes,
                width_px,
                height_px,
                request.image_id,
                fitted_box.columns,
                fitted_box.rows,
            )?,
            (InlineImageProtocol::ITerm2, InlineImageSource::Png { bytes, .. }) => {
                let seq = self.encode_iterm2(
                    bytes,
                    sanitized_filename.as_deref(),
                    fitted_box.columns,
                    fitted_box.rows,
                )?;
                (seq, 1)
            }
            (
                InlineImageProtocol::Sixel,
                InlineImageSource::Rgba {
                    bytes,
                    width_px,
                    height_px,
                },
            ) => {
                self.limits
                    .validate_rgba(width_px, height_px, bytes.len())?;
                let seq = if width_px == fitted_box.width_px && height_px == fitted_box.height_px {
                    self.encode_sixel_rgba(bytes, width_px, height_px, request.background)?
                } else {
                    let resampled = sixel::resample_rgba(
                        bytes,
                        width_px,
                        height_px,
                        fitted_box.width_px,
                        fitted_box.height_px,
                        &self.limits,
                    )?;
                    self.encode_sixel_rgba(
                        &resampled,
                        fitted_box.width_px,
                        fitted_box.height_px,
                        request.background,
                    )?
                };
                (seq, 1)
            }
            (InlineImageProtocol::ITerm2, InlineImageSource::Rgba { .. })
            | (InlineImageProtocol::Sixel, InlineImageSource::Png { .. }) => {
                return Err(InlineImageError::UnsupportedInputForProtocol);
            }
        };

        let anchored_rows = viewport.anchor_rows(&sequence, fitted_box.rows);
        Ok(EncodedInlineImage {
            protocol: request.protocol,
            sequence,
            chunk_count,
            fitted_box,
            anchored_rows,
            sanitized_filename,
        })
    }
}

/// Sanitize an untrusted image filename against terminal escape sequences, control characters,
/// path separators, OSC delimiters, and Unicode Bidi overrides (`CS-55`, `CS-37`).
pub fn sanitize_image_filename(raw: &str, max_bytes: usize) -> String {
    let cap = max_bytes.clamp(1, MAX_IMAGE_FILENAME_BYTES);
    let cleaned = sanitize_single_line(raw);
    let filtered: String = cleaned
        .chars()
        .filter(|&ch| {
            !ch.is_control()
                && !is_unicode_bidi_control(ch)
                && !matches!(
                    ch,
                    '/' | '\\' | ';' | ':' | '=' | '"' | '\'' | '\x1b' | '\x07'
                )
        })
        .collect();
    truncate_utf8(filtered.trim(), cap)
}

/// Sanitize an untrusted image identifier label to safe ASCII `[A-Za-z0-9_.-]` (`CS-55`).
pub fn sanitize_image_id_label(raw: &str) -> String {
    let cleaned = sanitize_single_line(raw);
    cleaned
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-'))
        .take(64)
        .collect()
}

pub(crate) fn wrap_for_multiplexer(sequence: &str, multiplexer: MultiplexerKind) -> String {
    match multiplexer {
        MultiplexerKind::Tmux => wrap_tmux_passthrough(sequence),
        MultiplexerKind::None | MultiplexerKind::Screen | MultiplexerKind::Zellij => {
            sequence.to_owned()
        }
    }
}

fn truncate_utf8(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end = end.saturating_sub(1);
    }
    text.get(..end).unwrap_or("").to_owned()
}

const fn clamp_u32(value: u32, min_val: u32, max_val: u32) -> u32 {
    if value < min_val {
        min_val
    } else if value > max_val {
        max_val
    } else {
        value
    }
}

const fn clamp_u64(value: u64, min_val: u64, max_val: u64) -> u64 {
    if value < min_val {
        min_val
    } else if value > max_val {
        max_val
    } else {
        value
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
