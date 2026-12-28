//! Dial geometry shared by every gauge: a 270° sweep of 30 segments.
//!
//! Angles are in degrees measured clockwise from 12 o'clock, so the sweep runs
//! from -135° (7:30) over the top to +135° (4:30). Lengths are given at the
//! 480 px design size and scaled to the panel with [`px`].

use core::f32::consts::PI;

use crate::px;

pub const CX: f32 = crate::WIDTH as f32 / 2.0;
pub const CY: f32 = crate::HEIGHT as f32 / 2.0;

pub const SWEEP_START_DEG: f32 = -135.0;
pub const SWEEP_END_DEG: f32 = 135.0;
pub const SEGMENTS: usize = 30;
pub const SEG_DEG: f32 = (SWEEP_END_DEG - SWEEP_START_DEG) / SEGMENTS as f32;

/// Lit blocks: angular width (the rest of each 9° pitch is the gap) and radii.
pub const BLOCK_DEG: f32 = 6.3;
pub const BLOCK_R_IN: f32 = px(203.0);
pub const BLOCK_R_OUT: f32 = px(229.0);
/// The middle of the blocks' ring.
pub const BLOCK_R_MID: f32 = 0.5 * (BLOCK_R_IN + BLOCK_R_OUT);
pub const BLOCK_CORNER: f32 = px(2.5);

/// The continuous grey track shown where segments are unlit. Thinner than the
/// blocks and aligned to their outer edge, like the reference dial.
pub const TRACK_R_IN: f32 = px(213.0);
pub const TRACK_R_OUT: f32 = px(229.0);

pub const TICK_R_OUT: f32 = px(197.0);
pub const MAJOR_TICK_LEN: f32 = px(16.0);
pub const MINOR_TICK_LEN: f32 = px(9.0);
pub const MAJOR_TICK_HALF_W: f32 = px(1.6);
pub const MINOR_TICK_HALF_W: f32 = px(1.1);
/// Tick numbers are placed so their box stays inside this radius.
pub const LABEL_R_MAX: f32 = px(175.0);

pub fn rad(deg: f32) -> f32 {
    deg * PI / 180.0
}

/// Angle of the boundary before segment `i` (`i` = 0..=SEGMENTS).
pub fn boundary_deg(i: usize) -> f32 {
    SWEEP_START_DEG + SEG_DEG * i as f32
}

/// Fractional segment position of an angle: 0 at the sweep start, SEGMENTS at the end.
fn seg_pos(deg: f32) -> f32 {
    ((deg - SWEEP_START_DEG) / SEG_DEG).clamp(0.0, SEGMENTS as f32)
}

/// Piecewise-linear map between gauge values and dial angles.
pub struct Scale {
    /// `(value, angle_deg)` pairs, increasing in both.
    pub points: &'static [(f32, f32)],
}

impl Scale {
    pub fn min(&self) -> f32 {
        self.points[0].0
    }

    pub fn max(&self) -> f32 {
        self.points[self.points.len() - 1].0
    }

    /// Dial angle for `v`, clamped to the sweep.
    pub fn angle(&self, v: f32) -> f32 {
        let p = self.points;
        if v <= p[0].0 {
            return p[0].1;
        }
        for w in p.windows(2) {
            let ((v0, a0), (v1, a1)) = (w[0], w[1]);
            if v <= v1 {
                return a0 + (v - v0) / (v1 - v0) * (a1 - a0);
            }
        }
        p[p.len() - 1].1
    }

    /// Gauge value at dial angle `deg` (inverse of [`Scale::angle`]).
    pub fn value(&self, deg: f32) -> f32 {
        let p = self.points;
        if deg <= p[0].1 {
            return p[0].0;
        }
        for w in p.windows(2) {
            let ((v0, a0), (v1, a1)) = (w[0], w[1]);
            if deg <= a1 {
                return v0 + (deg - a0) / (a1 - a0) * (v1 - v0);
            }
        }
        p[p.len() - 1].0
    }
}

/// Slack in segments: float error can land a value on a segment boundary just
/// to either side of it.
const EPS: f32 = 1e-3;

/// The segment an angle falls in: the first below the sweep and the last past
/// it. A value on a boundary starts the segment above.
pub fn segment_at(deg: f32) -> usize {
    (libm::floorf(seg_pos(deg) + EPS) as usize).min(SEGMENTS - 1)
}

/// Segments lit by a bar that grows from `anchor_deg` to `value_deg`, as a
/// half-open index range. A segment lights as soon as the bar reaches into it.
pub fn lit_range(anchor_deg: f32, value_deg: f32) -> (usize, usize) {
    let a = seg_pos(anchor_deg);
    let v = seg_pos(value_deg);
    let (start, end) = if v >= a {
        (libm::floorf(a + EPS), libm::ceilf(v - EPS))
    } else {
        (libm::floorf(v + EPS), libm::ceilf(a - EPS))
    };
    let start = (start.max(0.0) as usize).min(SEGMENTS);
    let end = (end.max(0.0) as usize).clamp(start, SEGMENTS);
    (start, end)
}

#[cfg(test)]
mod tests {
    use super::*;

    static PIECEWISE: Scale = Scale { points: &[(-15.0, -135.0), (0.0, -45.0), (10.0, 135.0)] };

    #[test]
    fn piecewise_scale_round_trips() {
        assert_eq!(PIECEWISE.angle(-15.0), -135.0);
        assert_eq!(PIECEWISE.angle(0.0), -45.0);
        assert_eq!(PIECEWISE.angle(10.0), 135.0);
        assert_eq!(PIECEWISE.angle(-7.5), -90.0);
        assert_eq!(PIECEWISE.angle(5.0), 45.0);
        assert_eq!(PIECEWISE.angle(-40.0), -135.0);
        assert_eq!(PIECEWISE.angle(99.0), 135.0);
        for v in [-15.0, -3.3, 0.0, 4.2, 10.0] {
            assert!((PIECEWISE.value(PIECEWISE.angle(v)) - v).abs() < 1e-4);
        }
    }

    #[test]
    fn segment_at_finds_the_segment_an_angle_is_in() {
        assert_eq!(segment_at(SWEEP_START_DEG - 10.0), 0);
        assert_eq!(segment_at(SWEEP_START_DEG), 0);
        assert_eq!(segment_at(boundary_deg(3)), 3);
        assert_eq!(segment_at(boundary_deg(3) - 0.01), 2);
        assert_eq!(segment_at(SWEEP_END_DEG), SEGMENTS - 1);
        assert_eq!(segment_at(SWEEP_END_DEG + 10.0), SEGMENTS - 1);
    }

    #[test]
    fn lit_range_grows_from_anchor() {
        let zero = PIECEWISE.angle(0.0);
        assert_eq!(lit_range(zero, zero), (10, 10));
        assert_eq!(lit_range(zero, PIECEWISE.angle(0.05)), (10, 11));
        assert_eq!(lit_range(zero, PIECEWISE.angle(10.0)), (10, 30));
        assert_eq!(lit_range(zero, PIECEWISE.angle(-0.05)), (9, 10));
        assert_eq!(lit_range(zero, PIECEWISE.angle(-15.0)), (0, 10));
        // 0.5 psi per boost segment: 2.5 psi fills exactly 5.
        assert_eq!(lit_range(zero, PIECEWISE.angle(2.5)), (10, 15));
        assert_eq!(lit_range(zero, PIECEWISE.angle(2.6)), (10, 16));
    }
}
