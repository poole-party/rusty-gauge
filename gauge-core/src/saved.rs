//! The settings the firmware remembers across power cycles, as 4-byte records
//! in an append-only flash log. The firmware's `settings.rs` does the flash I/O.

use crate::brightness::Brightness;
use crate::gauges::GaugeKind;
use crate::shift::ShiftShow;

/// Every record starts with this byte, so a stray write isn't read as one.
const MAGIC: u8 = 0xA5;
/// The second byte: which setting the record holds. Older firmware wrote
/// only active-gauge records and called this byte the format version, so
/// it skips records of any other kind.
const ACTIVE: u8 = 1;
const HOT_SWAP: u8 = 2;
const SHIFT_SHOW: u8 = 3;
const BRIGHTNESS: u8 = 4;
const DIMMED: u8 = 5;
/// The gauge code a hot swap record uses for "none".
const NONE: u8 = 0;

/// One remembered setting, as one 4-byte flash record:
/// `[MAGIC, kind, code, !code]`, where `code` is [`GaugeKind::to_u8`] for the
/// active and hot swap gauges, [`ShiftShow::to_u8`] for SHIFT SHOW, and the
/// percentage for the two brightness levels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Setting {
    /// The gauge the menu selected, shown at power-up.
    Active(GaugeKind),
    /// The gauge a double tap swaps to, if any.
    HotSwap(Option<GaugeKind>),
    /// Which gauges show the shift light.
    ShiftShow(ShiftShow),
    /// The display's brightness.
    Brightness(Brightness),
    /// Its brightness while the headlights are on.
    Dimmed(Brightness),
}

impl Setting {
    pub fn encode(self) -> [u8; 4] {
        let (kind, code) = match self {
            Setting::Active(k) => (ACTIVE, k.to_u8()),
            Setting::HotSwap(k) => (HOT_SWAP, k.map_or(NONE, GaugeKind::to_u8)),
            Setting::ShiftShow(m) => (SHIFT_SHOW, m.to_u8()),
            Setting::Brightness(b) => (BRIGHTNESS, b.pct()),
            Setting::Dimmed(b) => (DIMMED, b.pct()),
        };
        [MAGIC, kind, code, !code]
    }

    /// The setting `r` holds, or `None` for an erased, damaged or unknown
    /// record.
    pub fn decode(r: [u8; 4]) -> Option<Setting> {
        if r[0] != MAGIC || r[3] != !r[2] {
            return None;
        }
        match (r[1], r[2]) {
            (ACTIVE, code) => GaugeKind::from_u8(code).map(Setting::Active),
            (HOT_SWAP, NONE) => Some(Setting::HotSwap(None)),
            (HOT_SWAP, code) => GaugeKind::from_u8(code).map(|k| Setting::HotSwap(Some(k))),
            (SHIFT_SHOW, code) => ShiftShow::from_u8(code).map(Setting::ShiftShow),
            (BRIGHTNESS, code) => Brightness::from_pct(code).map(Setting::Brightness),
            (DIMMED, code) => Brightness::from_pct(code).map(Setting::Dimmed),
            _ => None,
        }
    }
}

/// Everything remembered, from reading the log in order: the last record of
/// each kind wins. `None` where nothing (or "none") was saved.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Saved {
    pub active: Option<GaugeKind>,
    pub hot_swap: Option<GaugeKind>,
    /// `None` until SHIFT SHOW is first changed: `App` then uses
    /// [`ShiftShow::default`].
    pub shift_show: Option<ShiftShow>,
    /// `None` until a level is first saved on the BRIGHTNESS page: `App` then
    /// uses the board's own.
    pub brightness: Option<Brightness>,
    /// `None` until one is first saved on the AUTO DIM page, or a lower
    /// [`Saved::brightness`] brings it down: `App` then uses the board's own.
    pub dimmed: Option<Brightness>,
}

impl Saved {
    /// Takes in a record read later in the log than any before it.
    pub fn apply(&mut self, s: Setting) {
        match s {
            Setting::Active(k) => self.active = Some(k),
            Setting::HotSwap(k) => self.hot_swap = k,
            Setting::ShiftShow(m) => self.shift_show = Some(m),
            Setting::Brightness(b) => self.brightness = Some(b),
            Setting::Dimmed(b) => self.dimmed = Some(b),
        }
    }

