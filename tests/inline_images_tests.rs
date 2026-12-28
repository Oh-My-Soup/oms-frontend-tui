//! Integration tests for opt-in inline terminal image encoding (`Kitty`, `ITerm2`, `Sixel`),
//! pre-allocation dimension/pixel/payload caps (`CS-37`), filename sanitization (`CS-55`), and
//! aspect-ratio viewport anchoring.

#![cfg(feature = "tui-inline-images")]

use oms_frontend_tui::{
    CellPixelSize, ImageFitBounds, InlineImageEncoder, InlineImageError, InlineImageLimits,
    InlineImageProtocol, InlineImageRequest, InlineImageSource, InlineImageViewport, KITTY_MAX_ID,
    KITTY_PLACEHOLDER_CHAR, MultiplexerKind, RESERVED_IMAGE_ROW, RgbColor, anchored_rise,
    encode_kitty_delete, encode_kitty_place, encode_kitty_placeholder_rows, row_holds_image,
    sanitize_image_filename, sanitize_image_id_label,
};

#[test]
fn kitty_encoder_chunks_large_payload_within_4096_byte_limit() {
    let payload = vec![0xab_u8; 7_500];
    let encoder = InlineImageEncoder::default();

    let (sequence, chunk_count) = encoder
        .encode_kitty_png(&payload, 42, 20, 10)
        .expect("kitty encoding succeeds");

    assert_eq!(chunk_count, 3);
    assert!(sequence.starts_with("\x1b_Ga=T,f=100,q=2,C=1,i=42,c=20,r=10,m=1;"));
    assert!(sequence.contains("\x1b_Gq=2,m=1;"));
    assert!(sequence.contains("\x1b_Gq=2,m=0;"));
    assert!(sequence.ends_with("\x1b\\"));

    for segment in sequence.split("\x1b\\").filter(|seg| !seg.is_empty()) {
        let (_, b64_part) = segment
            .split_once(';')
            .expect("each kitty chunk has control and payload separated by semicolon");
        assert!(b64_part.len() <= 4_096);
    }
}

#[test]
fn kitty_rgba_place_delete_and_placeholder_rows_follow_protocol_framing() {
    let rgba = vec![
        255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255,
    ];
    let encoder = InlineImageEncoder::default().with_multiplexer(MultiplexerKind::Tmux);

    let (seq, chunks) = encoder
        .encode_kitty_rgba(&rgba, 2, 2, 7, 4, 2)
        .expect("kitty RGBA encodes");
    assert_eq!(chunks, 1);
    assert!(seq.starts_with("\x1bPtmux;\x1b\x1b_Ga=T,f=32,s=2,v=2,q=2,C=1,i=7,c=4,r=2;"));
    assert!(seq.ends_with("\x1b\x1b\\\x1b\\"));

    let place = encode_kitty_place(7, Some(3), 4, 2, MultiplexerKind::None).expect("place");
    assert_eq!(place, "\x1b_Ga=p,q=2,C=1,i=7,p=3,c=4,r=2\x1b\\");

    let delete = encode_kitty_delete(7, MultiplexerKind::None).expect("delete");
    assert_eq!(delete, "\x1b_Ga=d,d=I,i=7,q=2\x1b\\");

    let rows = encode_kitty_placeholder_rows(7, Some(3), 3, 2).expect("placeholder rows");
    assert_eq!(rows.len(), 2);
    assert!(rows[0].contains(KITTY_PLACEHOLDER_CHAR));
    assert!(rows[0].starts_with("\x1b[38;2;0;0;7m\x1b[58:2::0:0:3m"));
    assert!(rows[0].ends_with("\x1b[39;59m"));
}

#[test]
fn iterm2_encoder_sanitizes_malicious_filenames_and_emits_osc_1337() {
    let encoder = InlineImageEncoder::default();
    let malicious_name = "../../evil\x1b]52;c;YmFk\x07;\u{202E}photo=1:2.png";
    let clean = sanitize_image_filename(malicious_name, 128);
    assert!(!clean.contains('\x1b'));
    assert!(!clean.contains('\x07'));
    assert!(!clean.contains('/'));
    assert!(!clean.contains(';'));
    assert!(!clean.contains(':'));
    assert!(!clean.contains('='));
    assert!(!clean.contains('\u{202E}'));

    let seq = encoder
        .encode_iterm2(b"PNGDATA", Some(malicious_name), 16, 8)
        .expect("iterm2 encodes");
    assert!(seq.starts_with(
        "\x1b]1337;File=inline=1;size=7;width=16;height=8;preserveAspectRatio=1;name="
    ));
    assert!(seq.ends_with(":UE5HREFUQQ==\x07"));
    // Exactly one ESC (the OSC introducer) and one BEL (the OSC terminator).
    assert_eq!(seq.matches('\x1b').count(), 1);
    assert_eq!(seq.matches('\x07').count(), 1);

    let clean_label = sanitize_image_id_label("img\x1b[31m_01/bad;name");
    assert_eq!(clean_label, "img_01badname");
}

