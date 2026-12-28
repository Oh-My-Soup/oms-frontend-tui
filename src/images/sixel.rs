//! Pure-Rust Sixel DCS encoder with pre-allocation pixel/payload bounds (`CS-37`),
//! alpha-background compositing, bounded 256-color median-cut quantization, and RLE band encoding.

use std::{collections::BTreeMap, fmt::Write as _};

use super::{InlineImageError, InlineImageLimits, wrap_for_multiplexer};
use crate::{terminal_caps::MultiplexerKind, theme::RgbColor};

/// Maximum Sixel color registers per frame.
const MAX_SIXEL_COLORS: usize = 256;

/// Sentinel index for fully transparent pixels.
const TRANSPARENT_INDEX: u16 = 256;

/// Maximum single RLE repeat parameter emitted per `!count<char>` token.
const MAX_RLE_REPEAT: usize = 65_535;

/// Histogram bucket dimension (5 bits per RGB channel -> 32×32×32 = 32,768 bins).
const HIST_BINS: usize = 32 * 32 * 32;

/// Resample an RGBA8888 pixel buffer from `src_width × src_height` to `dst_width × dst_height`
/// using premultiplied-alpha integer box filtering, validating both source and destination
/// dimensions and byte caps against `limits` prior to allocation (`CS-37`).
pub(crate) fn resample_rgba(
    src: &[u8],
    src_width: u32,
    src_height: u32,
    dst_width: u32,
    dst_height: u32,
    limits: &InlineImageLimits,
) -> Result<Vec<u8>, InlineImageError> {
    limits.validate_rgba(src_width, src_height, src.len())?;
    let dst_pixels = limits.validate_dimensions(dst_width, dst_height)?;
    let dst_len_u64 = dst_pixels
        .checked_mul(4)
        .ok_or(InlineImageError::PayloadTooLarge {
            size: usize::MAX,
            limit: limits.max_payload_bytes,
        })?;
    let dst_len = usize::try_from(dst_len_u64).map_err(|_| InlineImageError::PayloadTooLarge {
        size: usize::MAX,
        limit: limits.max_payload_bytes,
    })?;
    limits.validate_rgba(dst_width, dst_height, dst_len)?;

    let src_w = usize::try_from(src_width).map_err(|_| InlineImageError::DimensionsExceeded {
        width: src_width,
        height: src_height,
        max_width: limits.max_width_px,
        max_height: limits.max_height_px,
    })?;
    let src_h = usize::try_from(src_height).map_err(|_| InlineImageError::DimensionsExceeded {
        width: src_width,
        height: src_height,
        max_width: limits.max_width_px,
        max_height: limits.max_height_px,
    })?;
    let dst_w = usize::try_from(dst_width).map_err(|_| InlineImageError::DimensionsExceeded {
        width: dst_width,
        height: dst_height,
        max_width: limits.max_width_px,
        max_height: limits.max_height_px,
    })?;
    let dst_h = usize::try_from(dst_height).map_err(|_| InlineImageError::DimensionsExceeded {
        width: dst_width,
        height: dst_height,
        max_width: limits.max_width_px,
        max_height: limits.max_height_px,
    })?;

    let src_pixels = src.as_chunks::<4>().0;
    let mut dst = Vec::with_capacity(dst_len);
    let src_width_wide = u128::from(src_width);
    let src_height_wide = u128::from(src_height);
    let dst_width_wide = u128::from(dst_width);
    let dst_height_wide = u128::from(dst_height);

    for dst_y in 0..dst_h {
        let out_row = u128::try_from(dst_y).unwrap_or(0);
        let row_start = usize::try_from(out_row.saturating_mul(src_height_wide) / dst_height_wide)
            .unwrap_or(0)
            .min(src_h.saturating_sub(1));
        let row_end = usize::try_from(
            out_row
                .saturating_add(1)
                .saturating_mul(src_height_wide)
                .div_ceil(dst_height_wide),
        )
        .unwrap_or(src_h)
        .clamp(row_start.saturating_add(1), src_h);

        for dst_x in 0..dst_w {
            let out_col = u128::try_from(dst_x).unwrap_or(0);
            let col_start =
                usize::try_from(out_col.saturating_mul(src_width_wide) / dst_width_wide)
                    .unwrap_or(0)
                    .min(src_w.saturating_sub(1));
            let col_end = usize::try_from(
                out_col
                    .saturating_add(1)
                    .saturating_mul(src_width_wide)
                    .div_ceil(dst_width_wide),
            )
            .unwrap_or(src_w)
            .clamp(col_start.saturating_add(1), src_w);

            let mut sum_red = 0_u64;
            let mut sum_green = 0_u64;
            let mut sum_blue = 0_u64;
            let mut sum_alpha = 0_u64;
            let mut sample_count = 0_u64;

            for src_y in row_start..row_end {
                let row_offset = src_y.saturating_mul(src_w);
                for src_x in col_start..col_end {
                    if let Some(&[red, green, blue, alpha]) =
                        src_pixels.get(row_offset.saturating_add(src_x))
                    {
                        let alpha_weight = u64::from(alpha);
                        sum_red = sum_red.saturating_add(u64::from(red) * alpha_weight);
                        sum_green = sum_green.saturating_add(u64::from(green) * alpha_weight);
                        sum_blue = sum_blue.saturating_add(u64::from(blue) * alpha_weight);
                        sum_alpha = sum_alpha.saturating_add(alpha_weight);
                        sample_count = sample_count.saturating_add(1);
                    }
                }
            }

            if sum_alpha == 0 || sample_count == 0 {
                dst.extend_from_slice(&[0, 0, 0, 0]);
            } else {
                let out_alpha = u8::try_from(
                    (sum_alpha.saturating_add(sample_count / 2) / sample_count).min(255),
                )
                .unwrap_or(255);
                let out_red =
                    u8::try_from((sum_red.saturating_add(sum_alpha / 2) / sum_alpha).min(255))
                        .unwrap_or(255);
                let out_green =
                    u8::try_from((sum_green.saturating_add(sum_alpha / 2) / sum_alpha).min(255))
                        .unwrap_or(255);
                let out_blue =
                    u8::try_from((sum_blue.saturating_add(sum_alpha / 2) / sum_alpha).min(255))
                        .unwrap_or(255);
                dst.extend_from_slice(&[out_red, out_green, out_blue, out_alpha]);
            }
        }
    }

    Ok(dst)
}

