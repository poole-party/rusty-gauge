//! Turns a stream of touch samples into gestures.

/// A press counts as a tap if released within this time...
pub const TAP_MAX_MS: u64 = 600;
/// ...without moving further than this (pixels) from where it started. A
/// press that moves further becomes a drag.
pub const TAP_MAX_MOVE: i32 = crate::px_i(30.0);
/// A press that stays put this long is a long press (and so not a tap).
pub const LONG_PRESS_MS: u64 = 1_500;
const _: () = assert!(TAP_MAX_MS < LONG_PRESS_MS);
/// Failed reads of the touch controller end a press only once they have gone
/// on this long; the finger is then taken to have lifted when they started.
pub const READ_FAIL_LIFT_MS: u64 = 100;

/// What a finger did. Every [`Gesture::Press`] is followed by any number of
/// drags and at most one [`Gesture::LongPress`], then exactly one
/// [`Gesture::Tap`] or [`Gesture::Release`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gesture {
    /// A finger touched down.
    Press,
    /// The finger moved `dy` pixels down (negative: up) since the last drag
    /// was reported.
    Drag { dy: i32 },
    /// The finger has stayed put at `(x, y)` for [`LONG_PRESS_MS`]; it is
    /// still down.
    LongPress { x: i32, y: i32 },
    /// The finger lifted after a quick press that stayed put at `(x, y)`.
    Tap { x: i32, y: i32 },
    /// The finger lifted after anything other than a tap.
    Release,
}

#[derive(Clone, Copy, Debug)]
struct Press {
    start_ms: u64,
    x: i32,
    y: i32,
    /// Once the press has become a drag: the height last reported.
    drag_y: Option<i32>,
    /// A long press has been reported.
    long_pressed: bool,
}

#[derive(Default)]
pub struct GestureDetector {
    press: Option<Press>,
    /// When reads started failing, if they have failed since the last one
    /// that worked.
    failing_since: Option<u64>,
}

impl GestureDetector {
    pub const fn new() -> Self {
        Self { press: None, failing_since: None }
    }

    /// Whether a finger is down, so far as the samples tell.
    pub fn pressed(&self) -> bool {
        self.press.is_some()
    }

    /// Feeds the current touch state (`None` = finger up) and returns what
    /// the finger did, if anything.
    pub fn update(&mut self, now_ms: u64, touch: Option<(i32, i32)>) -> Option<Gesture> {
        self.failing_since = None;
        match (&mut self.press, touch) {
            (None, Some((x, y))) => {
                self.press = Some(Press { start_ms: now_ms, x, y, drag_y: None, long_pressed: false });
                Some(Gesture::Press)
            }
            (Some(p), Some((x, y))) => match p.drag_y {
                None => {
                    let (dx, dy) = (x - p.x, y - p.y);
                    if dx * dx + dy * dy > TAP_MAX_MOVE * TAP_MAX_MOVE {
                        // Follow the finger from here on, so whatever it drags
                        // doesn't jump by the distance it took to start.
                        p.drag_y = Some(y);
                        None
                    } else if !p.long_pressed && now_ms.saturating_sub(p.start_ms) >= LONG_PRESS_MS {
                        p.long_pressed = true;
                        Some(Gesture::LongPress { x: p.x, y: p.y })
                    } else {
                        None
                    }
                }
                Some(last) => {
                    p.drag_y = Some(y);
                    (y != last).then_some(Gesture::Drag { dy: y - last })
                }
            },
            (Some(p), None) => {
                let quick = now_ms.saturating_sub(p.start_ms) <= TAP_MAX_MS;
                let tap = p.drag_y.is_none() && quick && !p.long_pressed;
                let (x, y) = (p.x, p.y);
                self.press = None;
                Some(if tap { Gesture::Tap { x, y } } else { Gesture::Release })
            }
            (None, None) => None,
        }
    }

