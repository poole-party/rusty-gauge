//! Turns a stream of touch samples into taps.

/// A press counts as a tap if released within this time...
pub const TAP_MAX_MS: u64 = 600;
/// ...without moving further than this (pixels) from where it started.
pub const TAP_MAX_MOVE: i32 = crate::px_i(30.0);

#[derive(Clone, Copy, Debug)]
struct Press {
    start_ms: u64,
    x: i32,
    y: i32,
    moved: bool,
}

#[derive(Default)]
pub struct TapDetector {
    press: Option<Press>,
}

impl TapDetector {
    pub const fn new() -> Self {
        Self { press: None }
    }

    /// Feeds the current touch state (`None` = finger up). Returns the tap
    /// position when a tap completes.
    pub fn update(&mut self, now_ms: u64, touch: Option<(i32, i32)>) -> Option<(i32, i32)> {
        match (&mut self.press, touch) {
            (None, Some((x, y))) => {
                self.press = Some(Press { start_ms: now_ms, x, y, moved: false });
                None
            }
            (Some(p), Some((x, y))) => {
                let (dx, dy) = (x - p.x, y - p.y);
                if dx * dx + dy * dy > TAP_MAX_MOVE * TAP_MAX_MOVE {
                    p.moved = true;
                }
                None
            }
            (Some(p), None) => {
                let tap = (!p.moved && now_ms.saturating_sub(p.start_ms) <= TAP_MAX_MS).then_some((p.x, p.y));
                self.press = None;
                tap
            }
            (None, None) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_press_is_a_tap() {
        let mut t = TapDetector::new();
        assert_eq!(t.update(0, Some((100, 200))), None);
        assert_eq!(t.update(50, Some((105, 198))), None);
        assert_eq!(t.update(120, None), Some((100, 200)));
        assert_eq!(t.update(140, None), None);
    }

    #[test]
    fn long_press_and_drag_are_not_taps() {
        let mut t = TapDetector::new();
        t.update(0, Some((100, 100)));
        assert_eq!(t.update(900, None), None);

        t.update(1000, Some((100, 100)));
        t.update(1050, Some((100 + 2 * TAP_MAX_MOVE, 100)));
        t.update(1100, Some((100, 100)));
        assert_eq!(t.update(1150, None), None);
    }
}