#[test]
fn sixel_encoder_handles_transparency_exact_palette_and_median_cut_quantization() {
    let encoder = InlineImageEncoder::default();

    // 1. All-transparent 8x6 band emits width-preserving transparent row for multiplexers.
    let transparent = vec![0_u8; 8 * 6 * 4];
    let sixel_transparent = encoder
        .encode_sixel_rgba(&transparent, 8, 6, RgbColor::new(0, 0, 0))
        .expect("transparent sixel");
    assert!(sixel_transparent.starts_with("\x1bP9;1;0q\"1;1;8;6"));
    assert!(sixel_transparent.contains("!8?$"));
    assert!(sixel_transparent.ends_with("-\x1b\\"));

    // 2. Semi-transparent foreground pixel blends over background RGB.
    let blended_rgba = [255_u8, 0, 0, 128, 0, 0, 255, 255];
    let sixel_blended = encoder
        .encode_sixel_rgba(&blended_rgba, 2, 1, RgbColor::new(0, 255, 0))
        .expect("blended sixel");
    assert!(sixel_blended.starts_with("\x1bP9;1;0q\"1;1;2;1#0;2;"));
    assert!(sixel_blended.ends_with("-\x1b\\"));

    // 3. >256 unique colors triggers bounded 256-color median-cut quantization.
    let width = 32_u32;
    let height = 16_u32;
    let mut gradient = Vec::with_capacity((width * height * 4) as usize);
    for row in 0..height {
        for col in 0..width {
            gradient.push(u8::try_from((col * 8) & 0xff).expect("fits u8"));
            gradient.push(u8::try_from((row * 16) & 0xff).expect("fits u8"));
            gradient.push(u8::try_from(((col + row) * 5) & 0xff).expect("fits u8"));
            gradient.push(255);
        }
    }
    let sixel_quantized = encoder
        .encode_sixel_rgba(&gradient, width, height, RgbColor::new(16, 16, 16))
        .expect("quantized sixel");
    assert!(sixel_quantized.starts_with("\x1bP9;1;0q\"1;1;32;16"));
    assert!(sixel_quantized.ends_with("-\x1b\\"));
    assert!(!sixel_quantized.contains("#256;"));
}

#[test]
fn inline_image_limits_reject_oversized_dimensions_pixels_payload_and_bad_ids_before_allocation() {
    let tight = InlineImageLimits {
        max_width_px: 128,
        max_height_px: 128,
        max_total_pixels: 4_096,
        max_payload_bytes: 2_048,
        max_output_bytes: 4_096,
        max_kitty_chunk_bytes: 256,
        max_filename_bytes: 32,
    };
    let encoder = InlineImageEncoder::new(tight);
    let viewport = InlineImageViewport::new(CellPixelSize::new(9, 18), 80, 24);

    assert_eq!(
        tight.validate_dimensions(0, 10),
        Err(InlineImageError::ZeroDimensions {
            width: 0,
            height: 10
        })
    );
    assert_eq!(
        tight.validate_dimensions(200, 10),
        Err(InlineImageError::DimensionsExceeded {
            width: 200,
            height: 10,
            max_width: 128,
            max_height: 128,
        })
    );
    assert_eq!(
        tight.validate_dimensions(100, 100),
        Err(InlineImageError::PixelCountExceeded {
            pixels: 10_000,
            max_pixels: 4_096,
        })
    );
    assert!(matches!(
        encoder.encode_kitty_png(&vec![1_u8; 2_049], 1, 10, 5),
        Err(InlineImageError::PayloadTooLarge {
            size: 2_049,
            limit: 2_048
        })
    ));
    assert!(matches!(
        encoder.encode_kitty_png(b"abc", 0, 10, 5),
        Err(InlineImageError::InvalidImageId {
            id: 0,
            max: KITTY_MAX_ID
        })
    ));
    assert!(matches!(
        encoder.encode_kitty_png(b"abc", KITTY_MAX_ID + 1, 10, 5),
        Err(InlineImageError::InvalidImageId { .. })
    ));
    assert!(matches!(
        encoder.encode_sixel_rgba(&[0_u8; 12], 2, 2, RgbColor::new(0, 0, 0)),
        Err(InlineImageError::RgbaLengthMismatch {
            expected: 16,
            actual: 12
        })
    ));

    // Unified dispatch rejects mismatched payload kind cleanly.
    let bad_request = InlineImageRequest {
        protocol: InlineImageProtocol::Sixel,
        source: InlineImageSource::Png {
            bytes: b"png",
            width_px: 10,
            height_px: 10,
        },
        image_id: 1,
        filename: None,
        bounds: ImageFitBounds::default(),
        background: RgbColor::new(0, 0, 0),
    };
    assert_eq!(
        encoder.encode(&bad_request, &viewport),
        Err(InlineImageError::UnsupportedInputForProtocol)
    );
}

