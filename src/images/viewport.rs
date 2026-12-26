//! Inline image aspect-ratio fitting, cursor-anchored row layout, viewport clipping,
//! and raster damage tracking (`driver/images/{fit.ts,anchor.ts,viewport.ts}`).

use super::{InlineImageError, InlineImageLimits};

/// Reserved image row placeholder (non-blank reset preventing row trimmers from collapsing it).
pub const RESERVED_IMAGE_ROW: &str = "\x1b[0m";

/// Default assumed terminal cell dimensions in pixels (`9×18`).
pub const DEFAULT_CELL_PIXEL_SIZE: CellPixelSize = CellPixelSize {
    width_px: 9,
    height_px: 18,
};

/// Terminal character cell size in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellPixelSize {
    pub width_px: u16,
    pub height_px: u16,
}

impl Default for CellPixelSize {
    fn default() -> Self {
        DEFAULT_CELL_PIXEL_SIZE
    }
}

impl CellPixelSize {
    /// Construct a cell pixel size with non-zero clamping (`>= 1`).
    pub const fn new(width_px: u16, height_px: u16) -> Self {
        Self {
            width_px: if width_px == 0 { 1 } else { width_px },
            height_px: if height_px == 0 { 1 } else { height_px },
        }
    }
}

/// Optional cell box bounds for aspect-ratio image fitting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ImageFitBounds {
    pub max_columns: Option<u16>,
    pub max_rows: Option<u16>,
}

/// Fitted cell box and scaled raster pixel dimensions preserving aspect ratio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FittedImageBox {
    pub columns: u16,
    pub rows: u16,
    pub width_px: u32,
    pub height_px: u32,
}

/// Viewport geometry helper computing aspect-ratio fit, cursor-anchored rows, clipped rows,
/// and raster invalidation masks for inline terminal graphics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InlineImageViewport {
    cell_size: CellPixelSize,
    viewport_columns: u16,
    viewport_rows: u16,
}

impl Default for InlineImageViewport {
    fn default() -> Self {
        Self::new(DEFAULT_CELL_PIXEL_SIZE, 80, 24)
    }
}

impl InlineImageViewport {
    /// Create a viewport helper with explicit cell pixel size and viewport cell dimensions.
    pub const fn new(cell_size: CellPixelSize, viewport_columns: u16, viewport_rows: u16) -> Self {
        Self {
            cell_size: CellPixelSize::new(cell_size.width_px, cell_size.height_px),
            viewport_columns: if viewport_columns == 0 {
                1
            } else {
                viewport_columns
            },
            viewport_rows: if viewport_rows == 0 { 1 } else { viewport_rows },
        }
    }

    /// Character cell size in pixels.
    pub const fn cell_size(&self) -> CellPixelSize {
        self.cell_size
    }

    /// Viewport width in terminal columns.
    pub const fn viewport_columns(&self) -> u16 {
        self.viewport_columns
    }

    /// Viewport height in terminal rows.
    pub const fn viewport_rows(&self) -> u16 {
        self.viewport_rows
    }

    /// Fit an image of `width_px`×`height_px` into cell bounds while preserving its aspect ratio
    /// and enforcing `limits` prior to any scaling calculation (`CS-37`).
    pub fn fit_image(
        &self,
        width_px: u32,
        height_px: u32,
        bounds: ImageFitBounds,
        limits: &InlineImageLimits,
    ) -> Result<FittedImageBox, InlineImageError> {
        limits.validate_dimensions(width_px, height_px)?;

        let cell_w = u128::from(self.cell_size.width_px);
        let cell_h = u128::from(self.cell_size.height_px);
        let img_w = u128::from(width_px);
        let img_h = u128::from(height_px);

        let max_cols_u16 = bounds
            .max_columns
            .map_or(self.viewport_columns, |cap| cap.min(self.viewport_columns))
            .max(1);
        let max_rows_u16 = bounds
            .max_rows
            .map_or(self.viewport_rows, |cap| cap.min(self.viewport_rows))
            .max(1);

        let max_cols = u128::from(max_cols_u16);
        let max_rows = u128::from(max_rows_u16);
        let max_width_px = max_cols.saturating_mul(cell_w);
        let max_height_px = max_rows.saturating_mul(cell_h);

        let (cols_u128, rows_u128, fitted_width_px, fitted_height_px) =
            if max_width_px.saturating_mul(img_h) <= max_height_px.saturating_mul(img_w) {
                // Width-constrained: fill `max_cols` horizontally and derive proportional height.
                let scaled_h_num = max_width_px.saturating_mul(img_h);
                let rows = scaled_h_num
                    .div_ceil(img_w.saturating_mul(cell_h))
                    .clamp(1, max_rows);
                let out_h = rounded_div(scaled_h_num, img_w).clamp(1, rows.saturating_mul(cell_h));
                (max_cols, rows, max_width_px, out_h)
            } else {
                // Height-constrained: floor columns so rows never overflow horizontally, then
                // shrink uniformly when `columns * cell_w <= fitted_w`.
                let fitted_w_num = max_height_px.saturating_mul(img_w);
                let cols = (fitted_w_num / img_h.saturating_mul(cell_w)).clamp(1, max_cols);
                let box_w_px = cols.saturating_mul(cell_w);
                if box_w_px.saturating_mul(img_h) <= fitted_w_num {
                    let scaled_h_num = box_w_px.saturating_mul(img_h);
                    let rows = scaled_h_num
                        .div_ceil(img_w.saturating_mul(cell_h))
                        .clamp(1, max_rows);
                    let out_h =
                        rounded_div(scaled_h_num, img_w).clamp(1, rows.saturating_mul(cell_h));
                    (cols, rows, box_w_px, out_h)
                } else {
                    let out_w = rounded_div(fitted_w_num, img_h).clamp(1, box_w_px);
                    (cols, max_rows, out_w, max_height_px)
                }
            };

        let columns = u16::try_from(cols_u128).unwrap_or(max_cols_u16);
        let rows = u16::try_from(rows_u128).unwrap_or(max_rows_u16);
        let max_raster_w = u32::from(columns).saturating_mul(u32::from(self.cell_size.width_px));
        let max_raster_h = u32::from(rows).saturating_mul(u32::from(self.cell_size.height_px));
        let out_w = u32::try_from(fitted_width_px)
            .unwrap_or(max_raster_w)
            .clamp(1, max_raster_w);
        let out_h = u32::try_from(fitted_height_px)
            .unwrap_or(max_raster_h)
            .clamp(1, max_raster_h);

        Ok(FittedImageBox {
            columns,
            rows,
            width_px: out_w,
            height_px: out_h,
        })
    }

