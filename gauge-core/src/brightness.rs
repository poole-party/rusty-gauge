//! The display's brightness: the level the menu's BRIGHTNESS page sets, the one
//! its AUTO DIM page sets for when the headlights are on, and what the panel is
//! told.

/// Dragging the BRIGHTNESS page's slider goes in steps of this many percent.
/// Its − and + go one percent at a time.
pub const DRAG_STEP: u8 = 5;
/// Long use above this level risks burn-in, on a panel that can.
const CAUTION_PCT: u8 = 60;
/// The headlights must read on, or off, this long before the display follows,
/// so flashing the high beams by day doesn't dim it.
pub const HEADLIGHTS_SETTLE_MS: u64 = 1_000;

/// A brightness level: 0 to 100%. 0% is the dimmest the display goes, not off
/// (see [`Profile::min_panel_pct`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Brightness(u8);

/// The display's two levels, each set on its own menu page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// The usual one, on the BRIGHTNESS page.
    Standard,
    /// While the headlights are on, on the AUTO DIM page: never above the
    /// standard one.
    Dimmed,
}

/// What a board's display needs from the setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Profile {
    /// The standard level until one is saved.
    pub default: Brightness,
    /// The dimmed level until one is saved, unless the standard one is lower.
    pub default_dimmed: Brightness,
    /// What the panel is set to at 0%, in percent of all it can do: low, but
    /// still readable in the dark.
    pub min_panel_pct: u8,
    /// The panel's pixels wear with use, so a bright picture left up can burn
    /// in: the BRIGHTNESS page warns about it.
    pub burns_in: bool,
}

/// Each level's text, `0%` to `100%`, padded with zero bytes.
static LABELS: [[u8; 4]; 101] = {
    let mut all = [[0; 4]; 101];
    let mut pct = 0;
    while pct <= 100 {
        let (tens, ones) = (b'0' + (pct / 10) as u8, b'0' + (pct % 10) as u8);
        all[pct] = match pct {
            0..10 => [ones, b'%', 0, 0],
            10..100 => [tens, ones, b'%', 0],
            _ => *b"100%",
        };
        pct += 1;
    }
    all
};

impl Brightness {
    /// 100%: all the panel can do.
    pub const FULL: Self = Self(100);

    /// The level `pct`, if it is one.
    pub const fn from_pct(pct: u8) -> Option<Self> {
        if pct <= 100 { Some(Self(pct)) } else { None }
    }

    pub const fn pct(self) -> u8 {
        self.0
    }

    /// The level as the menu shows it, e.g. `60%`.
    pub fn label(self) -> &'static str {
        core::str::from_utf8(&LABELS[self.0 as usize]).unwrap_or_default().trim_end_matches('\0')
    }

    /// The [`DRAG_STEP`] nearest `along` the way from 0% (0.0) to 100% (1.0);
    /// past either end, that end.
    pub fn dragged_to(along: f32) -> Self {
        let steps = libm::roundf(along.clamp(0.0, 1.0) * (100 / DRAG_STEP) as f32);
        Self(steps as u8 * DRAG_STEP)
    }

    /// The level `by` percent up (negative: down), stopping at either end.
    pub fn nudged(self, by: i8) -> Self {
        Self(self.0.saturating_add_signed(by).min(100))
    }

    /// Bright enough to burn in, on a panel that can, if left on for long.
    pub fn risks_burn_in(self) -> bool {
        self.0 > CAUTION_PCT
    }
}

impl Profile {
    /// What to set the panel to for `level`, in percent of all it can do: from
    /// [`Profile::min_panel_pct`] at 0% evenly up to everything at 100%.
    pub fn panel_pct(&self, level: Brightness) -> u8 {
        let (min, pct) = (self.min_panel_pct.min(100) as u32, level.0 as u32);
        (min + ((100 - min) * pct + 50) / 100) as u8
    }
}

/// Whether the headlights are on, as far as the display's brightness goes: the
/// readings, less any change shorter than [`HEADLIGHTS_SETTLE_MS`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Headlights {
    /// `None` until the first reading.
    on: Option<bool>,
    /// Since when the readings have said otherwise, while they do.
    changing_ms: Option<u64>,
}

impl Headlights {
    /// Takes in the latest reading, every frame. The first counts at once, so a
    /// display powered up at night doesn't stay bright any longer than it must.
    /// With no reading the headlights stay as they were: a hub that drops out
    /// for a moment at night mustn't turn the display up.
    pub fn update(&mut self, reading: Option<bool>, now_ms: u64) {
        if self.on.is_none() {
            self.on = reading;
        }
        if reading.is_none() || reading == self.on {
            self.changing_ms = None;
        } else if now_ms.saturating_sub(*self.changing_ms.get_or_insert(now_ms)) >= HEADLIGHTS_SETTLE_MS {
            (self.on, self.changing_ms) = (reading, None);
        }
    }