/// Encode validated RGBA8888 pixels into a pure-Rust Sixel DCS escape sequence
/// (`\x1bP9;1;0q"1;1;{width};{height}...-\x1b\\`).
pub(crate) fn encode_sixel_rgba(
    rgba: &[u8],
    width: u32,
    height: u32,
    background: RgbColor,
    limits: &InlineImageLimits,
    multiplexer: MultiplexerKind,
) -> Result<String, InlineImageError> {
    limits.validate_rgba(width, height, rgba.len())?;
    let width_usize = usize::try_from(width).map_err(|_| InlineImageError::DimensionsExceeded {
        width,
        height,
        max_width: limits.max_width_px,
        max_height: limits.max_height_px,
    })?;
    let height_usize =
        usize::try_from(height).map_err(|_| InlineImageError::DimensionsExceeded {
            width,
            height,
            max_width: limits.max_width_px,
            max_height: limits.max_height_px,
        })?;
    let pixel_count =
        width_usize
            .checked_mul(height_usize)
            .ok_or(InlineImageError::PixelCountExceeded {
                pixels: u64::MAX,
                max_pixels: limits.max_total_pixels,
            })?;

    // Composite semi-transparent pixels onto `background` and build exact or quantized palette.
    let mut blended = Vec::with_capacity(pixel_count);
    let mut exact_map: BTreeMap<[u8; 3], u16> = BTreeMap::new();
    let mut exact_palette: Vec<[u8; 3]> = Vec::with_capacity(MAX_SIXEL_COLORS);
    let mut exact_overflow = false;

    for &[red, green, blue, alpha] in rgba.as_chunks::<4>().0 {
        if alpha == 0 {
            blended.push(None);
            continue;
        }
        let rgb = if alpha == 255 {
            [red, green, blue]
        } else {
            blend_over_background(red, green, blue, alpha, background)
        };
        blended.push(Some(rgb));

        if !exact_overflow && !exact_map.contains_key(&rgb) {
            if exact_palette.len() >= MAX_SIXEL_COLORS {
                exact_overflow = true;
                exact_map.clear();
                exact_palette.clear();
            } else if let Ok(slot) = u16::try_from(exact_palette.len()) {
                exact_map.insert(rgb, slot);
                exact_palette.push(rgb);
            }
        }
    }

    let (palette, indices): (Vec<[u8; 3]>, Vec<u16>) = if exact_overflow {
        let quantized = median_cut_palette(&blended);
        let mut lut = vec![u16::MAX; HIST_BINS];
        let mut idx_vec = Vec::with_capacity(pixel_count);
        for entry in &blended {
            match entry {
                None => idx_vec.push(TRANSPARENT_INDEX),
                Some(rgb) => {
                    let key = hist_index(*rgb);
                    let cached = lut.get(key).copied().unwrap_or(u16::MAX);
                    let color_idx = if cached == u16::MAX {
                        let nearest = nearest_palette_index(*rgb, &quantized);
                        if let Some(slot) = lut.get_mut(key) {
                            *slot = nearest;
                        }
                        nearest
                    } else {
                        cached
                    };
                    idx_vec.push(color_idx);
                }
            }
        }
        (quantized, idx_vec)
    } else {
        let idx_vec = blended
            .iter()
            .map(|entry| {
                entry.map_or(TRANSPARENT_INDEX, |rgb| {
                    exact_map.get(&rgb).copied().unwrap_or(0)
                })
            })
            .collect();
        (exact_palette, idx_vec)
    };

    let mut out = String::new();
    if write!(&mut out, "\x1bP9;1;0q\"1;1;{width};{height}").is_err() {
        return Err(InlineImageError::EncodingFailed(
            "failed formatting Sixel DCS header".to_owned(),
        ));
    }
    for (idx, color) in palette.iter().enumerate() {
        let r_pct = channel_to_sixel_percent(color[0]);
        let g_pct = channel_to_sixel_percent(color[1]);
        let b_pct = channel_to_sixel_percent(color[2]);
        if write!(&mut out, "#{idx};2;{r_pct};{g_pct};{b_pct}").is_err() {
            return Err(InlineImageError::EncodingFailed(
                "failed formatting Sixel palette register".to_owned(),
            ));
        }
        check_output_limit(out.len(), limits)?;
    }

    let band_buf_len =
        palette
            .len()
            .checked_mul(width_usize)
            .ok_or(InlineImageError::OutputLimitExceeded {
                size: usize::MAX,
                limit: limits.max_output_bytes,
            })?;
    let mut sixel_bits = vec![0_u8; band_buf_len];
    let mut used = [false; MAX_SIXEL_COLORS];

    let mut band_y = 0usize;
    while band_y < height_usize {
        for (color_idx, flag) in used.iter_mut().enumerate().take(palette.len()) {
            if *flag {
                let start = color_idx.saturating_mul(width_usize);
                let end = start.saturating_add(width_usize);
                if let Some(row_slice) = sixel_bits.get_mut(start..end) {
                    row_slice.fill(0);
                }
                *flag = false;
            }
        }

        let band_end = band_y.saturating_add(6).min(height_usize);
        for row_y in band_y..band_end {
            let bit = 1_u8 << (row_y - band_y);
            let row_offset = row_y.saturating_mul(width_usize);
            for col_x in 0..width_usize {
                let color_idx = indices
                    .get(row_offset.saturating_add(col_x))
                    .copied()
                    .unwrap_or(TRANSPARENT_INDEX);
                if color_idx == TRANSPARENT_INDEX {
                    continue;
                }
                let idx_usize = usize::from(color_idx);
                if let Some(flag) = used.get_mut(idx_usize) {
                    *flag = true;
                }
                let cell_pos = idx_usize.saturating_mul(width_usize).saturating_add(col_x);
                if let Some(slot) = sixel_bits.get_mut(cell_pos) {
                    *slot |= bit;
                }
            }
        }

        let any_used = used.iter().take(palette.len()).any(|&flag| flag);
        if band_y == 0 && !any_used {
            let mut rem = width_usize;
            while rem > 0 {
                let count = rem.min(MAX_RLE_REPEAT);
                if write!(&mut out, "!{count}?").is_err() {
                    return Err(InlineImageError::EncodingFailed(
                        "failed formatting transparent first Sixel band".to_owned(),
                    ));
                }
                rem = rem.saturating_sub(count);
            }
            out.push('$');
            check_output_limit(out.len(), limits)?;
        }

        for (color_idx, &is_used) in used.iter().enumerate().take(palette.len()) {
            if !is_used {
                continue;
            }
            if write!(&mut out, "#{color_idx}").is_err() {
                return Err(InlineImageError::EncodingFailed(
                    "failed formatting Sixel color selector".to_owned(),
                ));
            }
            let start = color_idx.saturating_mul(width_usize);
            let end = start.saturating_add(width_usize);
            let row_bits = sixel_bits.get(start..end).unwrap_or(&[]);
            emit_rle_sixel_row(&mut out, row_bits, limits)?;
            out.push('$');
            check_output_limit(out.len(), limits)?;
        }

        out.push('-');
        check_output_limit(out.len(), limits)?;
        band_y = band_y.saturating_add(6);
    }

    out.push_str("\x1b\\");
    let wrapped = wrap_for_multiplexer(&out, multiplexer);
    check_output_limit(wrapped.len(), limits)?;
    Ok(wrapped)
}

