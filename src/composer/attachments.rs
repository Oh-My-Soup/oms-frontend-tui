//! Structured composer attachments (image, audio, file) rendered in the composer chip bar.

use oms_contracts::BlobRef;
use serde::{Deserialize, Serialize};

use crate::tsp::sanitize_single_line;

/// Maximum number of attachments allowed on a single composer draft (`CS-37`).
pub const MAX_COMPOSER_ATTACHMENTS: usize = 32;

/// Typed payload metadata for a composer attachment chip.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AttachmentKind {
    /// Image attachment (e.g. clipboard screenshot or dropped image file).
    Image {
        media_type: String,
        dimensions: Option<(u32, u32)>,
        byte_size: usize,
    },
    /// Audio attachment (e.g. voice clip or audio file).
    Audio {
        media_type: String,
        duration_ms: Option<u64>,
        byte_size: usize,
    },
    /// Workspace or external file attachment.
    File {
        path: String,
        byte_size: Option<usize>,
    },
}

/// An attachment chip bound to the current composer draft.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComposerAttachment {
    pub id: u64,
    pub label: String,
    pub kind: AttachmentKind,
    pub blob_ref: Option<BlobRef>,
}

impl ComposerAttachment {
    /// Construct an image attachment chip with sanitized label and media type.
    pub fn image(
        id: u64,
        label: impl AsRef<str>,
        media_type: impl AsRef<str>,
        dimensions: Option<(u32, u32)>,
        byte_size: usize,
        blob_ref: Option<BlobRef>,
    ) -> Self {
        Self {
            id,
            label: sanitize_single_line(label.as_ref()),
            kind: AttachmentKind::Image {
                media_type: sanitize_single_line(media_type.as_ref()),
                dimensions,
                byte_size,
            },
            blob_ref,
        }
    }

    /// Construct an audio attachment chip with sanitized label and media type.
    pub fn audio(
        id: u64,
        label: impl AsRef<str>,
        media_type: impl AsRef<str>,
        duration_ms: Option<u64>,
        byte_size: usize,
        blob_ref: Option<BlobRef>,
    ) -> Self {
        Self {
            id,
            label: sanitize_single_line(label.as_ref()),
            kind: AttachmentKind::Audio {
                media_type: sanitize_single_line(media_type.as_ref()),
                duration_ms,
                byte_size,
            },
            blob_ref,
        }
    }

    /// Construct a file attachment chip with sanitized label and path.
    pub fn file(
        id: u64,
        label: impl AsRef<str>,
        path: impl AsRef<str>,
        byte_size: Option<usize>,
        blob_ref: Option<BlobRef>,
    ) -> Self {
        Self {
            id,
            label: sanitize_single_line(label.as_ref()),
            kind: AttachmentKind::File {
                path: sanitize_single_line(path.as_ref()),
                byte_size,
            },
            blob_ref,
        }
    }

    /// Format a concise display chip for the composer attachment bar.
    pub fn display_chip(&self, ascii: bool) -> String {
        let icon = match &self.kind {
            AttachmentKind::Image { .. } => {
                if ascii {
                    "IMG"
                } else {
                    "🖼"
                }
            }
            AttachmentKind::Audio { .. } => {
                if ascii {
                    "AUD"
                } else {
                    "🎵"
                }
            }
            AttachmentKind::File { .. } => {
                if ascii {
                    "FILE"
                } else {
                    "📎"
                }
            }
        };
        let suffix = match &self.kind {
            AttachmentKind::Image {
                dimensions: Some((width, height)),
                byte_size,
                ..
            } => format!(" {width}x{height} · {}", format_byte_size(*byte_size)),
            AttachmentKind::Audio {
                duration_ms: Some(duration_ms),
                ..
            } => format!(" {:.1}s", duration_ms_to_secs(*duration_ms)),
            AttachmentKind::Image { byte_size, .. }
            | AttachmentKind::Audio { byte_size, .. }
            | AttachmentKind::File {
                byte_size: Some(byte_size),
                ..
            } => format!(" · {}", format_byte_size(*byte_size)),
            AttachmentKind::File {
                byte_size: None, ..
            } => String::new(),
        };
        // A deserialized attachment did not come through the constructors.
        format!("[{icon} {}{suffix}]", sanitize_single_line(&self.label))
    }
}

#[expect(
    clippy::cast_precision_loss,
    reason = "human-readable duration label in seconds"
)]
fn duration_ms_to_secs(duration_ms: u64) -> f64 {
    duration_ms as f64 / 1_000.0
}

/// Format a byte count into a compact human-readable label (`512B`, `12KB`, `3.4MB`).
#[expect(
    clippy::cast_precision_loss,
    reason = "human-readable byte size display"
)]
pub fn format_byte_size(bytes: usize) -> String {
    if bytes < 1_024 {
        format!("{bytes}B")
    } else if bytes < 1_024 * 1_024 {
        format!("{}KB", bytes / 1_024)
    } else {
        format!("{:.1}MB", bytes as f64 / (1_024.0 * 1_024.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attachment_chips_format_unicode_and_ascii_labels() {
        let img =
            ComposerAttachment::image(1, "shot.png", "image/png", Some((1280, 720)), 24_576, None);
        assert_eq!(img.display_chip(false), "[🖼 shot.png 1280x720 · 24KB]");
        assert_eq!(img.display_chip(true), "[IMG shot.png 1280x720 · 24KB]");

        let aud = ComposerAttachment::audio(2, "note.wav", "audio/wav", Some(3_500), 8_000, None);
        assert_eq!(aud.display_chip(false), "[🎵 note.wav 3.5s]");

        let file = ComposerAttachment::file(3, "lib.rs", "src/lib.rs", Some(512), None);
        assert_eq!(file.display_chip(false), "[📎 lib.rs · 512B]");
    }

    #[test]
    fn the_chip_of_a_deserialized_attachment_shows_no_control_sequences() {
        let mut file = ComposerAttachment::file(3, "lib.rs", "src/lib.rs", None, None);
        file.label = "lib\x1b]52;c;cHduZWQ=\x07.rs\n\u{202E}".to_owned();
        let json = serde_json::to_string(&file).unwrap();
        let restored: ComposerAttachment = serde_json::from_str(&json).unwrap();
        assert_eq!(restored.display_chip(true), "[FILE lib.rs]");
    }
}