#[test]
fn viewport_preserves_aspect_ratio_anchors_rows_clips_scrolled_images_and_tracks_damage() {
    let viewport = InlineImageViewport::new(CellPixelSize::new(9, 18), 40, 20);
    let limits = InlineImageLimits::default();

    let fitted = viewport
        .fit_image(
            360,
            180,
            ImageFitBounds {
                max_columns: Some(20),
                max_rows: Some(10),
            },
            &limits,
        )
        .expect("fits image");
    assert_eq!(fitted.columns, 20);
    assert_eq!(fitted.rows, 5);
    assert_eq!(fitted.width_px, 180);
    assert_eq!(fitted.height_px, 90);

    let anchored = viewport.anchor_rows("\x1b_Ga=T,f=100;AA==\x1b\\", 4);
    assert_eq!(anchored.len(), 4);
    assert_eq!(anchored[0], RESERVED_IMAGE_ROW);
    assert_eq!(anchored[2], RESERVED_IMAGE_ROW);
    assert!(anchored[3].starts_with("\x1b7\x1b[3A"));
    assert!(anchored[3].ends_with("\x1b8"));
    assert_eq!(anchored_rise(&anchored[3]), Some(3));
    assert!(row_holds_image(&anchored[0]));
    assert!(row_holds_image(&anchored[3]));

    // Clipping rows starting at row 2 cuts off rows 0..2 of the anchored image, so row 3 drops it.
    let clipped = viewport.clip_visible_rows(&anchored, 2, 4, 0);
    assert_eq!(clipped.len(), 2);
    assert_eq!(clipped[1], RESERVED_IMAGE_ROW);

    // Changing one reserved row above an anchored image marks the anchor row damaged too.
    let mut modified = anchored.clone();
    modified[1] = "overlay text".to_owned();
    let damage = viewport.raster_damage(&anchored, &modified);
    assert_eq!(damage, vec![false, true, false, true]);
}

#[test]
fn kitty_rgba_rejects_output_limit_pre_allocation_and_integer_fit_handles_portrait_aspects() {
    let tight = InlineImageLimits {
        max_width_px: 64,
        max_height_px: 64,
        max_total_pixels: 4_096,
        max_payload_bytes: 1_024,
        max_output_bytes: 100,
        max_kitty_chunk_bytes: 64,
        max_filename_bytes: 32,
    };
    let encoder = InlineImageEncoder::new(tight);
    // 5x5 RGBA = 100 raw bytes (<= max_payload_bytes), Base64 = 136 bytes (> max_output_bytes 100).
    let rgba = vec![255_u8; 5 * 5 * 4];
    assert!(matches!(
        encoder.encode_kitty_rgba(&rgba, 5, 5, 1, 2, 1),
        Err(InlineImageError::OutputLimitExceeded {
            size: 136,
            limit: 100
        })
    ));

    // Height-constrained tall portrait and ultra-narrow images fit cleanly with exact integer math.
    let viewport = InlineImageViewport::new(CellPixelSize::new(9, 18), 40, 10);
    let limits = InlineImageLimits::default();
    let portrait = viewport
        .fit_image(
            90,
            360,
            ImageFitBounds {
                max_columns: Some(40),
                max_rows: Some(10),
            },
            &limits,
        )
        .expect("portrait fits");
    assert_eq!(portrait.columns, 5);
    assert_eq!(portrait.rows, 10);
    assert_eq!(portrait.width_px, 45);
    assert_eq!(portrait.height_px, 180);

    let sliver = viewport
        .fit_image(
            2,
            360,
            ImageFitBounds {
                max_columns: Some(40),
                max_rows: Some(10),
            },
            &limits,
        )
        .expect("sliver fits");
    assert_eq!(sliver.columns, 1);
    assert_eq!(sliver.rows, 10);
    assert_eq!(sliver.width_px, 1);
    assert_eq!(sliver.height_px, 180);
}