fn emit_rle_sixel_row(
    out: &mut String,
    row_bits: &[u8],
    limits: &InlineImageLimits,
) -> Result<(), InlineImageError> {
    let mut pos = 0usize;
    while pos < row_bits.len() {
        let value = row_bits.get(pos).copied().unwrap_or(0) & 0x3f;
        let run_start = pos;
        while pos < row_bits.len()
            && pos.saturating_sub(run_start) < MAX_RLE_REPEAT
            && (row_bits.get(pos).copied().unwrap_or(0) & 0x3f) == value
        {
            pos = pos.saturating_add(1);
        }
        let run_len = pos.saturating_sub(run_start);
        let sixel_char = char::from(b'?' + value);
        if run_len >= 4 {
            if write!(out, "!{run_len}{sixel_char}").is_err() {
                return Err(InlineImageError::EncodingFailed(
                    "failed formatting Sixel RLE token".to_owned(),
                ));
            }
        } else {
            for _ in 0..run_len {
                out.push(sixel_char);
            }
        }
        check_output_limit(out.len(), limits)?;
    }
    Ok(())
}

fn check_output_limit(size: usize, limits: &InlineImageLimits) -> Result<(), InlineImageError> {
    if size > limits.max_output_bytes {
        return Err(InlineImageError::OutputLimitExceeded {
            size,
            limit: limits.max_output_bytes,
        });
    }
    Ok(())
}

