//! Helpers for command-mode panels, which keep their own copy of the frame and
//! take updates as windows of pixels: aligning a window to what the panel
//! accepts, splitting it into transfers that fit a buffer, and packing its
//! pixels in the panel's byte order.

use core::ops::Range;

use crate::geom::Rect;

/// Grows `r` to even start and end coordinates (ends exclusive), as panels
/// such as the CO5300 require, then clips it to `bounds`, whose edges must be
/// even. The framebuffer holds the true frame, so sending the extra pixels is
/// harmless.
pub fn even_aligned(r: Rect, bounds: Rect) -> Rect {
    debug_assert!(
        [bounds.x0, bounds.y0, bounds.x1, bounds.y1].iter().all(|v| v % 2 == 0),
        "bounds must have even edges"
    );
    if r.is_empty() {
        return Rect::EMPTY;
    }
    let down = |v: i32| v & !1;
    let up = |v: i32| (v + 1) & !1;
    Rect::new(down(r.x0), down(r.y0), up(r.x1), up(r.y1)).intersect(&bounds)
}

/// Splits `rows` into runs of whole rows of at most `max_bytes` each, in order.
///
/// # Panics
/// If a single row (`row_bytes`) doesn't fit in `max_bytes`.
pub fn chunks(rows: Range<i32>, row_bytes: usize, max_bytes: usize) -> impl Iterator<Item = Range<i32>> {
    assert!(row_bytes > 0 && row_bytes <= max_bytes, "a row of {row_bytes} bytes doesn't fit in {max_bytes}");
    let per_chunk = (max_bytes / row_bytes) as i32;
    let end = rows.end;
    (rows.start..end).step_by(per_chunk as usize).map(move |y| y..(y + per_chunk).min(end))
}

/// Writes the pixels in columns `xs` of `rows` of `fb` (a frame `fb_width`
/// pixels wide) into `out`, row after row, each RGB565 value high byte first.
/// Returns the number of bytes written.
pub fn pack_be(fb: &[u16], fb_width: usize, xs: Range<i32>, rows: Range<i32>, out: &mut [u8]) -> usize {
    let mut n = 0;
    for y in rows {
        let row = y as usize * fb_width;
        for &px in &fb[row + xs.start as usize..row + xs.end as usize] {
            out[n..n + 2].copy_from_slice(&px.to_be_bytes());
            n += 2;
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    const PANEL: Rect = Rect::new(0, 0, 466, 466);

    #[test]
    fn even_aligned_rounds_out_to_even() {
        assert_eq!(even_aligned(Rect::new(3, 5, 10, 9), PANEL), Rect::new(2, 4, 10, 10));
        assert_eq!(even_aligned(Rect::new(4, 6, 10, 12), PANEL), Rect::new(4, 6, 10, 12));
        assert!(even_aligned(Rect::EMPTY, PANEL).is_empty());
    }

    #[test]
    fn even_aligned_clips_to_bounds() {
        assert_eq!(even_aligned(Rect::new(463, 0, 465, 1), PANEL), Rect::new(462, 0, 466, 2));
        assert_eq!(even_aligned(Rect::new(465, 465, 467, 467), PANEL), Rect::new(464, 464, 466, 466));
    }

    #[test]
    fn chunks_cover_every_row_once() {
        let c: Vec<_> = chunks(0..466, 932, 16384).collect();
        assert_eq!(c.len(), 28); // 17 rows per chunk
        assert_eq!(c[0], 0..17);
        assert_eq!(c[27], 459..466);
        assert!(c.windows(2).all(|w| w[0].end == w[1].start));
        assert_eq!(chunks(10..12, 932, 16384).collect::<Vec<_>>(), vec![10..12]);
        assert_eq!(chunks(5..5, 932, 16384).count(), 0);
    }

    #[test]
    fn pack_be_writes_high_byte_first() {
        // 4×3 frame, pixel value = 0x1000 * y + x
        let fb: Vec<u16> = (0..3).flat_map(|y| (0..4).map(move |x| 0x1000 * y + x)).collect();
        let mut out = [0u8; 8];
        assert_eq!(pack_be(&fb, 4, 1..3, 1..3, &mut out), 8);
        assert_eq!(out, [0x10, 0x01, 0x10, 0x02, 0x20, 0x01, 0x20, 0x02]);
    }
}
