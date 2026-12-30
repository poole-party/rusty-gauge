//! Turns a stream of touch samples into gestures.

/// A press counts as a tap if released within this time...
pub const TAP_MAX_MS: u64 = 600;
/// ...without moving further than this (pixels) from where it started. A
/// press that moves further becomes a drag.
pub const TAP_MAX_MOVE: i32 = crate::px_i(30.0);
/// A press that stays put this long is a long press (and so not a tap).
pub const LONG_PRESS_MS: u64 = 1_000;
const _: () = assert!(TAP_MAX_MS < LONG_PRESS_MS);
/// Failed reads of the touch controller end a press only once they have gone
/// on this long; the finger is then taken to have lifted when they started.
pub const READ_FAIL_LIFT_MS: u64 = 100;

/// What a finger did. Every [`Gesture::Press`] is followed by any number of
/// moves and at most one [`Gesture::LongPress`], then exactly one
/// [`Gesture::Tap`] or [`Gesture::Release`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gesture {
    /// A finger touched down at `(x, y)`.
    Press { x: i32, y: i32 },
    /// The finger moved, in any direction, since the last move was reported.
    /// One of a tap's or a long press's small moves comes as this too.
    Drag(Move),
    /// The finger has stayed put at `(x, y)` for [`LONG_PRESS_MS`]; it is
    /// still down.
    LongPress { x: i32, y: i32 },
    /// The finger lifted after a quick press that stayed put at `(x, y)`.
    Tap { x: i32, y: i32 },
    /// The finger lifted after anything other than a tap.
    Release,
}

/// One move of a finger that is down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Move {
    /// Where the finger now is.
    pub x: i32,
    pub y: i32,
    /// How many pixels down (negative: up) it dragged what is under it to get
    /// there: none until it is past [`TAP_MAX_MOVE`].
    pub dy: i32,
}

impl Move {
    /// This move and then `next`, as one.
    pub fn then(self, next: Move) -> Move {
        Move { dy: self.dy + next.dy, ..next }
    }
}

