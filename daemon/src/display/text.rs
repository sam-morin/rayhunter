//! Tiny text for small screens: just what's needed to show the battery level.

use crate::battery::BatteryState;

type Rgb = (u8, u8, u8);

const GLYPH_WIDTH: usize = 5;
const GLYPH_HEIGHT: usize = 7;
const SCALE: usize = 2;
const WHITE: Rgb = (0xff, 0xff, 0xff);
const RED: Rgb = (0xff, 0, 0);
const BLACK: Rgb = (0, 0, 0);

/// Pixels of a rectangle, row-wise.
pub struct Bitmap {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<Rgb>,
}

/// One number per row, whose lowest five bits are the pixels.
fn glyph(c: char) -> [u8; GLYPH_HEIGHT] {
    match c {
        '0' => [0x0e, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0e],
        '1' => [0x04, 0x0c, 0x04, 0x04, 0x04, 0x04, 0x0e],
        '2' => [0x0e, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1f],
        '3' => [0x1f, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0e],
        '4' => [0x02, 0x06, 0x0a, 0x12, 0x1f, 0x02, 0x02],
        '5' => [0x1f, 0x10, 0x1e, 0x01, 0x01, 0x11, 0x0e],
        '6' => [0x06, 0x08, 0x10, 0x1e, 0x11, 0x11, 0x0e],
        '7' => [0x1f, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0e, 0x11, 0x11, 0x0e, 0x11, 0x11, 0x0e],
        '9' => [0x0e, 0x11, 0x11, 0x0f, 0x01, 0x02, 0x0c],
        '%' => [0x18, 0x19, 0x02, 0x04, 0x08, 0x13, 0x03],
        '+' => [0x00, 0x04, 0x04, 0x1f, 0x04, 0x04, 0x00],
        _ => [0; GLYPH_HEIGHT],
    }
}

/// The battery level, such as "75%", with a "+" while charging. The size is the
/// same for all levels so that each one covers the last.
pub fn battery_bitmap(battery: &BatteryState, low_level: u8) -> Bitmap {
    let charging = if battery.is_plugged_in { "+" } else { "" };
    let text = format!("{:>5}", format!("{}%{charging}", battery.level));
    let color = if battery.level <= low_level && !battery.is_plugged_in {
        RED
    } else {
        WHITE
    };

    // one unscaled pixel of space around each character
    let columns = text.len() * (GLYPH_WIDTH + 1) + 1;
    let rows = GLYPH_HEIGHT + 2;
    let mut pixels = vec![BLACK; columns * rows * SCALE * SCALE];
    for (i, c) in text.chars().enumerate() {
        for (y, bits) in glyph(c).into_iter().enumerate() {
            for x in (0..GLYPH_WIDTH).filter(|x| bits >> (GLYPH_WIDTH - 1 - x) & 1 == 1) {
                let left = (i * (GLYPH_WIDTH + 1) + 1 + x) * SCALE;
                let top = (y + 1) * SCALE;
                for row in top..top + SCALE {
                    let start = row * columns * SCALE + left;
                    pixels[start..start + SCALE].fill(color);
                }
            }
        }
    }
    Bitmap {
        width: (columns * SCALE) as u32,
        height: (rows * SCALE) as u32,
        pixels,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draw(level: u8, is_plugged_in: bool) -> Bitmap {
        let battery = BatteryState {
            level,
            is_plugged_in,
        };
        battery_bitmap(&battery, 10)
    }

    /// Every second pixel, as the text is drawn at twice its size.
    fn ascii(bitmap: &Bitmap) -> String {
        let row = |y: u32| -> String {
            (0..bitmap.width / 2)
                .map(|x| bitmap.pixels[(y * 2 * bitmap.width + x * 2) as usize])
                .map(|px| if px == BLACK { ' ' } else { '#' })
                .collect()
        };
        let rows: Vec<_> = (0..bitmap.height / 2)
            .map(|y| row(y).trim_end().to_string())
            .collect();
        rows.join("\n")
    }

    #[test]
    fn test_draws_level() {
        let expected = [
            "",
            "              ###  ##### ##",
            "             #   # #     ##  #",
            "                 # ####     #",
            "                #      #   #",
            "               #       #  #",
            "              #    #   # #  ##",
            "             #####  ###     ##",
            "",
        ];
        assert_eq!(ascii(&draw(25, false)), expected.join("\n"));
    }

    #[test]
    fn test_same_size_for_all_levels() {
        for level in [0, 10, 25, 50, 75, 100] {
            for charging in [false, true] {
                let bitmap = draw(level, charging);
                assert_eq!((bitmap.width, bitmap.height), (62, 18));
                assert_eq!(bitmap.pixels.len(), 62 * 18);
            }
        }
    }

    #[test]
    fn test_red_only_when_low_and_not_charging() {
        assert!(draw(10, false).pixels.contains(&RED));
        assert!(!draw(10, true).pixels.contains(&RED));
        assert!(!draw(25, false).pixels.contains(&RED));
    }
}
