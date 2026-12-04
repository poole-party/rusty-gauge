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

/// Writes panel pixels `xs × rows` (panel coordinates) into `out`, row after
/// row, each RGB565 value high byte first. Panel pixel (x, y) shows frame pixel
/// (x − shift.0, y − shift.1) of `fb`, a `fb_size.0 × fb_size.1` frame; pixels
/// whose source is outside the frame are black. Returns the bytes written.
pub fn pack_be(
    fb: &[u16],
    fb_size: (usize, usize),
    xs: Range<i32>,
    rows: Range<i32>,
    shift: (i32, i32),
    out: &mut [u8],
) -> usize {
    let (fb_w, fb_h) = (fb_size.0 as i32, fb_size.1 as i32);
    let (dx, dy) = shift;
    let row_bytes = (xs.end - xs.start).max(0) as usize * 2;
    // The panel columns whose source is inside the frame: the same for every row.
    let in_x0 = xs.start.max(dx).min(xs.end);
    let in_x1 = xs.end.min(fb_w + dx).max(in_x0);
    let lead = (in_x0 - xs.start) as usize * 2;
    let mid = (in_x1 - in_x0) as usize * 2;

    let mut n = 0;
    for y in rows {
        let row_out = &mut out[n..n + row_bytes];
        let sy = y - dy;
        if (0..fb_h).contains(&sy) && mid > 0 {
            row_out[..lead].fill(0);
            let src_start = sy as usize * fb_size.0 + (in_x0 - dx) as usize;
            let src = &fb[src_start..src_start + mid / 2];
            let (pairs, _) = row_out[lead..lead + mid].as_chunks_mut::<2>();
            for (o, &px) in pairs.iter_mut().zip(src) {
                *o = px.to_be_bytes();
            }
            row_out[lead + mid..].fill(0);
        } else {
            row_out.fill(0);
        }
        n += row_bytes;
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
        assert_eq!(pack_be(&fb, (4, 3), 1..3, 1..3, (0, 0), &mut out), 8);
        assert_eq!(out, [0x10, 0x01, 0x10, 0x02, 0x20, 0x01, 0x20, 0x02]);
    }

    #[test]
    fn pack_be_shifts_and_blackens_edges() {
        // 4×3 frame, pixel value = 0x1000 * y + x; picture moved right 1, up 1.
        let fb: Vec<u16> = (0..3).flat_map(|y| (0..4).map(move |x| 0x1000 * y + x)).collect();
        let mut out = [0xEEu8; 24];
        assert_eq!(pack_be(&fb, (4, 3), 0..4, 0..3, (1, -1), &mut out), 24);
        assert_eq!(
            out,
            [
                0, 0, 0x10, 0x00, 0x10, 0x01, 0x10, 0x02, // panel row 0 = frame row 1, left edge black
                0, 0, 0x20, 0x00, 0x20, 0x01, 0x20, 0x02, // panel row 1 = frame row 2
                0, 0, 0, 0, 0, 0, 0, 0, // panel row 2 = frame row 3: outside, black
            ]
        );
        let mut out = [0xEEu8; 4];
        assert_eq!(pack_be(&fb, (4, 3), 2..4, 0..1, (-2, 0), &mut out), 4);
        assert_eq!(out, [0, 0, 0, 0]); // sources x = 4, 5: past the right edge
    }

    #[test]
    fn even_aligned_handles_negative_coordinates() {
        assert_eq!(even_aligned(Rect::new(-3, -1, 5, 5), PANEL), Rect::new(0, 0, 6, 6));
        assert!(even_aligned(Rect::new(-4, -4, -2, -2), PANEL).is_empty());
    }

    #[test]
    #[should_panic(expected = "doesn't fit")]
    fn chunks_rejects_a_row_too_big_for_the_buffer() {
        let _ = chunks(0..1, 100, 50).count();
    }
}