#[derive(Clone, Copy, Debug)]
struct Press {
    start_ms: u64,
    x: i32,
    y: i32,
    /// The point last reported.
    last: (i32, i32),
    /// It has moved past [`TAP_MAX_MOVE`], so it is a drag.
    dragging: bool,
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
                self.press = Some(Press { start_ms: now_ms, x, y, last: (x, y), dragging: false, long_pressed: false });
                Some(Gesture::Press { x, y })
            }
            (Some(p), Some((x, y))) => {
                // The move that starts the drag has no `dy` yet, so whatever
                // it drags doesn't jump by the distance it took to start.
                let dy = if p.dragging { y - p.last.1 } else { 0 };
                p.dragging |= (x - p.x).pow(2) + (y - p.y).pow(2) > TAP_MAX_MOVE.pow(2);
                if !p.dragging && !p.long_pressed && now_ms.saturating_sub(p.start_ms) >= LONG_PRESS_MS {
                    p.long_pressed = true;
                    return Some(Gesture::LongPress { x: p.x, y: p.y });
                }
                let moved = (x, y) != p.last;
                p.last = (x, y);
                moved.then_some(Gesture::Drag(Move { x, y, dy }))
            }
            (Some(p), None) => {
                let quick = now_ms.saturating_sub(p.start_ms) <= TAP_MAX_MS;
                let tap = !p.dragging && quick && !p.long_pressed;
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

    fn drag(x: i32, y: i32, dy: i32) -> Gesture {
        Gesture::Drag(Move { x, y, dy })
    }

    /// The BRIGHTNESS page's slider runs across the screen and goes where the
    /// finger is, so it hears of every move, however short or sideways.
    #[test]
    fn every_move_is_reported() {
        let mut t = GestureDetector::new();
        assert_eq!(t.update(0, Some((100, 100))), Some(Gesture::Press { x: 100, y: 100 }));
        for (i, dx) in [5, TAP_MAX_MOVE, TAP_MAX_MOVE + 1, TAP_MAX_MOVE + 9].into_iter().enumerate() {
            let now = 30 * (i as u64 + 1);
            assert_eq!(t.update(now, Some((100 + dx, 100))), Some(drag(100 + dx, 100, 0)));
            assert_eq!(t.update(now + 15, Some((100 + dx, 100))), None, "it stayed there");
        }
    }

    /// Moves that had to wait are handed on as one: where the finger ended
    /// up, having moved as far down as all of them together.
    #[test]
    fn moves_fold_into_one() {
        let moves = [Move { x: 10, y: 20, dy: 5 }, Move { x: 14, y: 12, dy: -8 }, Move { x: 30, y: 13, dy: 1 }];
        assert_eq!(moves.into_iter().reduce(Move::then), Some(Move { x: 30, y: 13, dy: -2 }));
    }

    #[test]
    fn quick_press_is_a_tap() {
        let mut t = GestureDetector::new();
        assert_eq!(t.update(0, Some((100, 200))), Some(Gesture::Press { x: 100, y: 200 }));
        assert_eq!(t.update(50, Some((105, 198))), Some(drag(105, 198, 0)));
        assert_eq!(t.update(120, None), Some(Gesture::Tap { x: 100, y: 200 }));
        assert_eq!(t.update(140, None), None);
    }

    #[test]
    fn long_press_is_not_a_tap() {
        let mut t = GestureDetector::new();
        assert_eq!(t.update(0, Some((100, 100))), Some(Gesture::Press { x: 100, y: 100 }));
        assert_eq!(t.update(500, Some((100, 100))), None);
        assert_eq!(t.update(900, None), Some(Gesture::Release));
    }

    #[test]
    fn a_still_press_long_presses_once_at_one_second() {
        let mut t = GestureDetector::new();
        assert_eq!(t.update(0, Some((100, 200))), Some(Gesture::Press { x: 100, y: 200 }));
        assert_eq!(t.update(999, Some((104, 197))), Some(drag(104, 197, 0)));
        assert_eq!(t.update(1_000, Some((104, 197))), Some(Gesture::LongPress { x: 100, y: 200 }));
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
        assert_eq!(t.update(0, Some((100, 100))), Some(Gesture::Press { x: 100, y: 100 }));
        assert_eq!(t.update(15, Some((100, 100 + far))), Some(drag(100, 100 + far, 0)));
        assert_eq!(t.update(LONG_PRESS_MS + 100, Some((100, 100 + far))), None);
        assert_eq!(t.update(LONG_PRESS_MS + 115, None), Some(Gesture::Release));
    }

    #[test]
    fn a_long_press_can_turn_into_a_drag() {
        let mut t = GestureDetector::new();
        let far = TAP_MAX_MOVE + 1;
        assert_eq!(t.update(0, Some((100, 100))), Some(Gesture::Press { x: 100, y: 100 }));
        assert_eq!(t.update(LONG_PRESS_MS, Some((100, 100))), Some(Gesture::LongPress { x: 100, y: 100 }));
        assert_eq!(t.update(LONG_PRESS_MS + 15, Some((100, 100 + far))), Some(drag(100, 100 + far, 0)));
        assert_eq!(t.update(LONG_PRESS_MS + 30, Some((100, 100 + far + 12))), Some(drag(100, 100 + far + 12, 12)));
        assert_eq!(t.update(LONG_PRESS_MS + 45, None), Some(Gesture::Release));
    }

    #[test]
    fn a_hold_short_of_a_long_press_is_just_a_release() {
        let mut t = GestureDetector::new();
        assert_eq!(t.update(0, Some((100, 100))), Some(Gesture::Press { x: 100, y: 100 }));
        assert_eq!(t.update(TAP_MAX_MS + 100, Some((100, 100))), None);
        assert_eq!(t.update(LONG_PRESS_MS - 1, None), Some(Gesture::Release));
    }

    #[test]
    fn moving_press_drags_instead_of_tapping() {
        let mut t = GestureDetector::new();
        let far = TAP_MAX_MOVE + 1;
        assert_eq!(t.update(0, Some((100, 100))), Some(Gesture::Press { x: 100, y: 100 }));
        // Within the tap radius it moves nothing down.
        assert_eq!(t.update(15, Some((100, 100 + TAP_MAX_MOVE))), Some(drag(100, 100 + TAP_MAX_MOVE, 0)));
        // Crossing it starts the drag without a jump...
        assert_eq!(t.update(30, Some((100, 100 + far))), Some(drag(100, 100 + far, 0)));
        // ...then every move is reported, relative to the last one.
        assert_eq!(t.update(45, Some((100, 100 + far + 12))), Some(drag(100, 100 + far + 12, 12)));
        assert_eq!(t.update(60, Some((100, 100 + far + 12))), None);
        assert_eq!(t.update(75, Some((100, 100 + far - 20))), Some(drag(100, 100 + far - 20, -32)));
        // Coming back to the start and letting go quickly is still not a tap.
        assert_eq!(t.update(90, Some((100, 100))), Some(drag(100, 100, -far + 20)));
        assert_eq!(t.update(100, None), Some(Gesture::Release));
        // The next press starts fresh.
        assert_eq!(t.update(200, Some((50, 50))), Some(Gesture::Press { x: 50, y: 50 }));
        assert_eq!(t.update(250, None), Some(Gesture::Tap { x: 50, y: 50 }));
    }

    #[test]
    fn brief_read_failures_dont_end_a_drag() {
        let mut t = GestureDetector::new();
        let far = TAP_MAX_MOVE + 1;
        assert_eq!(t.update(0, Some((100, 100))), Some(Gesture::Press { x: 100, y: 100 }));
        assert_eq!(t.update(15, Some((100, 100 + far))), Some(drag(100, 100 + far, 0)));
        // A couple of failed reads change nothing...
        assert_eq!(t.read_failed(30), None);
        assert_eq!(t.read_failed(45), None);
        assert!(t.pressed());
        // ...and the drag carries on from where it was.
        assert_eq!(t.update(60, Some((100, 100 + far + 10))), Some(drag(100, 100 + far + 10, 10)));
        // A read that worked restarts the count, so these are a new run.
        assert_eq!(t.read_failed(75), None);
        assert_eq!(t.read_failed(75 + READ_FAIL_LIFT_MS - 1), None);
        // Failures that last end the press.
        assert_eq!(t.read_failed(75 + READ_FAIL_LIFT_MS), Some(Gesture::Release));
        assert!(!t.pressed());
        // With no press, there is nothing to end.
        assert_eq!(t.read_failed(500), None);
        assert_eq!(t.read_failed(500 + READ_FAIL_LIFT_MS), None);
        assert_eq!(t.update(600, Some((50, 50))), Some(Gesture::Press { x: 50, y: 50 }));
    }

    #[test]
    fn lasting_read_failures_end_a_tap_when_they_began() {
        let mut t = GestureDetector::new();
        assert_eq!(t.update(0, Some((100, 200))), Some(Gesture::Press { x: 100, y: 200 }));
        let first_failure = TAP_MAX_MS - 15;
        assert_eq!(t.read_failed(first_failure), None);
        // Seen past TAP_MAX_MS, but the finger was gone before it.
        assert_eq!(t.read_failed(first_failure + READ_FAIL_LIFT_MS), Some(Gesture::Tap { x: 100, y: 200 }));
    }
}
