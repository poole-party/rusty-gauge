//! Burn-in protection for AMOLED panels: the picture moves around a few
//! pixels, slowly.
//!
//! The bright parts of a gauge face that never change (the ticks, numbers and
//! labels) are thin, a few pixels wide. Moving the picture within ±2 px
//! spreads their wear over several times as many pixels. One step every 90 s,
//! 1 px at a time, is too small and too rare to notice.
//!
//! The path visits all 25 offsets once per cycle (37.5 min) and closes on
//! itself. A closed path through all 25 cells of a 5×5 grid can't use only
//! straight steps (a straight step always goes between the two colors of a
//! chessboard, and 25 steps can't come back to the starting color), so 3 of
//! its steps are diagonal: 1 px on each axis at once. Each boot should start
//! at a different place on the path, or every short drive would wear the
//! same first few offsets.

/// How long the picture stays at each offset.
pub const STEP_MS: u64 = 90_000;
/// The largest offset on either axis, in pixels.
pub const MAX_OFFSET: i32 = 2;

/// The offsets `(dx, dy)` in the order visited. Each is one step (at most
/// 1 px on each axis) from the next, and the last from the first.
const PATH: [(i8, i8); 25] = [
    (0, 0),
    (-1, -1),
    (-2, -2),
    (-2, -1),
    (-2, 0),
    (-2, 1),
    (-2, 2),
    (-1, 2),
    (0, 2),
    (1, 2),
    (2, 2),
    (2, 1),
    (2, 0),
    (2, -1),
    (2, -2),
    (1, -2),
    (0, -2),
    (-1, -2),
    (0, -1),
    (1, -1),
    (1, 0),
    (1, 1),
    (0, 1),
    (-1, 1),
    (-1, 0),
];

/// Where the picture should be at a given time.
#[derive(Clone, Copy, Debug)]
pub struct PixelShift {
    start: u32,
}

impl PixelShift {
    /// `start` picks where on the path the picture is at time 0: any number,
    /// taken modulo the path length. A random one per boot spreads the wear.
    pub const fn new(start: u32) -> Self {
        Self { start }
    }

    /// The offset `(dx, dy)` to move the picture by at `now_ms` since boot.
    pub fn offset(&self, now_ms: u64) -> (i32, i32) {
        let len = PATH.len() as u64;
        let i = (self.start as u64 % len + now_ms / STEP_MS % len) % len;
        let (dx, dy) = PATH[i as usize];
        (dx as i32, dy as i32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets_stay_within_two_pixels() {
        assert!(PATH.iter().all(|&(dx, dy)| (dx as i32).abs() <= MAX_OFFSET && (dy as i32).abs() <= MAX_OFFSET));
    }

    #[test]
    fn every_position_is_visited_once_per_cycle() {
        let mut seen: Vec<_> = PATH.to_vec();
        seen.sort();
        let mut all: Vec<(i8, i8)> = (-2..=2).flat_map(|dx| (-2..=2).map(move |dy| (dx, dy))).collect();
        all.sort();
        assert_eq!(seen, all);
    }

    #[test]
    fn each_step_moves_one_pixel() {
        for i in 0..PATH.len() {
            let (a, b) = (PATH[i], PATH[(i + 1) % PATH.len()]);
            let step = (a.0 - b.0).abs().max((a.1 - b.1).abs());
            assert_eq!(step, 1, "step {i}: {a:?} -> {b:?}");
        }
    }

    #[test]
    fn offset_steps_every_90_s() {
        let s = PixelShift::new(0);
        assert_eq!(s.offset(0), (0, 0));
        assert_eq!(s.offset(STEP_MS - 1), (0, 0));
        assert_eq!(s.offset(STEP_MS), (-1, -1));
        assert_eq!(s.offset(25 * STEP_MS), (0, 0));
        let _ = PixelShift::new(u32::MAX).offset(u64::MAX); // no overflow
    }

    #[test]
    fn start_picks_the_position() {
        assert_eq!(PixelShift::new(2).offset(0), (-2, -2));
        assert_eq!(PixelShift::new(27).offset(0), (-2, -2));
        assert_eq!(PixelShift::new(2).offset(STEP_MS), (-2, -1));
    }
}
