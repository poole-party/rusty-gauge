//! Turns a stream of touch samples into gestures.

/// A press counts as a tap if released within this time...
pub const TAP_MAX_MS: u64 = 600;
/// ...without moving further than this (pixels) from where it started. A
/// press that moves further becomes a drag.
pub const TAP_MAX_MOVE: i32 = crate::px_i(30.0);

/// What a finger did. Every [`Gesture::Press`] is followed by any number of
/// drags, then exactly one [`Gesture::Tap`] or [`Gesture::Release`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gesture {
    /// A finger touched down.
    Press,
    /// The finger moved `dy` pixels down (negative: up) since the last drag
    /// was reported.
    Drag { dy: i32 },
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
}

#[derive(Default)]
pub struct GestureDetector {
    press: Option<Press>,
}

impl GestureDetector {
    pub const fn new() -> Self {
        Self { press: None }
    }

    /// Feeds the current touch state (`None` = finger up) and returns what
    /// the finger did, if anything.
    pub fn update(&mut self, now_ms: u64, touch: Option<(i32, i32)>) -> Option<Gesture> {
        match (&mut self.press, touch) {
            (None, Some((x, y))) => {
                self.press = Some(Press { start_ms: now_ms, x, y, drag_y: None });
                Some(Gesture::Press)
            }
            (Some(p), Some((x, y))) => match p.drag_y {
                None => {
                    let (dx, dy) = (x - p.x, y - p.y);
                    if dx * dx + dy * dy > TAP_MAX_MOVE * TAP_MAX_MOVE {
                        // Follow the finger from here on, so whatever it drags
                        // doesn't jump by the distance it took to start.
                        p.drag_y = Some(y);
                    }
                    None
                }
                Some(last) => {
                    p.drag_y = Some(y);
                    (y != last).then_some(Gesture::Drag { dy: y - last })
                }
            },
            (Some(p), None) => {
                let quick = now_ms.saturating_sub(p.start_ms) <= TAP_MAX_MS;
                let tap = p.drag_y.is_none() && quick;
                let (x, y) = (p.x, p.y);
                self.press = None;
                Some(if tap { Gesture::Tap { x, y } } else { Gesture::Release })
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
}