fn blend_over_background(red: u8, green: u8, blue: u8, alpha: u8, background: RgbColor) -> [u8; 3] {
    let fg_a = u16::from(alpha);
    let bg_a = 255_u16.saturating_sub(fg_a);
    let mix = |fg: u8, bg: u8| -> u8 {
        let numer = u16::from(fg) * fg_a + u16::from(bg) * bg_a + 127;
        u8::try_from(numer / 255).unwrap_or(0)
    };
    [
        mix(red, background.0),
        mix(green, background.1),
        mix(blue, background.2),
    ]
}

fn channel_to_sixel_percent(channel: u8) -> u32 {
    (u32::from(channel) * 100 + 127) / 255
}

fn hist_index(rgb: [u8; 3]) -> usize {
    (usize::from(rgb[0] >> 3) << 10) | (usize::from(rgb[1] >> 3) << 5) | usize::from(rgb[2] >> 3)
}

#[derive(Clone, Copy, Default)]
struct HistBin {
    sums: [u64; 3],
    count: u64,
}

impl HistBin {
    fn mean(self, channel: usize) -> u64 {
        self.sums
            .get(channel)
            .copied()
            .and_then(|sum| sum.checked_div(self.count))
            .unwrap_or(0)
    }
}

fn median_cut_palette(pixels: &[Option<[u8; 3]>]) -> Vec<[u8; 3]> {
    let mut histogram = vec![HistBin::default(); HIST_BINS];
    for rgb in pixels.iter().flatten() {
        let idx = hist_index(*rgb);
        if let Some(bin) = histogram.get_mut(idx) {
            bin.count = bin.count.saturating_add(1);
            bin.sums[0] = bin.sums[0].saturating_add(u64::from(rgb[0]));
            bin.sums[1] = bin.sums[1].saturating_add(u64::from(rgb[1]));
            bin.sums[2] = bin.sums[2].saturating_add(u64::from(rgb[2]));
        }
    }
    histogram.retain(|bin| bin.count > 0);
    if histogram.is_empty() {
        return Vec::new();
    }

    let mut boxes = Vec::with_capacity(MAX_SIXEL_COLORS);
    boxes.push((0usize, histogram.len()));

    while boxes.len() < MAX_SIXEL_COLORS {
        let mut best_choice: Option<(usize, usize, u64)> = None;
        let mut best_score = 0_u64;

        for (box_idx, &(start, end)) in boxes.iter().enumerate() {
            if end.saturating_sub(start) < 2 {
                continue;
            }
            let Some(slice) = histogram.get(start..end) else {
                continue;
            };
            let mut low_r = 255_u64;
            let mut low_g = 255_u64;
            let mut low_b = 255_u64;
            let mut high_r = 0_u64;
            let mut high_g = 0_u64;
            let mut high_b = 0_u64;
            let mut total_count = 0_u64;
            for bin in slice {
                total_count = total_count.saturating_add(bin.count);
                let avg_r = bin.mean(0);
                let avg_g = bin.mean(1);
                let avg_b = bin.mean(2);
                low_r = low_r.min(avg_r);
                low_g = low_g.min(avg_g);
                low_b = low_b.min(avg_b);
                high_r = high_r.max(avg_r);
                high_g = high_g.max(avg_g);
                high_b = high_b.max(avg_b);
            }
            let span_r = high_r.saturating_sub(low_r);
            let span_g = high_g.saturating_sub(low_g);
            let span_b = high_b.saturating_sub(low_b);
            let (best_axis, max_span) = if span_g >= span_r && span_g >= span_b {
                (1usize, span_g)
            } else if span_b >= span_r {
                (2usize, span_b)
            } else {
                (0usize, span_r)
            };
            let score = total_count.saturating_mul(max_span.saturating_mul(max_span));
            if score > best_score {
                best_score = score;
                best_choice = Some((box_idx, best_axis, total_count));
            }
        }

        let Some((box_idx, axis, total_count)) = best_choice else {
            break;
        };
        let Some(&(start, end)) = boxes.get(box_idx) else {
            break;
        };
        if let Some(slice) = histogram.get_mut(start..end) {
            slice.sort_unstable_by_key(|bin| bin.mean(axis));
        }

        let half = total_count.div_ceil(2);
        let mut weight = 0_u64;
        let mut mid = start;
        let limit = end.saturating_sub(1);
        while mid < limit {
            if let Some(bin) = histogram.get(mid) {
                weight = weight.saturating_add(bin.count);
            }
            mid = mid.saturating_add(1);
            if weight >= half {
                break;
            }
        }
        if let Some(slot) = boxes.get_mut(box_idx) {
            *slot = (start, mid);
        }
        boxes.push((mid, end));
    }

    let mut palette = Vec::with_capacity(boxes.len());
    for (start, end) in boxes {
        let Some(slice) = histogram.get(start..end) else {
            continue;
        };
        let mut acc = HistBin::default();
        for bin in slice {
            acc.count = acc.count.saturating_add(bin.count);
            acc.sums[0] = acc.sums[0].saturating_add(bin.sums[0]);
            acc.sums[1] = acc.sums[1].saturating_add(bin.sums[1]);
            acc.sums[2] = acc.sums[2].saturating_add(bin.sums[2]);
        }
        if acc.count == 0 {
            continue;
        }
        let avg_channel = |sum: u64| -> u8 {
            let rounded = sum.saturating_add(acc.count / 2) / acc.count;
            u8::try_from(rounded.min(255)).unwrap_or(255)
        };
        palette.push([
            avg_channel(acc.sums[0]),
            avg_channel(acc.sums[1]),
            avg_channel(acc.sums[2]),
        ]);
    }
    palette
}

fn nearest_palette_index(rgb: [u8; 3], palette: &[[u8; 3]]) -> u16 {
    let mut best_idx = 0usize;
    let mut best_dist = u32::MAX;
    for (idx, cand) in palette.iter().enumerate() {
        let dr = i32::from(rgb[0]) - i32::from(cand[0]);
        let dg = i32::from(rgb[1]) - i32::from(cand[1]);
        let db = i32::from(rgb[2]) - i32::from(cand[2]);
        let dist = u32::try_from(dr * dr + dg * dg + db * db).unwrap_or(u32::MAX);
        if dist < best_dist {
            best_dist = dist;
            best_idx = idx;
            if dist == 0 {
                break;
            }
        }
    }
    u16::try_from(best_idx).unwrap_or(0)
}