    /// Reports a read of the touch controller that failed, so says nothing
    /// about the finger. A brief failure leaves a press as it was; one that
    /// lasts [`READ_FAIL_LIFT_MS`] ends it as though the finger lifted when
    /// the failures began.
    pub fn read_failed(&mut self, now_ms: u64) -> Option<Gesture> {
        self.press.as_ref()?;
        let since = *self.failing_since.get_or_insert(now_ms);
        if now_ms.saturating_sub(since) >= READ_FAIL_LIFT_MS { self.update(since, None) } else { None }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_press_is_a_tap() {
        let mut t = GestureDetector::new();
        assert_eq!(t.update(0, Some((100, 200))), Some(Gesture::Press));
        assert_eq!(t.update(50, Some((105, 198))), None);
        assert_eq!(t.update(120, None), Some(Gesture::Tap { x: 100, y: 200 }));
        assert_eq!(t.update(140, None), None);
    }

    #[test]
    fn long_press_is_not_a_tap() {
        let mut t = GestureDetector::new();
        assert_eq!(t.update(0, Some((100, 100))), Some(Gesture::Press));
        assert_eq!(t.update(500, Some((100, 100))), None);
        assert_eq!(t.update(900, None), Some(Gesture::Release));
    }

    #[test]
    fn a_still_press_long_presses_once_at_one_and_a_half_seconds() {
        let mut t = GestureDetector::new();
        assert_eq!(t.update(0, Some((100, 200))), Some(Gesture::Press));
        assert_eq!(t.update(1_499, Some((104, 197))), None);
        assert_eq!(t.update(1_500, Some((104, 197))), Some(Gesture::LongPress { x: 100, y: 200 }));
        // Only once, however long the finger stays.
        assert_eq!(t.update(LONG_PRESS_MS + 15, Some((104, 197))), None);
        assert_eq!(t.update(LONG_PRESS_MS + 5_000, Some((104, 197))), None);
        // Lifting afterwards is a release, never a tap.
        assert_eq!(t.update(LONG_PRESS_MS + 5_015, None), Some(Gesture::Release));
    }

    #[test]
    fn a_drag_never_long_presses() {
        let mut t = GestureDetector::new();
        let far = TAP_MAX_MOVE + 1;
        assert_eq!(t.update(0, Some((100, 100))), Some(Gesture::Press));
        assert_eq!(t.update(15, Some((100, 100 + far))), None);
        assert_eq!(t.update(LONG_PRESS_MS + 100, Some((100, 100 + far))), None);
        assert_eq!(t.update(LONG_PRESS_MS + 115, None), Some(Gesture::Release));
    }

    #[test]
    fn a_long_press_can_turn_into_a_drag() {
        let mut t = GestureDetector::new();
        let far = TAP_MAX_MOVE + 1;
        assert_eq!(t.update(0, Some((100, 100))), Some(Gesture::Press));
        assert_eq!(t.update(LONG_PRESS_MS, Some((100, 100))), Some(Gesture::LongPress { x: 100, y: 100 }));
        assert_eq!(t.update(LONG_PRESS_MS + 15, Some((100, 100 + far))), None);
        assert_eq!(t.update(LONG_PRESS_MS + 30, Some((100, 100 + far + 12))), Some(Gesture::Drag { dy: 12 }));
        assert_eq!(t.update(LONG_PRESS_MS + 45, None), Some(Gesture::Release));
    }

    #[test]
    fn a_hold_short_of_a_long_press_is_just_a_release() {
        let mut t = GestureDetector::new();
        assert_eq!(t.update(0, Some((100, 100))), Some(Gesture::Press));
        assert_eq!(t.update(1_000, Some((100, 100))), None);
        assert_eq!(t.update(LONG_PRESS_MS - 1, None), Some(Gesture::Release));
    }

    #[test]
    fn moving_press_drags_instead_of_tapping() {
        let mut t = GestureDetector::new();
        let far = TAP_MAX_MOVE + 1;
        assert_eq!(t.update(0, Some((100, 100))), Some(Gesture::Press));
        // Within the tap radius nothing is reported.
        assert_eq!(t.update(15, Some((100, 100 + TAP_MAX_MOVE))), None);
        // Crossing it starts the drag without a jump...
        assert_eq!(t.update(30, Some((100, 100 + far))), None);
        // ...then every move is reported, relative to the last one.
        assert_eq!(t.update(45, Some((100, 100 + far + 12))), Some(Gesture::Drag { dy: 12 }));
        assert_eq!(t.update(60, Some((103, 100 + far + 12))), None);
        assert_eq!(t.update(75, Some((100, 100 + far - 20))), Some(Gesture::Drag { dy: -32 }));
        // Coming back to the start and letting go quickly is still not a tap.
        assert_eq!(t.update(90, Some((100, 100))), Some(Gesture::Drag { dy: -far + 20 }));
        assert_eq!(t.update(100, None), Some(Gesture::Release));
        // The next press starts fresh.
        assert_eq!(t.update(200, Some((50, 50))), Some(Gesture::Press));
        assert_eq!(t.update(250, None), Some(Gesture::Tap { x: 50, y: 50 }));
    }

    #[test]
    fn brief_read_failures_dont_end_a_drag() {
        let mut t = GestureDetector::new();
        let far = TAP_MAX_MOVE + 1;
        assert_eq!(t.update(0, Some((100, 100))), Some(Gesture::Press));
        assert_eq!(t.update(15, Some((100, 100 + far))), None);
        // A couple of failed reads change nothing...
        assert_eq!(t.read_failed(30), None);
        assert_eq!(t.read_failed(45), None);
        assert!(t.pressed());
        // ...and the drag carries on from where it was.
        assert_eq!(t.update(60, Some((100, 100 + far + 10))), Some(Gesture::Drag { dy: 10 }));
        // A read that worked restarts the count, so these are a new run.
        assert_eq!(t.read_failed(75), None);
        assert_eq!(t.read_failed(75 + READ_FAIL_LIFT_MS - 1), None);
        // Failures that last end the press.
        assert_eq!(t.read_failed(75 + READ_FAIL_LIFT_MS), Some(Gesture::Release));
        assert!(!t.pressed());
        // With no press, there is nothing to end.
        assert_eq!(t.read_failed(500), None);
        assert_eq!(t.read_failed(500 + READ_FAIL_LIFT_MS), None);
        assert_eq!(t.update(600, Some((50, 50))), Some(Gesture::Press));
    }

    #[test]
    fn lasting_read_failures_end_a_tap_when_they_began() {
        let mut t = GestureDetector::new();
        assert_eq!(t.update(0, Some((100, 200))), Some(Gesture::Press));
        let first_failure = TAP_MAX_MS - 15;
        assert_eq!(t.read_failed(first_failure), None);
        // Seen past TAP_MAX_MS, but the finger was gone before it.
        assert_eq!(t.read_failed(first_failure + READ_FAIL_LIFT_MS), Some(Gesture::Tap { x: 100, y: 200 }));
    }
}
