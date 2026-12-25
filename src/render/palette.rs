//! Colors for terminals that know only the 256 colors of xterm.

use ratatui::{buffer::Buffer, style::Color};

/// Replace every 24-bit color in `buffer` by the closest of the 256 colors.
pub(crate) fn reduce_to_256_colors(buffer: &mut Buffer) {
    for cell in &mut buffer.content {
        cell.fg = closest_256_color(cell.fg);
        cell.bg = closest_256_color(cell.bg);
    }
}

pub(super) fn closest_256_color(color: Color) -> Color {
    let Color::Rgb(red, green, blue) = color else {
        return color;
    };
    let (red_step, red_level) = closest_cube_step(red);
    let (green_step, green_level) = closest_cube_step(green);
    let (blue_step, blue_level) = closest_cube_step(blue);
    let cube_index = 16 + 36 * red_step + 6 * green_step + blue_step;

    // 24 grays from 8 to 238, in steps of 10.
    let average = (u16::from(red) + u16::from(green) + u16::from(blue)) / 3;
    let gray_step = (average.saturating_sub(3) / 10).min(23);
    let gray_level = 8 + 10 * gray_step;

    let distance = |levels: [u16; 3]| -> u32 {
        [red, green, blue]
            .into_iter()
            .zip(levels)
            .map(|(channel, level)| u32::from(u16::from(channel).abs_diff(level)).pow(2))
            .sum()
    };
    let index = if distance([gray_level; 3]) < distance([red_level, green_level, blue_level]) {
        232 + gray_step
    } else {
        cube_index
    };
    u8::try_from(index).map_or(color, Color::Indexed)
}

/// The closest of the six levels of a channel in the color cube, and its position.
fn closest_cube_step(channel: u8) -> (u16, u16) {
    match channel {
        0..48 => (0, 0),
        48..115 => (1, 95),
        115..155 => (2, 135),
        155..195 => (3, 175),
        195..235 => (4, 215),
        235.. => (5, 255),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::xterm_256_to_rgb;

    #[test]
    fn every_palette_color_maps_to_an_equal_one() {
        for index in 16..=255_u8 {
            let color = xterm_256_to_rgb(index).to_ratatui();
            let Color::Indexed(found) = closest_256_color(color) else {
                panic!("{color:?} was not replaced");
            };
            assert_eq!(xterm_256_to_rgb(found).to_ratatui(), color, "{index}");
        }
        assert_eq!(
            closest_256_color(Color::Rgb(0x22, 0x1d, 0x1a)),
            Color::Indexed(234)
        );
        assert_eq!(closest_256_color(Color::Reset), Color::Reset);
    }
}
