//! A mutable view of an RGB565 framebuffer with the few drawing operations the
//! renderer needs. Every operation clips to the buffer and to an explicit clip
//! rectangle, so the renderer can recompose any dirty region exactly.

use crate::color::{self, Color};
use crate::geom::Rect;

/// The first pixel where the screens `a` and `b` differ.
#[cfg(test)]
pub(crate) fn first_diff(a: &[Color], b: &[Color]) -> Option<(usize, usize)> {
    a.iter().zip(b).position(|(p, q)| p != q).map(|i| (i % crate::WIDTH, i / crate::WIDTH))
}

pub struct Canvas<'a> {
    buf: &'a mut [Color],
    width: usize,
    height: usize,
}

impl<'a> Canvas<'a> {
    pub fn new(buf: &'a mut [Color], width: usize, height: usize) -> Self {
        assert!(buf.len() >= width * height, "framebuffer too small");
        Self { buf, width, height }
    }

    pub fn bounds(&self) -> Rect {
        Rect::new(0, 0, self.width as i32, self.height as i32)
    }

    pub fn width(&self) -> usize {
        self.width
    }

    pub fn pixels(&self) -> &[Color] {
        &self.buf[..self.width * self.height]
    }

    #[inline(always)]
    fn idx(&self, x: i32, y: i32) -> usize {
        y as usize * self.width + x as usize
    }

    pub fn get(&self, x: i32, y: i32) -> Color {
        self.buf[self.idx(x, y)]
    }

    pub fn fill_rect(&mut self, r: Rect, c: Color) {
        let r = r.intersect(&self.bounds());
        for y in r.y0..r.y1 {
            let i = self.idx(r.x0, y);
            self.buf[i..i + r.width() as usize].fill(c);
        }
    }

    /// Copies `r` from `src` (a buffer with the same dimensions) into this canvas.
    pub fn copy_rect_from(&mut self, src: &[Color], r: Rect) {
        let r = r.intersect(&self.bounds());
        for y in r.y0..r.y1 {
            let i = self.idx(r.x0, y);
            let n = r.width() as usize;
            self.buf[i..i + n].copy_from_slice(&src[i..i + n]);
        }
    }

    /// Blends `color` through an 8-bit coverage mask whose top-left corner is
    /// at `mask_rect.x0, mask_rect.y0` (stride = `mask_rect.width()`).
    pub fn blend_mask(&mut self, mask_rect: Rect, cov: &[u8], color: Color, clip: Rect) {
        let r = mask_rect.intersect(&clip).intersect(&self.bounds());
        let stride = mask_rect.width() as usize;
        for y in r.y0..r.y1 {
            let mrow = (y - mask_rect.y0) as usize * stride;
            let row = self.idx(0, y);
            for x in r.x0..r.x1 {
                let a = cov[mrow + (x - mask_rect.x0) as usize];
                if a != 0 {
                    let p = &mut self.buf[row + x as usize];
                    *p = color::blend(*p, color, a);
                }
            }
        }
    }

    /// Blends `color` through a packed 4-bit glyph bitmap (`w`×`h`, high nibble
    /// first) placed with its top-left at `x0, y0`.
    #[allow(clippy::too_many_arguments)]
    pub fn blend_a4(&mut self, x0: i32, y0: i32, w: usize, h: usize, data: &[u8], color: Color, clip: Rect) {
        let glyph = Rect::from_xywh(x0, y0, w as i32, h as i32);
        let r = glyph.intersect(&clip).intersect(&self.bounds());
        let stride = w.div_ceil(2);
        for y in r.y0..r.y1 {
            let grow = (y - y0) as usize * stride;
            let row = self.idx(0, y);
            for x in r.x0..r.x1 {
                let gx = (x - x0) as usize;
                let byte = data[grow + gx / 2];
                let a4 = if gx.is_multiple_of(2) { byte >> 4 } else { byte & 0x0F };
                if a4 != 0 {
                    let p = &mut self.buf[row + x as usize];
                    *p = color::blend(*p, color, a4 * 17);
                }
            }
        }
    }

    /// Calls `shade(x, y)` for every pixel of `r` (clipped) and blends the
    /// returned color at the returned coverage. Used for one-off anti-aliased
    /// shapes defined by signed distance functions.
    pub fn shade(&mut self, r: Rect, clip: Rect, mut shade: impl FnMut(f32, f32) -> Option<(Color, u8)>) {
        let r = r.intersect(&clip).intersect(&self.bounds());
        for y in r.y0..r.y1 {
            let row = self.idx(0, y);
            for x in r.x0..r.x1 {
                if let Some((c, a)) = shade(x as f32 + 0.5, y as f32 + 0.5)
                    && a != 0
                {
                    let p = &mut self.buf[row + x as usize];
                    *p = color::blend(*p, c, a);
                }
            }
        }
    }

    /// Blends `c` at coverage `a` into the pixel at `(x, y)`, which must be
    /// inside the canvas.
    #[inline(always)]
    pub fn blend_at(&mut self, x: i32, y: i32, c: Color, a: u8) {
        let p = &mut self.buf[self.idx(x, y)];
        *p = color::blend(*p, c, a);
    }

    /// Darkens every pixel of `r`: `keep` = 255 leaves it unchanged.
    pub fn dim(&mut self, r: Rect, keep: u8) {
        let r = r.intersect(&self.bounds());
        for y in r.y0..r.y1 {
            let i = self.idx(r.x0, y);
            for p in &mut self.buf[i..i + r.width() as usize] {
                *p = color::darken(*p, keep);
            }
        }
    }
}