    /// Build `rows` anchored lines where the graphics sequence rides on the last row, saving the
    /// cursor, moving up `rows - 1` lines, emitting `sequence`, and restoring the cursor.
    ///
    /// Returns a single bare row when `rows <= 1`.
    pub fn anchor_rows(&self, sequence: &str, rows: u16) -> Vec<String> {
        let height = usize::from(rows.clamp(1, self.viewport_rows));
        let mut out = Vec::with_capacity(height);
        for _ in 1..height {
            out.push(RESERVED_IMAGE_ROW.to_owned());
        }
        if height == 1 {
            out.push(sequence.to_owned());
        } else {
            let rise = height.saturating_sub(1);
            out.push(format!("\x1b7\x1b[{rise}A{sequence}\x1b8"));
        }
        out
    }

    /// Clip anchored images in `rows[visible_start..visible_end]` whose origin rises above
    /// `visible_start.saturating_sub(reach)` so scrolling never paints over chrome above the viewport.
    pub fn clip_visible_rows(
        &self,
        rows: &[String],
        visible_start: usize,
        visible_end: usize,
        reach: usize,
    ) -> Vec<String> {
        let clamped_end = visible_end.min(rows.len());
        let clamped_start = visible_start.min(clamped_end);
        let floor_row = clamped_start.saturating_sub(reach);

        let mut out = Vec::with_capacity(clamped_end.saturating_sub(clamped_start));
        for row_idx in clamped_start..clamped_end {
            let Some(line) = rows.get(row_idx) else {
                continue;
            };
            if let Some(rise) = anchored_rise(line) {
                if row_idx < rise || row_idx.saturating_sub(rise) < floor_row {
                    out.push(strip_anchored_image(line));
                    continue;
                }
            }
            out.push(line.clone());
        }
        out
    }

    /// Compute a per-row damage mask between `previous` and `next`, propagating invalidation across
    /// all rows covered by an anchored image when any covered row changes.
    pub fn raster_damage(&self, previous: &[String], next: &[String]) -> Vec<bool> {
        let len = next.len();
        let mut damage = vec![false; len];

        for row_idx in 0..len {
            let prev_row = previous.get(row_idx);
            let next_row = next.get(row_idx);
            if prev_row == next_row {
                continue;
            }
            if let Some(slot) = damage.get_mut(row_idx) {
                *slot = true;
            }
            if let Some(prev_text) = prev_row {
                if let Some(rise) = anchored_rise(prev_text) {
                    let top = row_idx.saturating_sub(rise);
                    for mark in top..=row_idx {
                        if let Some(slot) = damage.get_mut(mark) {
                            *slot = true;
                        }
                    }
                }
            }
        }

        for row_idx in 0..len {
            let Some(next_text) = next.get(row_idx) else {
                continue;
            };
            let Some(rise) = anchored_rise(next_text) else {
                continue;
            };
            let top = row_idx.saturating_sub(rise);
            let upper_dirty = (top..row_idx).any(|idx| damage.get(idx).copied().unwrap_or(false));
            if upper_dirty {
                if let Some(slot) = damage.get_mut(row_idx) {
                    *slot = true;
                }
            }
        }

        damage
    }
}

/// Extract the upward cursor-move row count from an anchored graphics sequence (`\x1b7\x1b[<n>A`).
pub fn anchored_rise(row: &str) -> Option<usize> {
    let start = row.find("\x1b7\x1b[")?;
    let after_prefix = row.get(start.saturating_add(4)..)?;
    let digits_end = after_prefix.find('A')?;
    let digits = after_prefix.get(..digits_end)?;
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    digits.parse::<usize>().ok()
}

/// Whether `row` either reserves space for an anchored image or carries a graphics escape sequence.
pub fn row_holds_image(row: &str) -> bool {
    row.trim() == RESERVED_IMAGE_ROW
        || row.contains("\x1b_G")
        || row.contains("\x1b]1337;File=")
        || row.contains("\x1bP9;1;0q")
}

fn strip_anchored_image(row: &str) -> String {
    let Some(start) = row.find("\x1b7\x1b[") else {
        return row.to_owned();
    };
    let Some(tail) = row.get(start..) else {
        return row.to_owned();
    };
    let Some(restore_rel) = tail.find("\x1b8") else {
        return RESERVED_IMAGE_ROW.to_owned();
    };
    let end = start.saturating_add(restore_rel).saturating_add(2);
    let prefix = row.get(..start).unwrap_or("");
    let suffix = row.get(end..).unwrap_or("");
    format!("{prefix}{RESERVED_IMAGE_ROW}{suffix}")
}

fn rounded_div(numerator: u128, denominator: u128) -> u128 {
    numerator
        .saturating_add(denominator / 2)
        .checked_div(denominator)
        .unwrap_or(0)
}
