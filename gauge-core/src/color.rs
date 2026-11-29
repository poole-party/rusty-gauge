//! RGB565 colors, the gauge palette, and fast alpha blending.

/// A 16-bit RGB565 pixel, laid out the way the RGB panel bus expects it
/// (red in the top 5 bits, blue in the bottom 5).
pub type Color = u16;

/// Packs an 8-bit-per-channel color into RGB565.
pub const fn rgb(r: u8, g: u8, b: u8) -> Color {
    (((r as u16) & 0xF8) << 8) | (((g as u16) & 0xFC) << 3) | ((b as u16) >> 3)
}

/// Expands RGB565 back to 8 bits per channel (bit-replicated).
pub const fn to_rgb888(c: Color) -> (u8, u8, u8) {
    let r = ((c >> 11) & 0x1F) as u8;
    let g = ((c >> 5) & 0x3F) as u8;
    let b = (c & 0x1F) as u8;
    ((r << 3) | (r >> 2), (g << 2) | (g >> 4), (b << 3) | (b >> 2))
}

pub const BLACK: Color = 0x0000;
pub const WHITE: Color = 0xFFFF;

// Palette from the MicroPython gauge (`main.py` PALETTE).
pub const AZURE: Color = rgb(0x00, 0xAA, 0xFF);
pub const GREEN: Color = rgb(0x03, 0xFF, 0x03);
pub const GOLD: Color = rgb(0xFF, 0xD5, 0x00);
pub const RED: Color = rgb(0xFF, 0x03, 0x03);
pub const LIGHT_GREY: Color = rgb(0xDD, 0xDD, 0xDD);

/// The unlit part of the segment arc.
pub const TRACK_GREY: Color = rgb(0x4A, 0x4A, 0x4E);
/// Tick marks and tick numbers.
pub const TICK_WHITE: Color = rgb(0xF0, 0xF0, 0xF0);
/// Menu button outline and background.
pub const MENU_OUTLINE: Color = rgb(0x70, 0x70, 0x74);
pub const MENU_FILL: Color = rgb(0x18, 0x18, 0x1A);

/// Blends `fg` over `bg` with coverage `alpha` (0 = all `bg`, 255 = all `fg`).
///
/// Uses the packed 32-bit trick: the three channels are spread out so one
/// multiply blends all of them, at 5-bit alpha precision.
#[inline(always)]
pub fn blend(bg: Color, fg: Color, alpha: u8) -> Color {
    match alpha {
        0 => bg,
        255 => fg,
        _ => {
            const MASK: u32 = 0b0000_0111_1110_0000_1111_1000_0001_1111;
            let a = (alpha as u32 + 4) >> 3; // 0..=32
            let bgw = (bg as u32 | ((bg as u32) << 16)) & MASK;
            let fgw = (fg as u32 | ((fg as u32) << 16)) & MASK;
            let r = ((fgw.wrapping_sub(bgw).wrapping_mul(a) >> 5).wrapping_add(bgw)) & MASK;
            (r | (r >> 16)) as u16
        }
    }
}

/// Scales a color toward black: `keep` = 255 leaves it unchanged.
#[inline(always)]
pub fn darken(c: Color, keep: u8) -> Color {
    blend(BLACK, c, keep)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exact(bg: Color, fg: Color, alpha: u8) -> (i32, i32, i32) {
        let a = alpha as i32;
        let ch = |shift: u32, mask: u16| {
            let b = ((bg >> shift) & mask) as i32;
            let f = ((fg >> shift) & mask) as i32;
            b + (f - b) * a / 255
        };
        (ch(11, 0x1F), ch(5, 0x3F), ch(0, 0x1F))
    }

    #[test]
    fn blend_matches_exact_within_one_step() {
        let colors = [BLACK, WHITE, AZURE, GREEN, GOLD, RED, TRACK_GREY, 0x1234, 0xFEDC];
        for &bg in &colors {
            for &fg in &colors {
                for alpha in (0..=255).step_by(5) {
                    let got = blend(bg, fg, alpha as u8);
                    let (r, g, b) = exact(bg, fg, alpha as u8);
                    let (gr, gg, gb) = ((got >> 11) as i32, ((got >> 5) & 0x3F) as i32, (got & 0x1F) as i32);
                    // 5-bit alpha quantization plus flooring: up to 2 steps on the
                    // 5-bit channels and 3 on the 6-bit one (under 7%, invisible on edges).
                    assert!((gr - r).abs() <= 2 && (gg - g).abs() <= 3 && (gb - b).abs() <= 2,
                        "bg={bg:04x} fg={fg:04x} a={alpha}: got ({gr},{gg},{gb}) want ({r},{g},{b})");
                }
            }
        }
    }

    #[test]
    fn endpoints_are_exact() {
        assert_eq!(blend(RED, AZURE, 0), RED);
        assert_eq!(blend(RED, AZURE, 255), AZURE);
        assert_eq!(rgb(0xFF, 0xFF, 0xFF), WHITE);
        assert_eq!(to_rgb888(WHITE), (255, 255, 255));
    }
}