    /// The records that bring a freshly erased log back to this state.
    pub fn records(&self) -> impl Iterator<Item = Setting> {
        let active = self.active.map(Setting::Active);
        let hot_swap = self.hot_swap.map(|k| Setting::HotSwap(Some(k)));
        let shift_show = self.shift_show.map(Setting::ShiftShow);
        let brightness = self.brightness.map(Setting::Brightness);
        let dimmed = self.dimmed.map(Setting::Dimmed);
        active.into_iter().chain(hot_swap).chain(shift_show).chain(brightness).chain(dimmed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brightness::level;
    use crate::shift::ShiftShow;
    use GaugeKind::*;

    const DIM: Brightness = level(20);
    const BRIGHT: Brightness = level(75);

    #[test]
    fn active_gauge_records_keep_their_original_layout() {
        // The only record older firmware wrote: magic, 1, code, !code.
        assert_eq!(Setting::Active(Boost).encode(), [0xA5, 1, 2, !2]);
        assert_eq!(Setting::decode([0xA5, 1, 4, !4]), Some(Setting::Active(Coolant)));
        assert_eq!(Setting::decode([0xA5, 1, 5, !5]), Some(Setting::Active(IntakeTemp)));
        assert_eq!(Setting::decode([0xA5, 1, 6, !6]), Some(Setting::Active(Mixture)));
    }

    #[test]
    fn hot_swap_records() {
        assert_eq!(Setting::HotSwap(Some(Tach)).encode(), [0xA5, 2, 3, !3]);
        assert_eq!(Setting::HotSwap(None).encode(), [0xA5, 2, 0, 0xFF]);
        assert_eq!(Setting::decode([0xA5, 2, 0, 0xFF]), Some(Setting::HotSwap(None)));
        for k in GaugeKind::ALL {
            for s in [Setting::Active(k), Setting::HotSwap(Some(k))] {
                assert_eq!(Setting::decode(s.encode()), Some(s));
            }
        }
    }

    #[test]
    fn shift_show_records() {
        use crate::shift::ShiftShow::*;
        assert_eq!(Setting::ShiftShow(AllGauges).encode(), [0xA5, 3, 1, !1]);
        assert_eq!(Setting::ShiftShow(TachOnly).encode(), [0xA5, 3, 2, !2]);
        assert_eq!(Setting::ShiftShow(Off).encode(), [0xA5, 3, 3, !3]);
        for m in crate::shift::ShiftShow::ALL {
            assert_eq!(Setting::decode(Setting::ShiftShow(m).encode()), Some(Setting::ShiftShow(m)));
        }
        for r in [[0xA5, 3, 0, 0xFF], [0xA5, 3, 4, !4], [0xA5, 3, 1, 1]] {
            assert_eq!(Setting::decode(r), None, "{r:?}");
        }
    }

    #[test]
    fn brightness_records() {
        assert_eq!(Setting::Brightness(level(60)).encode(), [0xA5, 4, 60, !60]);
        assert_eq!(Setting::Brightness(level(0)).encode(), [0xA5, 4, 0, 0xFF]);
        assert_eq!(Setting::Dimmed(level(30)).encode(), [0xA5, 5, 30, !30]);
        for pct in 0..=100 {
            for s in [Setting::Brightness(level(pct)), Setting::Dimmed(level(pct))] {
                assert_eq!(Setting::decode(s.encode()), Some(s));
            }
        }
        // Past 100%, and damaged.
        for r in [[0xA5, 4, 101, !101], [0xA5, 4, 60, 60], [0xA5, 5, 101, !101], [0xA5, 5, 30, 30]] {
            assert_eq!(Setting::decode(r), None, "{r:?}");
        }
    }

    #[test]
    fn damaged_or_unknown_records_are_skipped() {
        for r in [[0xFF; 4], [0x5A, 1, 2, !2], [0xA5, 1, 2, 2], [0xA5, 6, 5, !5], [0xA5, 1, 0, 0xFF], [0xA5, 1, 9, !9], [0xA5, 2, 9, !9]] {
            assert_eq!(Setting::decode(r), None, "{r:?}");
        }
    }

    #[test]
    fn the_last_record_of_each_kind_wins() {
        let mut saved = Saved::default();
        saved.apply(Setting::Active(Boost));
        assert_eq!(saved, Saved { active: Some(Boost), ..Saved::default() });
        for s in [
            Setting::HotSwap(Some(Tach)),
            Setting::ShiftShow(ShiftShow::Off),
            Setting::Active(OilTemp),
            Setting::ShiftShow(ShiftShow::AllGauges),
            Setting::Brightness(DIM),
            Setting::Dimmed(BRIGHT),
            Setting::HotSwap(Some(Coolant)),
            Setting::Brightness(BRIGHT),
            Setting::Dimmed(DIM),
        ] {
            saved.apply(s);
        }
        assert_eq!(saved, Saved { active: Some(OilTemp), hot_swap: Some(Coolant), shift_show: Some(ShiftShow::AllGauges), brightness: Some(BRIGHT), dimmed: Some(DIM) });
        saved.apply(Setting::HotSwap(None));
        assert_eq!(saved, Saved { active: Some(OilTemp), hot_swap: None, shift_show: Some(ShiftShow::AllGauges), brightness: Some(BRIGHT), dimmed: Some(DIM) });
    }

    #[test]
    fn rewriting_after_an_erase_keeps_everything() {
        let saved = Saved { active: Some(Boost), hot_swap: Some(Tach), shift_show: Some(ShiftShow::Off), brightness: Some(BRIGHT), dimmed: Some(DIM) };
        let mut again = Saved::default();
        for s in saved.records() {
            again.apply(Setting::decode(s.encode()).unwrap());
        }
        assert_eq!(again, saved);
        assert_eq!(Saved::default().records().count(), 0);
    }
}