    pub fn on(&self) -> bool {
        self.on == Some(true)
    }
}

/// The level `pct`, which must be one.
#[cfg(test)]
pub(crate) const fn level(pct: u8) -> Brightness {
    Brightness::from_pct(pct).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_read_as_percentages() {
        for pct in 0..=100 {
            assert_eq!(level(pct).label(), format!("{pct}%"));
        }
    }

    /// A drag lands on the nearest 5%, whatever the level was before it.
    #[test]
    fn dragging_goes_in_steps_of_five() {
        let to = |along| Brightness::dragged_to(along).pct();
        assert_eq!([0.0, 0.05, 0.6, 0.85, 1.0].map(to), [0, 5, 60, 85, 100]);
        assert_eq!([0.024, 0.026, 0.62, 0.63, 0.99].map(to), [0, 5, 60, 65, 100]);
        assert_eq!([-0.2, 1.3].map(to), [0, 100], "past the ends");
    }

    #[test]
    fn nudging_goes_one_percent_at_a_time_and_stops_at_the_ends() {
        assert_eq!((level(60).nudged(1), level(60).nudged(-1)), (level(61), level(59)));
        assert_eq!((level(100).nudged(1), level(0).nudged(-1)), (level(100), level(0)));
    }

    /// 0% is the panel's lowest readable level, 100% all it can do, and the
    /// rest is spread evenly between.
    #[test]
    fn the_panel_never_goes_below_its_minimum() {
        let p = Profile { default: Brightness(60), default_dimmed: Brightness(30), min_panel_pct: 5, burns_in: true };
        assert_eq!([0, 5, 50, 60, 85, 100].map(|l| p.panel_pct(level(l))), [5, 10, 53, 62, 86, 100]);
        let p = Profile { min_panel_pct: 0, ..p };
        assert_eq!([0, 60, 61, 100].map(|l| p.panel_pct(level(l))), [0, 60, 61, 100]);
    }

    /// Feeds `h` a reading every 10 ms over `times`, and returns when, if
    /// ever, the headlights came to be `on`.
    fn feed(h: &mut Headlights, reading: Option<bool>, times: core::ops::Range<u64>, on: bool) -> Option<u64> {
        let mut at = None;
        for t in times.step_by(10) {
            h.update(reading, t);
            if h.on() == on {
                at = at.or(Some(t));
            }
        }
        at
    }

    #[test]
    fn the_headlights_count_once_they_have_settled() {
        let mut h = Headlights::default();
        assert_eq!(feed(&mut h, None, 0..500, true), None, "off until a reading says otherwise");
        assert_eq!(feed(&mut h, Some(false), 500..1_000, true), None);
        assert_eq!(feed(&mut h, Some(true), 1_000..3_000, true), Some(1_000 + HEADLIGHTS_SETTLE_MS));
        assert_eq!(feed(&mut h, Some(false), 3_000..5_000, false), Some(3_000 + HEADLIGHTS_SETTLE_MS));
    }

    /// Flashing the high beams by day, over and over, never adds up to on.
    #[test]
    fn a_flash_of_the_headlights_does_not_count() {
        let mut h = Headlights::default();
        for start in (0..10_000).step_by(1_000) {
            assert_eq!(feed(&mut h, Some(false), start..start + 200, true), None);
            assert_eq!(feed(&mut h, Some(true), start + 200..start + 1_000, true), None);
        }
    }

    #[test]
    fn the_first_reading_counts_at_once() {
        let mut h = Headlights::default();
        assert_eq!(feed(&mut h, Some(true), 40..50, true), Some(40));
    }

    /// Losing the reading holds what there was, and a change must settle afresh
    /// once it is back.
    #[test]
    fn a_lost_reading_leaves_the_headlights_as_they_were() {
        for on in [true, false] {
            let mut h = Headlights::default();
            h.update(Some(on), 0);
            assert_eq!(feed(&mut h, None, 10..60_000, !on), None, "{on}");
            assert_eq!(feed(&mut h, Some(!on), 60_000..60_900, !on), None, "{on}");
            assert_eq!(feed(&mut h, None, 60_900..61_500, !on), None, "{on}");
            assert_eq!(feed(&mut h, Some(!on), 61_500..63_000, !on), Some(61_500 + HEADLIGHTS_SETTLE_MS), "{on}");
        }
    }
}