#[test]
fn sixel_unified_encode_resamples_to_fitted_pixel_geometry_matching_reserved_rows() {
    let viewport = InlineImageViewport::new(CellPixelSize::new(9, 18), 40, 20);
    let encoder = InlineImageEncoder::default();

    // 1. Landscape downscale: 360x180 -> fits 20x5 cells (180x90 px). Left half red, right half blue.
    let src_w = 360_u32;
    let src_h = 180_u32;
    let mut split_rgba = Vec::with_capacity((src_w * src_h * 4) as usize);
    for _row in 0..src_h {
        for col in 0..src_w {
            if col < src_w / 2 {
                split_rgba.extend_from_slice(&[255, 0, 0, 255]);
            } else {
                split_rgba.extend_from_slice(&[0, 0, 255, 255]);
            }
        }
    }

    let request = InlineImageRequest {
        protocol: InlineImageProtocol::Sixel,
        source: InlineImageSource::Rgba {
            bytes: &split_rgba,
            width_px: src_w,
            height_px: src_h,
        },
        image_id: 1,
        filename: None,
        bounds: ImageFitBounds {
            max_columns: Some(20),
            max_rows: Some(10),
        },
        background: RgbColor::new(0, 0, 0),
    };
    let result = encoder
        .encode(&request, &viewport)
        .expect("sixel encodes fitted dimensions");

    assert_eq!(result.fitted_box.columns, 20);
    assert_eq!(result.fitted_box.rows, 5);
    assert_eq!(result.fitted_box.width_px, 180);
    assert_eq!(result.fitted_box.height_px, 90);
    assert_eq!(result.anchored_rows.len(), 5);
    assert!(
        result.sequence.starts_with("\x1bP9;1;0q\"1;1;180;90"),
        "Sixel raster header must match fitted 180x90 pixels, got prefix: {:?}",
        result.sequence.get(..32).unwrap_or(&result.sequence)
    );
    assert!(!result.sequence.starts_with("\x1bP9;1;0q\"1;1;360;180"));
    assert!(result.sequence.contains(";2;100;0;0"));
    assert!(result.sequence.contains(";2;0;0;100"));

    // 90 px tall -> 15 sixel 6-pixel bands (never exceeds 5 reserved rows * 18 px = 90 px).
    let band_count = result.sequence.matches('-').count();
    assert_eq!(band_count, 15);
    assert!(band_count * 6 <= usize::from(result.fitted_box.rows) * 18);

    // 2. Portrait downscale: 90x360 -> fits 5x10 cells (45x180 px -> 30 sixel bands).
    let portrait_rgba = [0_u8, 200, 50, 255].repeat(90 * 360);
    let portrait_req = InlineImageRequest {
        protocol: InlineImageProtocol::Sixel,
        source: InlineImageSource::Rgba {
            bytes: &portrait_rgba,
            width_px: 90,
            height_px: 360,
        },
        image_id: 2,
        filename: None,
        bounds: ImageFitBounds {
            max_columns: Some(40),
            max_rows: Some(10),
        },
        background: RgbColor::new(0, 0, 0),
    };
    let portrait_encoded = encoder
        .encode(&portrait_req, &viewport)
        .expect("portrait sixel downscales cleanly");
    assert_eq!(portrait_encoded.fitted_box.columns, 5);
    assert_eq!(portrait_encoded.fitted_box.rows, 10);
    assert_eq!(portrait_encoded.fitted_box.width_px, 45);
    assert_eq!(portrait_encoded.fitted_box.height_px, 180);
    assert_eq!(portrait_encoded.anchored_rows.len(), 10);
    assert!(
        portrait_encoded
            .sequence
            .starts_with("\x1bP9;1;0q\"1;1;45;180")
    );
    assert_eq!(portrait_encoded.sequence.matches('-').count(), 30);

    // 3. Tight limits reject fitted target dimensions exceeding caps before resampling allocation.
    let tight = InlineImageLimits {
        max_width_px: 64,
        max_height_px: 64,
        max_total_pixels: 4_096,
        max_payload_bytes: 16_384,
        max_output_bytes: 32_768,
        max_kitty_chunk_bytes: 256,
        max_filename_bytes: 32,
    };
    let tight_encoder = InlineImageEncoder::new(tight);
    let small_rgba = vec![255_u8; 16 * 16 * 4];
    let oversize_fit_req = InlineImageRequest {
        protocol: InlineImageProtocol::Sixel,
        source: InlineImageSource::Rgba {
            bytes: &small_rgba,
            width_px: 16,
            height_px: 16,
        },
        image_id: 3,
        filename: None,
        bounds: ImageFitBounds {
            max_columns: Some(20),
            max_rows: Some(10),
        },
        background: RgbColor::new(0, 0, 0),
    };
    assert!(matches!(
        tight_encoder.encode(&oversize_fit_req, &viewport),
        Err(InlineImageError::DimensionsExceeded {
            width: 180,
            height: 180,
            max_width: 64,
            max_height: 64,
        })
    ));
}
