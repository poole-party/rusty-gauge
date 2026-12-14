//! Anti-aliased shapes via signed distance functions (SDFs).
//!
//! A shape's SDF is negative inside and positive outside, in pixels. Pixel
//! coverage is `0.5 - d`, clamped, which gives one pixel of smooth edge. Two
//! shapes sharing an edge get coverages that sum to exactly 1 along it, which
//! the segment renderer relies on.

use alloc::vec::Vec;

use crate::geom::Rect;

/// Converts a signed distance (pixels) at a pixel center into 0..=255 coverage.
#[inline(always)]
pub fn coverage(d: f32) -> u8 {
    ((0.5 - d).clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

/// Polar coordinates of a point relative to `(cx, cy)`: radius in pixels and
/// angle in radians measured clockwise from 12 o'clock (screen y points down).
#[inline(always)]
pub fn polar(x: f32, y: f32, cx: f32, cy: f32) -> (f32, f32) {
    let dx = x - cx;
    let dy = y - cy;
    (libm::sqrtf(dx * dx + dy * dy), libm::atan2f(dx, -dy))
}

/// SDF of an annular sector between radii `r_in..r_out` and angles `a0..a1`
/// (radians, clockwise from 12 o'clock). Exact along the edges, slightly
/// conservative outside the corners, which is fine for 1-pixel anti-aliasing.
#[inline(always)]
pub fn sdf_annular_sector(rho: f32, theta: f32, r_in: f32, r_out: f32, a0: f32, a1: f32) -> f32 {
    let d_radial = (r_in - rho).max(rho - r_out);
    let mid = 0.5 * (a0 + a1);
    let half = 0.5 * (a1 - a0);
    let over = libm::fabsf(theta - mid) - half; // radians past the radial edge
    let d_angular = rho * libm::sinf(over.clamp(-1.5, 1.5));
    d_radial.max(d_angular)
}

/// SDF of a "block": an annular sector with rounded corners of `radius` px,
/// centered on angle `mid` with angular half-width `half` and radial extent
/// `r_mid ± half_h`.
#[inline(always)]
pub fn sdf_block(rho: f32, theta: f32, r_mid: f32, half_h: f32, mid: f32, half: f32, radius: f32) -> f32 {
    let over = libm::fabsf(theta - mid) - half;
    let qx = rho * libm::sinf(over.clamp(-1.5, 1.5)) + radius;
    let qy = libm::fabsf(rho - r_mid) - half_h + radius;
    rounded(qx, qy, radius)
}

/// SDF of a disc of radius `r` centered on `(cx, cy)`.
#[inline(always)]
pub fn sdf_disc(x: f32, y: f32, cx: f32, cy: f32, r: f32) -> f32 {
    let (dx, dy) = (x - cx, y - cy);
    libm::sqrtf(dx * dx + dy * dy) - r
}

/// SDF of an axis-aligned rounded rectangle centered on `(cx, cy)`.
#[inline(always)]
pub fn sdf_round_rect(x: f32, y: f32, cx: f32, cy: f32, half_w: f32, half_h: f32, radius: f32) -> f32 {
    let qx = libm::fabsf(x - cx) - half_w + radius;
    let qy = libm::fabsf(y - cy) - half_h + radius;
    rounded(qx, qy, radius)
}

/// SDF of a rectangle of `half_w` across and `r0..r1` along a ray from
/// `(cx, cy)` at `angle` (radians, clockwise from 12 o'clock). Used for ticks.
#[inline(always)]
#[allow(clippy::too_many_arguments)]
pub fn sdf_radial_bar(x: f32, y: f32, cx: f32, cy: f32, angle: f32, r0: f32, r1: f32, half_w: f32) -> f32 {
    let (s, c) = (libm::sinf(angle), libm::cosf(angle));
    let (dx, dy) = (x - cx, y - cy);
    let along = dx * s - dy * c;
    let across = dx * c + dy * s;
    let qx = libm::fabsf(along - 0.5 * (r0 + r1)) - 0.5 * (r1 - r0);
    let qy = libm::fabsf(across) - half_w;
    rounded(qx, qy, 0.0)
}

/// SDF of a stroke from `(ax, ay)` to `(bx, by)`, `half_w` thick either side,
/// with round ends.
#[inline(always)]
#[allow(clippy::too_many_arguments)]
pub fn sdf_segment(x: f32, y: f32, ax: f32, ay: f32, bx: f32, by: f32, half_w: f32) -> f32 {
    let (px, py, dx, dy) = (x - ax, y - ay, bx - ax, by - ay);
    let t = ((px * dx + py * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    let (ex, ey) = (px - t * dx, py - t * dy);
    libm::sqrtf(ex * ex + ey * ey) - half_w
}

#[inline(always)]
fn rounded(qx: f32, qy: f32, radius: f32) -> f32 {
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    libm::sqrtf(ox * ox + oy * oy) + qx.max(qy).min(0.0) - radius
}

/// A precomputed 8-bit coverage mask.
pub struct Mask {
    pub rect: Rect,
    pub data: Vec<u8>,
}

impl Mask {
    /// Samples `sdf` at every pixel center of `rect`.
    pub fn from_sdf(rect: Rect, sdf: impl Fn(f32, f32) -> f32) -> Self {
        let mut data = Vec::with_capacity((rect.width() * rect.height()) as usize);
        for y in rect.y0..rect.y1 {
            for x in rect.x0..rect.x1 {
                data.push(coverage(sdf(x as f32 + 0.5, y as f32 + 0.5)));
            }
        }
        Self { rect, data }
    }

    /// Coverage at absolute pixel `(x, y)`, 0 outside the mask.
    #[inline(always)]
    pub fn at(&self, x: i32, y: i32) -> u8 {
        if self.rect.contains(x, y) {
            self.data[((y - self.rect.y0) * self.rect.width() + (x - self.rect.x0)) as usize]
        } else {
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::f32::consts::PI;

    #[test]
    fn segment_sdf() {
        let d = |x, y| sdf_segment(x, y, 0.0, 0.0, 10.0, 0.0, 2.0);
        assert_eq!(d(5.0, 0.0), -2.0);
        assert_eq!(d(5.0, 2.0), 0.0);
        assert_eq!(d(-2.0, 0.0), 0.0); // the round end
        assert_eq!(d(13.0, 4.0), 3.0);
    }

    #[test]
    fn adjacent_sectors_partition_their_shared_edge() {
        let (a0, a1, a2) = (0.0, 0.2, 0.4);
        for i in 0..200 {
            // Points near the shared edge at angle a1, radius 150.
            let t = a1 + (i as f32 - 100.0) * 0.0005;
            let (x, y) = (150.0 * libm::sinf(t), -150.0 * libm::cosf(t));
            let (rho, th) = polar(x, y, 0.0, 0.0);
            let c1 = coverage(sdf_annular_sector(rho, th, 100.0, 200.0, a0, a1)) as i32;
            let c2 = coverage(sdf_annular_sector(rho, th, 100.0, 200.0, a1, a2)) as i32;
            assert!((c1 + c2 - 255).abs() <= 1, "t={t} c1={c1} c2={c2}");
        }
    }

    #[test]
    fn polar_is_clockwise_from_north() {
        let (_, east) = polar(10.0, 0.0, 0.0, 0.0);
        let (_, south) = polar(0.0, 10.0, 0.0, 0.0);
        let (_, west) = polar(-10.0, 0.0, 0.0, 0.0);
        assert!((east - PI / 2.0).abs() < 1e-5);
        assert!((libm::fabsf(south) - PI).abs() < 1e-5);
        assert!((west + PI / 2.0).abs() < 1e-5);
    }

    #[test]
    fn round_rect_inside_outside() {
        assert!(sdf_round_rect(0.0, 0.0, 0.0, 0.0, 10.0, 5.0, 2.0) < 0.0);
        assert!(sdf_round_rect(12.0, 0.0, 0.0, 0.0, 10.0, 5.0, 2.0) > 1.9);
        // Rounded corner: the exact corner point is outside.
        assert!(sdf_round_rect(10.0, 5.0, 0.0, 0.0, 10.0, 5.0, 2.0) > 0.5);
    }
}
